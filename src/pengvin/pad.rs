// SPDX-License-Identifier: GPL-3.0-or-later
//! The game's pad: turns PengVIn's pad state into the numbering the remap rules
//! use, and puts remapped buttons, trackpad sticks and tilt steering into it.

use super::abi::{self, Pad};
use super::with_host;
use std::sync::atomic::{AtomicU32, Ordering};
use crate::remap::{self, GameCtx};
use crate::{gyro, input, steering};

/// The slot the player uses. Everything here applies to this one only.
const SLOT: u32 = 0;
const TOUCHPAD_CLICK: i32 = 20;

/// `(PengVIn bit, XInput bit, SDL button, overlay button)`.
const BUTTONS: [(u32, u16, u32, u32); 14] = [
    (abi::PAD_A, remap::XI_A, 0, input::A),
    (abi::PAD_B, remap::XI_B, 1, input::B),
    (abi::PAD_X, remap::XI_X, 2, input::X),
    (abi::PAD_Y, remap::XI_Y, 3, input::Y),
    (abi::PAD_VIEW, remap::XI_BACK, 4, input::VIEW),
    (abi::PAD_MENU, remap::XI_START, 6, 0),
    (abi::PAD_LS, remap::XI_LS, 7, 0),
    (abi::PAD_RS, remap::XI_RS, 8, 0),
    (abi::PAD_LB, remap::XI_LB, 9, input::LB),
    (abi::PAD_RB, remap::XI_RB, 10, input::RB),
    (abi::PAD_UP, remap::XI_UP, 11, input::UP),
    (abi::PAD_DOWN, remap::XI_DOWN, 12, input::DOWN),
    (abi::PAD_LEFT, remap::XI_LEFT, 13, input::LEFT),
    (abi::PAD_RIGHT, remap::XI_RIGHT, 14, input::RIGHT),
];

fn to_xinput(buttons: u32) -> u16 {
    BUTTONS.iter().filter(|b| buttons & b.0 != 0).fold(0, |all, b| all | b.1)
}

fn from_xinput(buttons: u16) -> u32 {
    BUTTONS.iter().filter(|b| buttons & b.1 != 0).fold(0, |all, b| all | b.0)
}

/// What the player really holds, before any mod changed it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Held {
    pub pad: Pad,
    /// Buttons the game's pad has no room for (`abi::EXTRA_*`).
    pub extras: u32,
}

pub fn read() -> Option<Held> {
    with_host(|h| {
        let mut held = Held::default();
        // SAFETY: the host lends these functions until shutdown; `pad` is a whole pad.
        unsafe {
            if !h.input.pad_state?(SLOT, &mut held.pad) {
                return None;
            }
            if let Some(more) = h.input_more
                && let Some(extras) = more.pad_extras
            {
                held.extras = extras(more.ctx, SLOT);
            }
        }
        Some(held)
    })?
}

fn touchpad_clicked() -> bool {
    with_host(|h| {
        let more = h.input_more?;
        // SAFETY: as in `read`.
        Some(unsafe { more.pad_extras?(more.ctx, SLOT) } & abi::EXTRA_TOUCHPAD != 0)
    })
    .flatten()
    .unwrap_or(false)
}

impl Held {
    /// The held buttons as SDL gamepad button bits (`btnN` in the rules).
    pub fn sdl_buttons(&self) -> u32 {
        let mut buttons = self.pad.buttons;
        // PengVIn sends a click of the touchpad to the game as View.
        if self.extras & abi::EXTRA_TOUCHPAD != 0 {
            buttons &= !abi::PAD_VIEW;
        }
        let mut out = BUTTONS.iter().filter(|b| buttons & b.0 != 0).fold(0, |all, b| all | 1 << b.2);
        for (extra, button) in [(abi::EXTRA_CREATE, 4), (abi::EXTRA_GUIDE, 5), (abi::EXTRA_TOUCHPAD, TOUCHPAD_CLICK)] {
            if self.extras & extra != 0 {
                out |= 1 << button;
            }
        }
        out
    }

    /// The held buttons as the settings overlay knows them.
    pub fn menu_buttons(&self) -> u32 {
        BUTTONS.iter().filter(|b| self.pad.buttons & b.0 != 0).fold(0, |all, b| all | b.3)
    }

    /// Remapped L2 and R3 for activation, plus the physical R2 travel for scoped aim.
    pub fn aim(&self, ctx: GameCtx) -> (f32, bool, f32) {
        let l2 = remap::sdl_axis(4, axis(self.pad.left_trigger), ctx);
        let r3 = remap::sdl_button(8, self.pad.buttons & abi::PAD_RS != 0, ctx);
        (f32::from(l2.max(0)) / f32::from(i16::MAX), r3, self.pad.right_trigger)
    }
}

fn axis(v: f32) -> i16 {
    (v.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16
}

/// Buttons held in the overlay and not let go since, so that the B that closes it
/// isn't a B in the game.
static OVERLAY_HELD: AtomicU32 = AtomicU32::new(0);

/// To be called right before the overlay closes: the game may not have seen the
/// press that closes it yet.
pub fn overlay_closing() {
    if let Some(held) = read() {
        OVERLAY_HELD.fetch_or(held.pad.buttons, Ordering::AcqRel);
    }
}

/// Changes the pad on its way to the game. Returns the buttons to hide from it.
pub fn on_gamepad(slot: u32, connected: bool, pad: &mut Pad) -> u32 {
    if crate::menu::is_open() {
        // The overlay is driven with the pad: keep all of it from the game.
        if slot == SLOT {
            OVERLAY_HELD.fetch_or(pad.buttons, Ordering::AcqRel);
        }
        return u32::MAX;
    }
    if connected && slot == SLOT {
        let held = OVERLAY_HELD.load(Ordering::Acquire) & pad.buttons;
        OVERLAY_HELD.store(held, Ordering::Release);
        pad.buttons &= !held;
        let ctx = gyro::game_ctx();
        apply_remap(pad, touchpad_clicked(), ctx);
        let steer = steering::current_value();
        if steer != 0.0 {
            pad.left_x = (pad.left_x + steer).clamp(-1.0, 1.0);
        }
    }
    0
}

fn apply_remap(pad: &mut Pad, touchpad_clicked: bool, ctx: GameCtx) {
    // View that comes from the touchpad belongs to btn20, not to btn4.
    let from_touchpad = if touchpad_clicked { pad.buttons & abi::PAD_VIEW } else { 0 };
    let before = to_xinput(pad.buttons & !from_touchpad);
    let mut buttons = before;
    let (lt, rt) = (trigger(pad.left_trigger), trigger(pad.right_trigger));
    let (mut new_lt, mut new_rt) = (lt, rt);
    remap::apply(&mut buttons, &mut new_lt, &mut new_rt, ctx);
    let (gone, added) = (before & !buttons, buttons & !before);
    pad.buttons = pad.buttons & !from_xinput(gone) | from_xinput(added);
    if from_touchpad != 0 && added & remap::XI_BACK == 0 {
        if remap::sdl_button(TOUCHPAD_CLICK, true, ctx) {
            pad.buttons |= from_touchpad;
        } else {
            pad.buttons &= !from_touchpad;
        }
    }
    if new_lt != lt {
        pad.left_trigger = f32::from(new_lt) / 255.0;
    }
    if new_rt != rt {
        pad.right_trigger = f32::from(new_rt) / 255.0;
    }
    // SDL's stick axes grow downwards, PengVIn's upwards.
    for (n, value, sign) in [
        (0, &mut pad.left_x, 1.0),
        (1, &mut pad.left_y, -1.0),
        (2, &mut pad.right_x, 1.0),
        (3, &mut pad.right_y, -1.0),
    ] {
        let real = axis(*value * sign);
        let new = remap::sdl_axis(n, real, ctx);
        if new != real {
            *value = f32::from(new) / f32::from(i16::MAX) * sign;
        }
    }
}

fn trigger(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_survive_the_round_trip_and_keep_their_names() {
        for (bit, xi, sdl, _) in BUTTONS {
            assert_eq!(from_xinput(to_xinput(bit)), bit);
            assert_eq!(to_xinput(bit), xi);
            let held = Held { pad: Pad { buttons: bit, ..Pad::default() }, extras: 0 };
            assert_eq!(held.sdl_buttons(), 1 << sdl);
        }
        let combo = Held { pad: Pad { buttons: abi::PAD_RB | abi::PAD_DOWN, ..Pad::default() }, extras: 0 };
        assert_eq!(combo.menu_buttons(), input::MENU_COMBO);
    }

    #[test]
    fn a_touchpad_click_is_btn20_and_create_is_btn4() {
        let click = Held { pad: Pad { buttons: abi::PAD_VIEW, ..Pad::default() }, extras: abi::EXTRA_TOUCHPAD };
        assert_eq!(click.sdl_buttons(), 1 << 20);
        let create = Held { pad: Pad::default(), extras: abi::EXTRA_CREATE };
        assert_eq!(create.sdl_buttons(), 1 << 4);
    }
}
