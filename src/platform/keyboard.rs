//! Keyboard handling: `wl_keyboard` events → [`Key`] presses.
//!
//! Keymaps are interpreted by libxkbcommon, loaded at runtime with `dlopen`
//! so building needs no `-dev` package. If the library is missing we fall
//! back to raw evdev key codes, which is still correct for every
//! non-printing key the app uses (they do not move between layouts).

use std::ffi::c_char;
use std::os::fd::{AsRawFd, OwnedFd};
use std::time::{Duration, Instant};

use xkbcommon_dl::{self as xkb, XkbCommon};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Escape,
    Enter,
    Space,
    Tab,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    /// A printable key, lower-cased. Shift is reported in [`Mods`].
    Char(char),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub logo: bool,
}

impl Mods {
    pub fn none(&self) -> bool {
        !(self.ctrl || self.shift || self.alt || self.logo)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyPress {
    pub key: Key,
    pub mods: Mods,
    pub repeat: bool,
}

struct XkbState {
    lib: &'static XkbCommon,
    context: *mut xkb::xkb_context,
    keymap: *mut xkb::xkb_keymap,
    state: *mut xkb::xkb_state,
}

impl Drop for XkbState {
    fn drop(&mut self) {
        // SAFETY: the pointers were returned by the matching constructors
        // and are released exactly once here.
        unsafe {
            (self.lib.xkb_state_unref)(self.state);
            (self.lib.xkb_keymap_unref)(self.keymap);
            (self.lib.xkb_context_unref)(self.context);
        }
    }
}

/// Keymap state plus key-repeat bookkeeping.
pub struct KeyboardState {
    xkb: Option<XkbState>,
    /// Modifier bits as sent by the compositor; only used without xkb.
    raw_mods: u32,
    /// Repeats per second (0 disables) and initial delay.
    rate: u32,
    delay: Duration,
    held: Option<(u32, Instant)>,
}

impl Default for KeyboardState {
    fn default() -> Self {
        KeyboardState {
            xkb: None,
            raw_mods: 0,
            rate: 25,
            delay: Duration::from_millis(400),
            held: None,
        }
    }
}

impl KeyboardState {
    /// Install the keymap the compositor sent (`XKB_V1` text in a shared fd).
    pub fn set_keymap(&mut self, fd: OwnedFd, size: u32) {
        self.xkb = None;
        let Some(lib) = xkb::xkbcommon_option() else {
            return;
        };
        if size == 0 {
            return;
        }
        // SAFETY: mapping a compositor-provided fd read-only and private; the
        // mapping is unmapped before returning and xkbcommon copies what it
        // needs while compiling the keymap. The compositor NUL-terminates
        // the text, which `xkb_keymap_new_from_string` relies on.
        unsafe {
            let map = libc::mmap(
                std::ptr::null_mut(),
                size as usize,
                libc::PROT_READ,
                libc::MAP_PRIVATE,
                fd.as_raw_fd(),
                0,
            );
            if map == libc::MAP_FAILED {
                return;
            }
            let context = (lib.xkb_context_new)(xkb::xkb_context_flags::XKB_CONTEXT_NO_FLAGS);
            if context.is_null() {
                libc::munmap(map, size as usize);
                return;
            }
            let keymap = (lib.xkb_keymap_new_from_string)(
                context,
                map as *const c_char,
                xkb::xkb_keymap_format::XKB_KEYMAP_FORMAT_TEXT_V1,
                xkb::xkb_keymap_compile_flags::XKB_KEYMAP_COMPILE_NO_FLAGS,
            );
            libc::munmap(map, size as usize);
            if keymap.is_null() {
                (lib.xkb_context_unref)(context);
                return;
            }
            let state = (lib.xkb_state_new)(keymap);
            if state.is_null() {
                (lib.xkb_keymap_unref)(keymap);
                (lib.xkb_context_unref)(context);
                return;
            }
            self.xkb = Some(XkbState {
                lib,
                context,
                keymap,
                state,
            });
        }
    }

    pub fn set_repeat(&mut self, rate: i32, delay_ms: i32) {
        self.rate = rate.max(0) as u32;
        self.delay = Duration::from_millis(delay_ms.max(0) as u64);
    }

    pub fn update_modifiers(&mut self, depressed: u32, latched: u32, locked: u32, group: u32) {
        self.raw_mods = depressed | latched;
        if let Some(x) = &self.xkb {
            // SAFETY: `state` is a live xkb_state owned by `x`.
            unsafe {
                (x.lib.xkb_state_update_mask)(x.state, depressed, latched, locked, 0, 0, group);
            }
        }
    }

    pub fn mods(&self) -> Mods {
        if let Some(x) = &self.xkb {
            let active = |name: &'static [u8]| {
                // SAFETY: `name` is a NUL-terminated literal; `state` is live.
                unsafe {
                    (x.lib.xkb_state_mod_name_is_active)(
                        x.state,
                        name.as_ptr() as *const c_char,
                        xkb::xkb_state_component::XKB_STATE_MODS_EFFECTIVE,
                    ) > 0
                }
            };
            Mods {
                ctrl: active(b"Control\0"),
                shift: active(b"Shift\0"),
                alt: active(b"Mod1\0"),
                logo: active(b"Mod4\0"),
            }
        } else {
            // Core X modifier bit positions, which every Linux keymap keeps.
            Mods {
                shift: self.raw_mods & 1 != 0,
                ctrl: self.raw_mods & 4 != 0,
                alt: self.raw_mods & 8 != 0,
                logo: self.raw_mods & 64 != 0,
            }
        }
    }

    /// Translate an evdev key code to a [`Key`], if it is one we know.
    pub fn translate(&self, keycode: u32) -> Option<Key> {
        if let Some(x) = &self.xkb {
            // SAFETY: `state` is live; xkb key codes are evdev codes + 8.
            let sym = unsafe { (x.lib.xkb_state_key_get_one_sym)(x.state, keycode + 8) };
            let key = match sym {
                0xff1b => Key::Escape,
                0xff0d | 0xff8d => Key::Enter,
                0x0020 => Key::Space,
                0xff09 | 0xfe20 => Key::Tab,
                0xff08 => Key::Backspace,
                0xffff => Key::Delete,
                0xff51 | 0xff96 => Key::Left,
                0xff52 | 0xff97 => Key::Up,
                0xff53 | 0xff98 => Key::Right,
                0xff54 | 0xff99 => Key::Down,
                0xff50 | 0xff95 => Key::Home,
                0xff57 | 0xff9c => Key::End,
                _ => {
                    // SAFETY: pure function of the keysym.
                    let cp = unsafe { (x.lib.xkb_keysym_to_utf32)(sym) };
                    let ch = char::from_u32(cp).filter(|c| !c.is_control())?;
                    Key::Char(ch.to_lowercase().next().unwrap_or(ch))
                }
            };
            return Some(key);
        }
        Some(match keycode {
            1 => Key::Escape,
            28 | 96 => Key::Enter,
            57 => Key::Space,
            15 => Key::Tab,
            14 => Key::Backspace,
            111 => Key::Delete,
            105 => Key::Left,
            103 => Key::Up,
            106 => Key::Right,
            108 => Key::Down,
            102 => Key::Home,
            107 => Key::End,
            _ => return None,
        })
    }

    fn repeats(&self, keycode: u32) -> bool {
        match &self.xkb {
            // SAFETY: `keymap` is live.
            Some(x) => unsafe { (x.lib.xkb_keymap_key_repeats)(x.keymap, keycode + 8) != 0 },
            None => true,
        }
    }

    /// Record a press or release for repeat tracking.
    pub fn key_event(&mut self, keycode: u32, pressed: bool) {
        if pressed {
            if self.rate > 0 && self.repeats(keycode) {
                self.held = Some((keycode, Instant::now() + self.delay));
            }
        } else if self.held.is_some_and(|(k, _)| k == keycode) {
            self.held = None;
        }
    }

    pub fn clear_held(&mut self) {
        self.held = None;
    }

    /// When the next synthetic repeat is due, if a key is held.
    pub fn next_repeat(&self) -> Option<Instant> {
        self.held.map(|(_, at)| at)
    }

    /// Returns the key codes whose repeats came due by `now`.
    pub fn take_repeats(&mut self, now: Instant) -> Vec<u32> {
        let mut out = Vec::new();
        if let Some((code, mut at)) = self.held {
            let step = Duration::from_secs_f64(1.0 / self.rate.max(1) as f64);
            // Cap the catch-up so a stalled loop cannot emit a burst.
            while at <= now && out.len() < 4 {
                out.push(code);
                at += step;
            }
            if at <= now {
                at = now + step;
            }
            self.held = Some((code, at));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_fallback_maps_navigation_keys() {
        let k = KeyboardState::default();
        assert_eq!(k.translate(1), Some(Key::Escape));
        assert_eq!(k.translate(57), Some(Key::Space));
        assert_eq!(k.translate(106), Some(Key::Right));
        assert_eq!(k.translate(30), None);
    }

    #[test]
    fn repeats_fire_after_delay_at_rate() {
        let mut k = KeyboardState::default();
        k.set_repeat(20, 100);
        k.key_event(106, true);
        let t0 = Instant::now();
        assert!(k.take_repeats(t0).is_empty());
        let r = k.take_repeats(t0 + Duration::from_millis(160));
        assert!(!r.is_empty() && r.len() <= 4, "{r:?}");
        k.key_event(106, false);
        assert!(k.next_repeat().is_none());
    }
}
