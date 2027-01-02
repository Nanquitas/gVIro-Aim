// SPDX-License-Identifier: GPL-3.0-or-later
//! Controller button state for the in-game menu, merged from every source the
//! mod already reads: Sony HID reports, SDL3 gamepads, and XInput.
//!
//! Buttons use Xbox positions: `X` is the left face button (Square on
//! PlayStation), `A` the bottom one (Cross), `B` the right one (Circle), `Y`
//! the top one (Triangle), `VIEW` is Back / Share / Create, and `RB` is the
//! right bumper (R1).

use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};
#[cfg(not(pengvin))]
use crate::remap::bindings::Layout;

pub const UP: u32 = 1 << 0;
pub const DOWN: u32 = 1 << 1;
pub const LEFT: u32 = 1 << 2;
pub const RIGHT: u32 = 1 << 3;
pub const A: u32 = 1 << 4;
pub const B: u32 = 1 << 5;
pub const X: u32 = 1 << 6;
pub const Y: u32 = 1 << 7;
pub const VIEW: u32 = 1 << 8;
pub const RB: u32 = 1 << 9;
pub const LB: u32 = 1 << 10;

/// Shortcut that toggles the menu from a controller (RB + D-pad down).
pub const MENU_COMBO: u32 = RB | DOWN;

/// HID-only state for the response shortcut. Never part of overlay navigation.
#[cfg(all(not(pengvin), feature = "vise"))]
const RESPONSE_LEFT_RESERVED: u32 = 1 << 11;
#[cfg(all(not(pengvin), feature = "vise"))]
const RESPONSE_LEFT_CONSUMED: u32 = 1 << 12;

const STALE: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Hid,
    Sdl,
    PengVIn,
}

struct PadButtons {
    source: Source,
    id: u64,
    menu: u32,
    report: Instant,
    #[cfg(not(pengvin))]
    remap: u32,
    #[cfg(not(pengvin))]
    layout: Layout,
    #[cfg(not(pengvin))]
    last_press: Option<Instant>,
}

static PADS: LazyLock<Mutex<Vec<PadButtons>>> = LazyLock::new(Mutex::default);

/// Records the latest buttons of one pad.
#[cfg(pengvin)]
pub fn publish(source: Source, id: u64, menu: u32) {
    let report = Instant::now();
    let mut pads = PADS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(pad) = pads.iter_mut().find(|p| p.source == source && p.id == id) {
        pad.menu = menu;
        pad.report = report;
    } else {
        pads.push(PadButtons { source, id, menu, report });
    }
}

/// Keeps remapping buttons per physical controller so a chord cannot span pads.
#[cfg(not(pengvin))]
pub(crate) fn publish_buttons(source: Source, id: u64, menu: u32, remap: u32, layout: Layout) {
    let now = Instant::now();
    let mut pads = PADS.lock().unwrap_or_else(PoisonError::into_inner);
    match pads.iter_mut().find(|p| p.source == source && p.id == id) {
        Some(pad) => {
            if remap & !pad.remap != 0 { pad.last_press = Some(now); }
            pad.menu = menu;
            pad.report = now;
            pad.remap = remap;
        }
        None => pads.push(PadButtons { source, id, menu, report: now, remap, layout, last_press: (remap != 0).then_some(now) }),
    }
}

#[cfg(not(pengvin))]
pub(crate) fn with_remap_buttons<T>(f: impl FnOnce(&mut dyn Iterator<Item = u32>) -> T) -> T {
    let now = Instant::now();
    let pads = PADS.lock().unwrap_or_else(PoisonError::into_inner);
    f(&mut pads.iter()
        .filter(|pad| now.saturating_duration_since(pad.report) < STALE)
        .map(|pad| {
            #[cfg(feature = "vise")]
            if pad.menu & RESPONSE_LEFT_CONSUMED != 0 {
                return pad.remap & !crate::remap::bindings::LEFT_BUTTON;
            }
            pad.remap
        }))
}

#[cfg(not(pengvin))]
pub(crate) fn layout() -> Layout {
    let now = Instant::now();
    PADS.lock().unwrap_or_else(PoisonError::into_inner).iter()
        .filter(|pad| now.saturating_duration_since(pad.report) < STALE)
        .max_by_key(|pad| (pad.last_press, pad.source == Source::Hid))
        .map_or_else(Layout::default, |pad| pad.layout)
}

#[cfg(not(pengvin))]
#[derive(Clone, Copy)]
pub(crate) struct PadSample {
    pub id: (Source, u64),
    pub layout: Layout,
    pub buttons: u32,
}

#[cfg(not(pengvin))]
pub(crate) fn pad_samples() -> Vec<PadSample> {
    let now = Instant::now();
    PADS.lock().unwrap_or_else(PoisonError::into_inner).iter()
        .filter(|pad| now.saturating_duration_since(pad.report) < STALE)
        .map(|pad| PadSample { id: (pad.source, pad.id), layout: pad.layout, buttons: pad.remap })
        .collect()
}

/// Drops a disconnected pad so its last buttons are not held forever.
pub fn forget(source: Source, id: u64) {
    PADS.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|p| !(p.source == source && p.id == id));
}

/// Buttons currently held on any connected controller.
pub fn poll() -> u32 {
    let now = Instant::now();
    let pads = PADS.lock().unwrap_or_else(PoisonError::into_inner);
    let buttons = pads.iter().filter(|p| now.saturating_duration_since(p.report) < STALE)
        .fold(0, |held, pad| held | pad.menu);
    drop(pads);
    #[cfg(not(pengvin))]
    let buttons = (0..4).filter_map(crate::xinput::xinput_raw_buttons)
        .fold(buttons, |held, raw| held | from_xinput(raw));
    #[cfg(all(not(pengvin), feature = "vise"))]
    let buttons = buttons & !(RESPONSE_LEFT_RESERVED | RESPONSE_LEFT_CONSUMED);
    buttons
}

#[cfg(all(not(pengvin), feature = "vise"))]
pub(crate) fn response_left_reserved() -> bool {
    let now = Instant::now();
    PADS.lock().unwrap_or_else(PoisonError::into_inner).iter().any(|pad| {
        pad.menu & RESPONSE_LEFT_RESERVED != 0 && now.saturating_duration_since(pad.report) < STALE
    })
}

#[cfg(all(not(pengvin), feature = "vise"))]
#[derive(Default)]
pub(crate) struct ResponseChord {
    modifier: bool,
    left: bool,
    consumed_left: bool,
}

#[cfg(all(not(pengvin), feature = "vise"))]
impl ResponseChord {
    /// Returns a toggle on a new Left press with R3 already held, plus the
    /// reservation and consumption flags associated with this pad only.
    pub(crate) fn update(&mut self, active: bool, r3: bool, left: bool) -> (bool, u32) {
        let toggled = active && self.modifier && r3 && left && !self.left;
        self.modifier = active && r3;
        self.left = left;
        self.consumed_left = left && (toggled || self.consumed_left);
        let flags = if self.consumed_left {
            RESPONSE_LEFT_RESERVED | RESPONSE_LEFT_CONSUMED
        } else if self.modifier {
            RESPONSE_LEFT_RESERVED
        } else {
            0
        };
        (toggled, flags)
    }
}

pub fn shoulder_clutch_held() -> bool {
    let now = Instant::now();
    PADS.lock().unwrap_or_else(PoisonError::into_inner).iter().any(|pad| {
        now.saturating_duration_since(pad.report) < STALE && pad.menu & (LB | RB) == LB | RB
    })
}

/// Maps `XINPUT_GAMEPAD` button bits.
pub fn from_xinput(b: u16) -> u32 {
    let mut out = 0;
    for (bit, ours) in [
        (0x0001, UP),
        (0x0002, DOWN),
        (0x0004, LEFT),
        (0x0008, RIGHT),
        (0x0020, VIEW),
        (0x0100, LB),
        (0x0200, RB),
        (0x1000, A),
        (0x2000, B),
        (0x4000, X),
        (0x8000, Y),
    ] {
        if b & bit != 0 {
            out |= ours;
        }
    }
    out
}

/// Maps the two Sony button bytes (face buttons + D-pad hat, then shoulders +
/// Share/Create), which DualShock 4 and DualSense share.
pub fn from_sony(face: u8, misc: u8) -> u32 {
    let mut out = match face & 0x0f {
        0 => UP,
        1 => UP | RIGHT,
        2 => RIGHT,
        3 => DOWN | RIGHT,
        4 => DOWN,
        5 => DOWN | LEFT,
        6 => LEFT,
        7 => UP | LEFT,
        _ => 0,
    };
    if face & 0x10 != 0 {
        out |= X; // Square
    }
    if face & 0x20 != 0 {
        out |= A; // Cross
    }
    if face & 0x40 != 0 {
        out |= B; // Circle
    }
    if face & 0x80 != 0 {
        out |= Y; // Triangle
    }
    if misc & 0x01 != 0 {
        out |= LB; // L1
    }
    if misc & 0x02 != 0 {
        out |= RB; // R1
    }
    if misc & 0x10 != 0 {
        out |= VIEW; // Share / Create
    }
    out
}

/// Edge detection plus held-direction repeat for menu navigation.
#[derive(Default)]
pub struct Repeater {
    prev: u32,
    held_since: Option<Instant>,
    last_fire: Option<Instant>,
}

const REPEAT_DELAY: Duration = Duration::from_millis(380);
const REPEAT_EVERY: Duration = Duration::from_millis(90);

impl Repeater {
    /// Returns `(pressed, repeated)`: buttons newly pressed this poll, and
    /// held directions due for an auto-repeat.
    pub fn update(&mut self, now_down: u32, now: Instant) -> (u32, u32) {
        let pressed = now_down & !self.prev;
        self.prev = now_down;
        let dirs = now_down & (UP | DOWN | LEFT | RIGHT);
        if dirs == 0 || pressed & dirs != 0 {
            self.held_since = (dirs != 0).then_some(now);
            self.last_fire = None;
            return (pressed, 0);
        }
        let Some(since) = self.held_since else {
            return (pressed, 0);
        };
        if now.saturating_duration_since(since) < REPEAT_DELAY {
            return (pressed, 0);
        }
        if self.last_fire.is_some_and(|t| now.saturating_duration_since(t) < REPEAT_EVERY) {
            return (pressed, 0);
        }
        self.last_fire = Some(now);
        (pressed, dirs)
    }

    pub fn held(&self) -> u32 {
        self.prev
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_sony_and_xinput_to_the_same_buttons() {
        // R1 + D-pad down on a DualSense / DS4.
        assert_eq!(from_sony(0x04, 0x02), MENU_COMBO);
        assert_eq!(from_sony(0x18, 0x10), X | VIEW);
        assert_eq!(from_sony(0x08, 0x00), 0);
        assert_eq!(from_sony(0x25, 0x00), A | DOWN | LEFT);
        // RB + D-pad down on an Xbox pad.
        assert_eq!(from_xinput(0x0200 | 0x0002), MENU_COMBO);
    }

    #[cfg(all(not(pengvin), feature = "vise"))]
    #[test]
    fn response_chord_requires_r3_first_on_the_same_pad() {
        let mut pad = ResponseChord::default();
        let mut other_pad = ResponseChord::default();
        let consumed = RESPONSE_LEFT_RESERVED | RESPONSE_LEFT_CONSUMED;
        assert_eq!(pad.update(true, false, true), (false, 0));
        assert_eq!(pad.update(true, true, true), (false, RESPONSE_LEFT_RESERVED)); // Left was already down.
        assert_eq!(pad.update(true, true, false), (false, RESPONSE_LEFT_RESERVED));
        assert_eq!(other_pad.update(true, false, true), (false, 0));
        assert_eq!(pad.update(true, true, true), (true, consumed));
        assert_eq!(pad.update(true, true, true), (false, consumed));
        assert_eq!(pad.update(false, false, true), (false, consumed)); // Release R3 first and leave the seat.
        assert_eq!(pad.update(true, false, false), (false, 0));
        assert_eq!(pad.update(false, true, true), (false, 0));
    }

    #[test]
    fn repeater_fires_once_then_repeats_while_held() {
        let t0 = Instant::now();
        let mut r = Repeater::default();
        assert_eq!(r.update(DOWN, t0), (DOWN, 0));
        assert_eq!(r.update(DOWN, t0 + Duration::from_millis(100)), (0, 0));
        assert_eq!(r.update(DOWN, t0 + Duration::from_millis(400)), (0, DOWN));
        assert_eq!(r.update(DOWN, t0 + Duration::from_millis(450)), (0, 0));
        assert_eq!(r.update(DOWN, t0 + Duration::from_millis(500)), (0, DOWN));
        assert_eq!(r.update(0, t0 + Duration::from_millis(520)), (0, 0));
        assert_eq!(r.update(A, t0 + Duration::from_millis(540)), (A, 0));
    }
}
