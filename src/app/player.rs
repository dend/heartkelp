//! Preview rendering for the editor, off the UI thread.
//!
//! The UI asks for "frame N, with this edit, to fit this box"; a worker
//! reads the frame from the clip, runs it through the same compositor the
//! export uses, and sends the picture back. Requests are latest-wins: while
//! the worker is busy, newer requests replace older ones, so scrubbing or
//! dragging a slider never builds a backlog and the UI thread never waits
//! on pixels.
//!
//! Two short-lived workers fill in the timeline's thumbnails and the
//! background swatches.

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};

use crate::backgrounds;
use crate::capture::{Clip, ClipReader};
use crate::compose::{Composer, Target};
use crate::edit::Edit;
use crate::gfx::image::Scaler;

/// A BGRx picture ready to blit.
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

struct Request {
    index: usize,
    /// Box the picture must fit, device pixels.
    fit: (u32, u32),
    /// `edit.picture_key()`, so requests can be compared cheaply.
    key: u64,
    edit: Arc<Edit>,
}

enum Slot {
    Empty,
    Want(Request),
    Quit,
}

type Wake = Arc<dyn Fn() + Send + Sync>;

pub struct Player {
    clip: Arc<Clip>,
    wake: Wake,
    slot: Arc<(Mutex<Slot>, Condvar)>,
    results: Receiver<Image>,
    /// Buffers handed back to the worker for reuse.
    spare: Sender<Vec<u8>>,
    latest: Option<Image>,
    asked: Option<(usize, (u32, u32), u64)>,
    thumbs: Vec<Option<Image>>,
    thumb_rx: Option<Receiver<(usize, Image)>>,
    thumb_layout: Option<(usize, (u32, u32))>,
}

impl Player {
    pub fn new(clip: Arc<Clip>, wake: Wake) -> Player {
        let slot = Arc::new((Mutex::new(Slot::Empty), Condvar::new()));
        let (tx, results) = mpsc::channel();
        let (spare, spare_rx) = mpsc::channel::<Vec<u8>>();
        std::thread::Builder::new()
            .name("preview".into())
            .spawn({
                let (slot, clip, wake) = (slot.clone(), clip.clone(), wake.clone());
                move || render_loop(clip, slot, tx, spare_rx, wake)
            })
            .ok();
        Player {
            clip,
            wake,
            slot,
            results,
            spare,
            latest: None,
            asked: None,
            thumbs: Vec::new(),
            thumb_rx: None,
            thumb_layout: None,
        }
    }

    /// Ask for frame `index` with `edit` applied, fitted into `fit` device
    /// pixels. Cheap to call every pass: nothing happens unless something
    /// about the request changed.
    pub fn request(&mut self, index: usize, edit: &Edit, fit: (u32, u32)) {
        let key = edit.picture_key();
        if self.asked == Some((index, fit, key)) || fit.0 == 0 || fit.1 == 0 {
            return;
        }
        self.asked = Some((index, fit, key));
        let request = Request {
            index,
            fit,
            key,
            edit: Arc::new(edit.clone()),
        };
        let (lock, signal) = &*self.slot;
        *lock.lock().unwrap() = Slot::Want(request);
        signal.notify_one();
    }

    /// Collect finished work. Returns whether anything new arrived.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok(preview) = self.results.try_recv() {
            if let Some(old) = self.latest.replace(preview) {
                let _ = self.spare.send(old.data);
            }
            changed = true;
        }
        if let Some(rx) = &self.thumb_rx {
            while let Ok((i, image)) = rx.try_recv() {
                if let Some(slot) = self.thumbs.get_mut(i) {
                    *slot = Some(image);
                    changed = true;
                }
            }
        }
        changed
    }

    pub fn preview(&self) -> Option<&Image> {
        self.latest.as_ref()
    }

    /// Make sure `count` thumbnails of `size` device pixels, evenly spaced
    /// over the clip, are being generated.
    pub fn ensure_thumbs(&mut self, count: usize, size: (u32, u32)) {
        if self.thumb_layout == Some((count, size)) || count == 0 {
            return;
        }
        self.thumb_layout = Some((count, size));
        self.thumbs = (0..count).map(|_| None).collect();
        let (tx, rx) = mpsc::channel();
        self.thumb_rx = Some(rx);
        let (clip, wake) = (self.clip.clone(), self.wake.clone());
        std::thread::Builder::new()
            .name("thumbnails".into())
            .spawn(move || {
                let mut reader = ClipReader::new(clip.clone());
                let mut scaler = Scaler::new();
                for i in 0..count {
                    let t = (i as f64 + 0.5) / count as f64 * clip.duration;
                    let Ok(frame) = reader.get(clip.index_at(t)) else {
                        break;
                    };
                    let mut data = Vec::new();
                    scaler.downscale(frame, clip.width, clip.height, &mut data, size.0, size.1);
                    let image = Image {
                        width: size.0.min(clip.width),
                        height: size.1.min(clip.height),
                        data,
                    };
                    // The receiver disappears when the layout changes or
                    // the editor closes; either way this work is moot.
                    if tx.send((i, image)).is_err() {
                        break;
                    }
                    wake();
                }
            })
            .ok();
    }

    pub fn thumbs(&self) -> &[Option<Image>] {
        &self.thumbs
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let (lock, signal) = &*self.slot;
        *lock.lock().unwrap() = Slot::Quit;
        signal.notify_one();
    }
}

fn render_loop(
    clip: Arc<Clip>,
    slot: Arc<(Mutex<Slot>, Condvar)>,
    results: Sender<Image>,
    spare: Receiver<Vec<u8>>,
    wake: Wake,
) {
    let mut reader = ClipReader::new(clip.clone());
    // The compositor in use, with what it was last set up for.
    let mut composer: Option<(Composer, u64, (u32, u32))> = None;
    let mut stats = (0u32, 0u128, 0u128);
    loop {
        let request = {
            let (lock, signal) = &*slot;
            let mut guard = lock.lock().unwrap();
            loop {
                match std::mem::replace(&mut *guard, Slot::Empty) {
                    Slot::Want(r) => break r,
                    Slot::Quit => return,
                    Slot::Empty => guard = signal.wait(guard).unwrap(),
                }
            }
        };
        let target = Target::Fit {
            max_w: request.fit.0,
            max_h: request.fit.1,
        };
        let composer = match &mut composer {
            Some((c, key, fit)) => {
                if (*key, *fit) != (request.key, request.fit) {
                    c.set_edit(&request.edit, target, false);
                    (*key, *fit) = (request.key, request.fit);
                }
                c
            }
            none => {
                let c = Composer::new((clip.width, clip.height), &request.edit, target, false);
                &mut none.insert((c, request.key, request.fit)).0
            }
        };
        let t0 = std::time::Instant::now();
        let Ok(frame) = reader.get(request.index) else {
            continue;
        };
        let t1 = std::time::Instant::now();
        let mut data = spare.try_recv().unwrap_or_default();
        composer.render(frame, &mut data);
        let (width, height) = composer.layout().out;
        if crate::tracing() {
            stats.0 += 1;
            stats.1 += (t1 - t0).as_micros();
            stats.2 += t1.elapsed().as_micros();
            if stats.0 == 60 {
                crate::trace!(
                    "preview (us): read {} compose {} at {width}x{height}",
                    stats.1 / 60,
                    stats.2 / 60
                );
                stats = (0, 0, 0);
            }
        }
        if results
            .send(Image {
                width,
                height,
                data,
            })
            .is_err()
        {
            return;
        }
        wake();
    }
}

/// Small renders of every background, for the picker. Made on a helper
/// thread because the image backgrounds have to be decoded first.
pub struct Swatches {
    size: (u32, u32),
    images: Vec<Option<Image>>,
    rx: Receiver<(usize, Image)>,
}

impl Swatches {
    /// Start rendering every catalog entry at `size` device pixels.
    pub fn new(size: (u32, u32), wake: Wake) -> Swatches {
        let (tx, rx) = mpsc::channel();
        let count = backgrounds::CATALOG.len();
        std::thread::Builder::new()
            .name("swatches".into())
            .spawn(move || {
                for i in 0..count {
                    let data = backgrounds::thumbnail(i as u8 + 1, size.0, size.1);
                    if tx
                        .send((
                            i,
                            Image {
                                width: size.0,
                                height: size.1,
                                data,
                            },
                        ))
                        .is_err()
                    {
                        break;
                    }
                    wake();
                }
            })
            .ok();
        Swatches {
            size,
            images: (0..count).map(|_| None).collect(),
            rx,
        }
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok((i, image)) = self.rx.try_recv() {
            if let Some(slot) = self.images.get_mut(i) {
                *slot = Some(image);
                changed = true;
            }
        }
        changed
    }

    /// How many swatches are ready.
    pub fn loaded(&self) -> usize {
        self.images.iter().filter(|i| i.is_some()).count()
    }

    /// The swatch for background id `id` (1-based), once rendered.
    pub fn get(&self, id: u8) -> Option<&Image> {
        self.images.get((id as usize).checked_sub(1)?)?.as_ref()
    }
}
