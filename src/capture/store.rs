//! The recording on disk: a compact, seekable store of raw frames.
//!
//! A screen recording is mostly pixels that did not change, so the store is
//! built around that. A frame is either a *key* (the whole picture) or a
//! *delta*: the list of pixel rows that differ from the previous frame, and
//! the XOR of just those rows. Both are LZ4-compressed. Writing and reading
//! a delta therefore cost in proportion to what moved on screen, not to the
//! size of the screen — a blinking caret on a 4K display touches a few
//! kilobytes, not 33 MB — and the result is lossless.
//!
//! Key frames are placed adaptively: a new one starts once the deltas since
//! the last key add up to a few frames' worth of rows (or after
//! [`MAX_KEY_GAP`] frames). Seeking to any frame is thereby bounded work
//! regardless of content, while still footage stays almost free.
//!
//! Frames go to a scratch file rather than the heap. Memory use while
//! recording is flat — two frames of working state — however long the
//! recording runs, and the page cache keeps reads as fast as RAM whenever
//! RAM is available.

use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::os::unix::fs::FileExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

/// Longest run of deltas between key frames.
const MAX_KEY_GAP: usize = 90;
/// A key frame is forced once the rows rewritten since the last one exceed
/// this many whole frames. Bounds the work of a seek.
const KEY_BUDGET_FRAMES: usize = 3;
/// The X byte of two BGRx pixels packed in a little-endian `u64`.
const OPAQUE: u64 = 0xFF00_0000_FF00_0000;

const RECORD_KEY: u8 = 0;
const RECORD_DELTA: u8 = 1;

#[derive(Clone, Copy, Debug)]
pub struct FrameMeta {
    /// Seconds since the recording began (pauses excluded).
    pub pts: f64,
    offset: u64,
    len: u32,
    key: bool,
}

/// A finished recording. Frames are immutable; the scratch file is removed
/// when the last reference goes away.
pub struct Clip {
    pub width: u32,
    pub height: u32,
    pub frames: Vec<FrameMeta>,
    /// Total length in seconds. The last frame is held until this time.
    pub duration: f64,
    /// Compressed size on disk.
    pub bytes: u64,
    file: File,
    path: PathBuf,
}

impl Clip {
    pub fn frame_bytes(&self) -> usize {
        self.width as usize * self.height as usize * 4
    }

    /// Index of the frame on screen at time `t`: the last one at or before it.
    pub fn index_at(&self, t: f64) -> usize {
        let n = self.frames.partition_point(|f| f.pts <= t);
        n.saturating_sub(1).min(self.frames.len().saturating_sub(1))
    }

    /// How long frame `i` stays on screen.
    pub fn frame_duration(&self, i: usize) -> f64 {
        let end = self.frames.get(i + 1).map_or(self.duration, |f| f.pts);
        (end - self.frames[i].pts).max(0.0)
    }
}

impl Drop for Clip {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

impl std::fmt::Debug for Clip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Clip({}x{}, {} frames, {:.2}s, {} bytes)",
            self.width,
            self.height,
            self.frames.len(),
            self.duration,
            self.bytes
        )
    }
}

/// Where scratch files live: on disk under the user's cache directory,
/// deliberately not `/tmp`, which is often RAM-backed.
pub fn scratch_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("heartkelp")
}

/// Delete scratch files left behind by instances that are no longer running.
pub fn remove_stale_scratch() {
    let Ok(entries) = std::fs::read_dir(scratch_dir()) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(pid) = name.strip_prefix("clip-").and_then(|r| r.split('-').next()) else {
            continue;
        };
        let Ok(pid) = pid.parse::<u32>() else {
            continue;
        };
        if pid != std::process::id() && !std::path::Path::new(&format!("/proc/{pid}")).exists() {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

pub struct ClipWriter {
    out: BufWriter<File>,
    path: PathBuf,
    width: u32,
    height: u32,
    prev: Vec<u8>,
    delta: Vec<u8>,
    packed: Vec<u8>,
    ranges: Vec<(u32, u32)>,
    frames: Vec<FrameMeta>,
    offset: u64,
    /// Timestamp of the first frame; everything is stored relative to it.
    origin: Option<f64>,
    since_key: usize,
    bytes_since_key: usize,
}

impl ClipWriter {
    pub fn create(width: u32, height: u32) -> io::Result<ClipWriter> {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let dir = scratch_dir();
        std::fs::create_dir_all(&dir)?;
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("clip-{}-{n}.hk", std::process::id()));
        let file = File::create(&path)?;
        let size = width as usize * height as usize * 4;
        Ok(ClipWriter {
            out: BufWriter::with_capacity(1 << 20, file),
            path,
            width,
            height,
            prev: vec![0; size],
            delta: vec![0; size],
            packed: Vec::new(),
            ranges: Vec::new(),
            frames: Vec::new(),
            offset: 0,
            origin: None,
            since_key: 0,
            bytes_since_key: 0,
        })
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    pub fn bytes(&self) -> u64 {
        self.offset
    }

    /// Append one BGRx frame. Its padding byte is normalised to opaque, so
    /// stored frames can be shown and exported without another pass. A
    /// frame identical to the previous one is not stored at all: the
    /// previous frame simply stays on screen longer.
    pub fn push(&mut self, frame: &[u8], pts: f64) -> io::Result<()> {
        let size = self.prev.len();
        if frame.len() != size {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "frame size changed mid-recording",
            ));
        }
        let origin = *self.origin.get_or_insert(pts);
        // Timestamps must strictly increase for seeking to be well defined.
        let pts = match self.frames.last() {
            Some(last) => (pts - origin).max(last.pts + 1e-4),
            None => 0.0,
        };
        let stride = self.width as usize * 4;
        let key = self.frames.is_empty()
            || self.since_key >= MAX_KEY_GAP
            || self.bytes_since_key >= KEY_BUDGET_FRAMES * size;

        let header;
        let body: &[u8];
        if key {
            set_key(&mut self.prev, frame);
            header = vec![RECORD_KEY];
            body = &self.prev;
            self.since_key = 0;
            self.bytes_since_key = 0;
        } else {
            // Gather the rows that changed, XORed against what they were.
            self.ranges.clear();
            let mut used = 0;
            for row in 0..self.height as usize {
                let at = row * stride;
                let cur = &frame[at..at + stride];
                let old = &mut self.prev[at..at + stride];
                if !row_differs(cur, old) {
                    continue;
                }
                set_delta(old, cur, &mut self.delta[used..used + stride]);
                used += stride;
                match self.ranges.last_mut() {
                    Some((start, count)) if (*start + *count) as usize == row => *count += 1,
                    _ => self.ranges.push((row as u32, 1)),
                }
            }
            if self.ranges.is_empty() {
                return Ok(());
            }
            let mut h = Vec::with_capacity(5 + self.ranges.len() * 8);
            h.push(RECORD_DELTA);
            h.extend_from_slice(&(self.ranges.len() as u32).to_le_bytes());
            for (start, count) in &self.ranges {
                h.extend_from_slice(&start.to_le_bytes());
                h.extend_from_slice(&count.to_le_bytes());
            }
            header = h;
            body = &self.delta[..used];
            self.since_key += 1;
            self.bytes_since_key += used;
        }

        self.packed
            .resize(lz4_flex::block::get_maximum_output_size(body.len()), 0);
        let len = lz4_flex::block::compress_into(body, &mut self.packed)
            .map_err(|e| io::Error::other(e.to_string()))?;
        self.out.write_all(&header)?;
        self.out.write_all(&self.packed[..len])?;
        let total = header.len() + len;
        self.frames.push(FrameMeta {
            pts,
            offset: self.offset,
            len: total as u32,
            key,
        });
        self.offset += total as u64;
        Ok(())
    }

    /// Seal the recording. `duration` is when it was stopped, which is how
    /// long the final frame is held.
    pub fn finish(mut self, duration: f64) -> io::Result<Clip> {
        self.out.flush()?;
        let file = File::open(&self.path)?;
        let last = self.frames.last().map_or(0.0, |f| f.pts);
        let duration = duration - self.origin.unwrap_or(0.0);
        Ok(Clip {
            width: self.width,
            height: self.height,
            duration: duration.max(last + 1.0 / 60.0),
            bytes: self.offset,
            frames: std::mem::take(&mut self.frames),
            file,
            path: std::mem::take(&mut self.path),
        })
    }
}

impl Drop for ClipWriter {
    fn drop(&mut self) {
        // Only reached with a path when the recording was abandoned.
        if !self.path.as_os_str().is_empty() {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Whether `cur` (padding byte ignored) differs from the stored row `old`.
fn row_differs(cur: &[u8], old: &[u8]) -> bool {
    // Fixed-size blocks without an inner early exit vectorise; the check
    // between blocks still lets a changed row bail out quickly.
    for (c, o) in cur.chunks(512).zip(old.chunks(512)) {
        let mut acc = 0u64;
        let mut cc = c.chunks_exact(8);
        let mut oo = o.chunks_exact(8);
        for (c8, o8) in (&mut cc).zip(&mut oo) {
            acc |= (u64::from_le_bytes(c8.try_into().unwrap()) | OPAQUE)
                ^ u64::from_le_bytes(o8.try_into().unwrap());
        }
        for (i, (c1, o1)) in cc.remainder().iter().zip(oo.remainder()).enumerate() {
            let c1 = if i % 4 == 3 { 0xFF } else { *c1 };
            acc |= (c1 ^ *o1) as u64;
        }
        if acc != 0 {
            return true;
        }
    }
    false
}

/// `prev = cur | opaque`
fn set_key(prev: &mut [u8], cur: &[u8]) {
    let mut p = prev.chunks_exact_mut(8);
    let mut c = cur.chunks_exact(8);
    for (p, c) in (&mut p).zip(&mut c) {
        let v = u64::from_le_bytes(c.try_into().unwrap()) | OPAQUE;
        p.copy_from_slice(&v.to_le_bytes());
    }
    for (p, c) in p
        .into_remainder()
        .chunks_exact_mut(4)
        .zip(c.remainder().chunks_exact(4))
    {
        p.copy_from_slice(&[c[0], c[1], c[2], 0xFF]);
    }
}

/// `delta = (cur | opaque) ^ prev; prev = cur | opaque` in one sweep.
fn set_delta(prev: &mut [u8], cur: &[u8], delta: &mut [u8]) {
    let mut p = prev.chunks_exact_mut(8);
    let mut c = cur.chunks_exact(8);
    let mut d = delta.chunks_exact_mut(8);
    for ((p, c), d) in (&mut p).zip(&mut c).zip(&mut d) {
        let v = u64::from_le_bytes(c.try_into().unwrap()) | OPAQUE;
        let old = u64::from_le_bytes((&*p).try_into().unwrap());
        d.copy_from_slice(&(v ^ old).to_le_bytes());
        p.copy_from_slice(&v.to_le_bytes());
    }
    let (p, c, d) = (p.into_remainder(), c.remainder(), d.into_remainder());
    for i in (0..p.len().min(c.len())).step_by(4) {
        let v = [c[i], c[i + 1], c[i + 2], 0xFF];
        for k in 0..4 {
            d[i + k] = v[k] ^ p[i + k];
            p[i + k] = v[k];
        }
    }
}

fn xor_into(frame: &mut [u8], delta: &[u8]) {
    let mut f = frame.chunks_exact_mut(8);
    let mut d = delta.chunks_exact(8);
    for (f, d) in (&mut f).zip(&mut d) {
        let v = u64::from_le_bytes((&*f).try_into().unwrap())
            ^ u64::from_le_bytes(d.try_into().unwrap());
        f.copy_from_slice(&v.to_le_bytes());
    }
    for (f, d) in f.into_remainder().iter_mut().zip(d.remainder()) {
        *f ^= *d;
    }
}

/// Sequential-friendly random access to a [`Clip`]. Each consumer (preview,
/// thumbnails, export) owns one; they share the clip itself.
pub struct ClipReader {
    clip: Arc<Clip>,
    current: Option<usize>,
    frame: Vec<u8>,
    delta: Vec<u8>,
    packed: Vec<u8>,
}

impl ClipReader {
    pub fn new(clip: Arc<Clip>) -> ClipReader {
        let size = clip.frame_bytes();
        ClipReader {
            clip,
            current: None,
            frame: vec![0; size],
            delta: vec![0; size],
            packed: Vec::new(),
        }
    }

    pub fn clip(&self) -> &Arc<Clip> {
        &self.clip
    }

    /// Decode frame `index` (BGRx, opaque). Stepping forward costs one
    /// frame; anything else restarts from the nearest key frame.
    pub fn get(&mut self, index: usize) -> io::Result<&[u8]> {
        let frames = &self.clip.frames;
        if index >= frames.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "frame index out of range",
            ));
        }
        if self.current != Some(index) {
            let key = (0..=index).rev().find(|&i| frames[i].key).unwrap_or(0);
            let from = match self.current {
                Some(c) if c < index && c >= key => c + 1,
                _ => key,
            };
            // Invalidate first so a failed read cannot leave a half-applied
            // frame posing as a valid one.
            self.current = None;
            for i in from..=index {
                self.apply(i)?;
            }
            self.current = Some(index);
        }
        Ok(&self.frame)
    }

    fn apply(&mut self, i: usize) -> io::Result<()> {
        let bad = |what: &'static str| io::Error::new(io::ErrorKind::InvalidData, what);
        let meta = self.clip.frames[i];
        self.packed.resize(meta.len as usize, 0);
        self.clip
            .file
            .read_exact_at(&mut self.packed, meta.offset)?;
        let record = &self.packed[..];
        match record.first() {
            Some(&RECORD_KEY) => {
                let n = lz4_flex::block::decompress_into(&record[1..], &mut self.frame)
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
                if n != self.frame.len() {
                    return Err(bad("short key frame in scratch file"));
                }
            }
            Some(&RECORD_DELTA) => {
                let stride = self.clip.width as usize * 4;
                let height = self.clip.height as usize;
                let count = record.get(1..5).ok_or_else(|| bad("truncated delta"))?;
                let count = u32::from_le_bytes(count.try_into().unwrap()) as usize;
                let table = record
                    .get(5..5 + count * 8)
                    .ok_or_else(|| bad("truncated delta"))?;
                let rows: usize = table
                    .chunks_exact(8)
                    .map(|r| u32::from_le_bytes(r[4..8].try_into().unwrap()) as usize)
                    .sum();
                if rows > height {
                    return Err(bad("delta larger than a frame"));
                }
                let n = lz4_flex::block::decompress_into(
                    &record[5 + count * 8..],
                    &mut self.delta[..rows * stride],
                )
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
                if n != rows * stride {
                    return Err(bad("short delta in scratch file"));
                }
                let mut src = 0;
                for r in table.chunks_exact(8) {
                    let start = u32::from_le_bytes(r[0..4].try_into().unwrap()) as usize;
                    let len = u32::from_le_bytes(r[4..8].try_into().unwrap()) as usize;
                    if start + len > height {
                        return Err(bad("delta rows out of range"));
                    }
                    let bytes = len * stride;
                    xor_into(
                        &mut self.frame[start * stride..start * stride + bytes],
                        &self.delta[src..src + bytes],
                    );
                    src += bytes;
                }
            }
            _ => return Err(bad("unknown record in scratch file")),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic frame: a moving block on a noisy-padding background.
    fn frame(w: u32, h: u32, n: u32) -> Vec<u8> {
        let mut v = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let o = ((y * w + x) * 4) as usize;
                // The block's position and colour both depend on `n`, so no two
                // frames are ever identical.
                let bx = n % (w - 5);
                let inside = x >= bx && x < bx + 5 && (2..7).contains(&y);
                v[o] = if inside { 100 + n as u8 } else { 30 };
                v[o + 1] = (x % 7) as u8;
                v[o + 2] = (y % 5) as u8;
                v[o + 3] = (x ^ y ^ n) as u8; // garbage padding byte
            }
        }
        v
    }

    fn expected(w: u32, h: u32, n: u32) -> Vec<u8> {
        let mut v = frame(w, h, n);
        for px in v.chunks_exact_mut(4) {
            px[3] = 255;
        }
        v
    }

    fn build(w: u32, h: u32, count: u32) -> Arc<Clip> {
        let mut writer = ClipWriter::create(w, h).unwrap();
        for n in 0..count {
            writer.push(&frame(w, h, n), n as f64 * 0.1).unwrap();
        }
        Arc::new(writer.finish(count as f64 * 0.1).unwrap())
    }

    #[test]
    fn round_trips_sequentially_and_at_random() {
        // Odd pixel count exercises the 4-byte tail of the 8-byte loops.
        let (w, h, count) = (33u32, 9u32, 40u32);
        let clip = build(w, h, count);
        assert_eq!(clip.frames.len(), count as usize);

        let mut reader = ClipReader::new(clip.clone());
        for n in 0..count {
            assert_eq!(
                reader.get(n as usize).unwrap(),
                &expected(w, h, n)[..],
                "sequential {n}"
            );
        }
        for n in [39u32, 0, 13, 12, 11, 25, 24, 38, 1, 1, 30] {
            assert_eq!(
                reader.get(n as usize).unwrap(),
                &expected(w, h, n)[..],
                "random {n}"
            );
        }
        assert!(reader.get(count as usize).is_err());
    }

    #[test]
    fn identical_frames_are_not_stored() {
        let (w, h) = (320u32, 200u32);
        let mut writer = ClipWriter::create(w, h).unwrap();
        let f = frame(w, h, 3);
        for n in 0..30 {
            writer.push(&f, n as f64 / 30.0).unwrap();
        }
        let clip = writer.finish(1.0).unwrap();
        assert_eq!(clip.frames.len(), 1);
        assert!((clip.frame_duration(0) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn a_small_change_costs_a_small_delta() {
        let (w, h) = (640u32, 400u32);
        let mut writer = ClipWriter::create(w, h).unwrap();
        let mut f = frame(w, h, 3);
        writer.push(&f, 0.0).unwrap();
        let key_bytes = writer.bytes();
        // Flip one pixel on one row.
        f[(200 * w as usize + 17) * 4] ^= 0x55;
        writer.push(&f, 0.1).unwrap();
        let delta_bytes = writer.bytes() - key_bytes;
        assert!(
            delta_bytes < 128,
            "one-pixel delta took {delta_bytes} bytes"
        );
        let clip = Arc::new(writer.finish(0.2).unwrap());
        let mut reader = ClipReader::new(clip);
        let mut want = f.clone();
        for px in want.chunks_exact_mut(4) {
            px[3] = 255;
        }
        assert_eq!(reader.get(1).unwrap(), &want[..]);
    }

    #[test]
    fn busy_footage_gets_key_frames_often_enough_to_bound_seeks() {
        // Every row changes every frame: a key at least every few frames.
        let (w, h) = (64u32, 64u32);
        let mut writer = ClipWriter::create(w, h).unwrap();
        for n in 0..40u32 {
            let mut f = vec![0u8; (w * h * 4) as usize];
            for (i, b) in f.iter_mut().enumerate() {
                *b = (i as u32)
                    .wrapping_mul(2654435761)
                    .wrapping_add(n.wrapping_mul(40503)) as u8;
            }
            writer.push(&f, n as f64 * 0.05).unwrap();
        }
        let clip = writer.finish(2.0).unwrap();
        let mut gap = 0;
        for f in &clip.frames {
            gap = if f.key { 0 } else { gap + 1 };
            assert!(
                gap <= KEY_BUDGET_FRAMES,
                "ran {gap} full-frame deltas without a key"
            );
        }
    }

    #[test]
    fn timeline_starts_at_the_first_frame() {
        let (w, h) = (8u32, 8u32);
        let mut writer = ClipWriter::create(w, h).unwrap();
        writer.push(&frame(w, h, 0), 0.25).unwrap();
        writer.push(&frame(w, h, 1), 0.75).unwrap();
        let clip = writer.finish(1.25).unwrap();
        assert_eq!(clip.frames[0].pts, 0.0);
        assert!((clip.frames[1].pts - 0.5).abs() < 1e-9);
        assert!((clip.duration - 1.0).abs() < 1e-9);
    }

    #[test]
    fn time_lookup_and_durations() {
        let clip = build(8, 8, 5); // pts 0.0, 0.1, 0.2, 0.3, 0.4; duration 0.5
        assert_eq!(clip.index_at(-1.0), 0);
        assert_eq!(clip.index_at(0.0), 0);
        assert_eq!(clip.index_at(0.25), 2);
        assert_eq!(clip.index_at(99.0), 4);
        assert!((clip.frame_duration(1) - 0.1).abs() < 1e-9);
        assert!((clip.frame_duration(4) - 0.1).abs() < 1e-9);
    }

    #[test]
    fn scratch_file_is_removed_with_the_clip() {
        let clip = build(8, 8, 3);
        let path = clip.path.clone();
        assert!(path.exists());
        drop(clip);
        assert!(!path.exists());
    }
}
