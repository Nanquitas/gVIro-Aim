// SPDX-License-Identifier: GPL-3.0-or-later
//! Blocks native game control actions while the settings overlay is open so
//! pads read directly by the game (PlayStation HID on Native) do not act
//! behind it. Moving, steering, pedals, camera, aiming and firing stay usable.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::{input, menu};

/// `PAD::DISABLE_CONTROL_ACTION(pad_index, control, disable_related_actions)`.
pub(crate) const DISABLE_CONTROL_ACTION: u64 = 0xF863_0943_0166_4992;

const MENU_BUTTONS: u32 = input::UP
    | input::DOWN
    | input::LEFT
    | input::RIGHT
    | input::A
    | input::B
    | input::Y
    | input::LB
    | input::RB;

const RELEASE_TAIL: Duration = Duration::from_millis(300);

// The menu control action lists below (`ACTION_NAMES` and `ACTION_RAW_HASHES`)
// are from Kerosene (https://github.com/ACDevkit/Kerosene, src/pads.cpp):
//
// MIT License
//
// Copyright (c) 2026 ACDevkit and the Kerosene contributors (https://github.com/ACDevkit/Kerosene, https://kerosene.gg)
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.
const ACTION_NAMES: &[&str] = &[
    "INPUT_SPRINT", "INPUT_JUMP", "INPUT_ENTER", "INPUT_DUCK", "INPUT_COVER", "INPUT_DIVE", "INPUT_RELOAD", "INPUT_TALK",
    "INPUT_PICKUP", "INPUT_ARREST", "INPUT_DETONATE", "INPUT_SCOPED_DETONATE", "INPUT_PHONE",
    "INPUT_CELLPHONE_CANCEL", "INPUT_SPECIAL_ABILITY", "INPUT_SPECIAL_ABILITY_PC", "INPUT_CHARACTER_WHEEL",
    "INPUT_SWITCH_CHARACTER", "INPUT_MULTIPLAYER_INFO", "INPUT_PLAYER_MENU", "INPUT_HUD_SPECIAL", "INPUT_REVEAL_HUD",
    "INPUT_EXPAND_RADAR", "INPUT_DYNAMIC_SCENARIO", "INPUT_OPEN_EMOTE_WHEEL", "INPUT_EMOTE_ACTION", "INPUT_EMOTE_GREET",
    "INPUT_EMOTE_COMM", "INPUT_CONTEXT", "INPUT_CONTEXT_SECONDARY", "INPUT_CONTEXT_A", "INPUT_CONTEXT_B",
    "INPUT_CONTEXT_ACTION", "INPUT_INTERACT_LOCKON", "INPUT_INTERACT_LOCKON_NEG", "INPUT_INTERACT_LOCKON_ROB",
    "INPUT_INTERACT_LOCKON_Y", "INPUT_INTERACT_LOCKON_A", "INPUT_INTERACT_OPTION1", "INPUT_INTERACT_OPTION2",
    "INPUT_LOOT", "INPUT_LOOT2", "INPUT_LOOT3", "INPUT_LOOT_AMMO", "INPUT_LOOT_ALIVE_COMPONENT", "INPUT_FEED_INTERACT",
    "INPUT_PICKUP_CARRIABLE", "INPUT_PICKUP_CARRIABLE2", "INPUT_PLACE_CARRIABLE_ONTO_PARENT", "INPUT_CARRIABLE_SUICIDE",
    "INPUT_CARRIABLE_BREAK_FREE", "INPUT_INTERACT_HIT_CARRIABLE", "INPUT_SHOP_BUY", "INPUT_SHOP_SELL",
    "INPUT_SHOP_SPECIAL", "INPUT_SHOP_INSPECT", "INPUT_SHOP_CHANGE_CURRENCY", "INPUT_MINIGAME_QUIT",
    "INPUT_OPEN_WHEEL_MENU", "INPUT_SELECT_ITEM_WHEEL", "INPUT_SELECT_NEXT_WHEEL", "INPUT_QUICK_SELECT_INSPECT",
    "INPUT_QUICK_SELECT_SECONDARY_NAV_NEXT", "INPUT_QUICK_SELECT_SECONDARY_NAV_PREV", "INPUT_HUD_QUICK_SELECT_NEXT_ITEM",
    "INPUT_HUD_QUICK_SELECT_PREV_ITEM", "INPUT_QUICK_USE_ITEM", "INPUT_QUICK_EQUIP_ITEM", "INPUT_NEXT_WEAPON",
    "INPUT_PREV_WEAPON", "INPUT_SELECT_NEXT_WEAPON", "INPUT_SELECT_PREV_WEAPON", "INPUT_SELECT_WEAPON_UNARMED",
    "INPUT_SELECT_WEAPON_MELEE", "INPUT_SELECT_WEAPON_HANDGUN", "INPUT_SELECT_WEAPON_SHOTGUN", "INPUT_SELECT_WEAPON_SMG",
    "INPUT_SELECT_WEAPON_AUTO_RIFLE", "INPUT_SELECT_WEAPON_SNIPER", "INPUT_SELECT_WEAPON_HEAVY",
    "INPUT_SELECT_WEAPON_SPECIAL", "INPUT_TOGGLE_HOLSTER", "INPUT_VEH_TOGGLE_HOLSTER", "INPUT_DROP_WEAPON",
    "INPUT_DROP_AMMO", "INPUT_SWITCH_SHOULDER", "INPUT_SWITCH_FIRING_MODE", "INPUT_WEAPON_SPECIAL",
    "INPUT_WEAPON_SPECIAL_TWO", "INPUT_MELEE_ATTACK", "INPUT_MELEE_ATTACK_LIGHT", "INPUT_MELEE_ATTACK_HEAVY",
    "INPUT_MELEE_BLOCK", "INPUT_MELEE_COUNTER", "INPUT_MELEE_GRAPPLE", "INPUT_MELEE_GRAPPLE_ATTACK", "INPUT_VEH_EXIT",
    "INPUT_VEH_DUCK", "INPUT_VEH_HORN", "INPUT_VEH_HEADLIGHT", "INPUT_VEH_HEADLIGHT_NEXT", "INPUT_VEH_ROOF",
    "INPUT_VEH_JUMP", "INPUT_VEH_GRAPPLING_HOOK", "INPUT_VEH_SHUFFLE", "INPUT_VEH_DROP_PROJECTILE",
    "INPUT_VEH_NEXT_RADIO", "INPUT_VEH_PREV_RADIO", "INPUT_VEH_NEXT_RADIO_TRACK", "INPUT_VEH_PREV_RADIO_TRACK",
    "INPUT_VEH_SELECT_NEXT_WEAPON", "INPUT_VEH_SELECT_PREV_WEAPON", "INPUT_VEH_FLY_SELECT_NEXT_WEAPON",
    "INPUT_VEH_FLY_SELECT_PREV_WEAPON", "INPUT_VEH_FLY_SELECT_TARGET_LEFT", "INPUT_VEH_FLY_SELECT_TARGET_RIGHT",
    "INPUT_VEH_FLY_VERTICAL_FLIGHT_MODE",
    "INPUT_PARACHUTE_DEPLOY", "INPUT_PARACHUTE_DETACH", "INPUT_PARACHUTE_SMOKE", "INPUT_PARACHUTE_PRECISION_LANDING",
    "INPUT_SCRIPT_RDOWN", "INPUT_SCRIPT_RRIGHT", "INPUT_SCRIPT_PAD_UP", "INPUT_SCRIPT_PAD_DOWN", "INPUT_SCRIPT_PAD_LEFT",
    "INPUT_SCRIPT_PAD_RIGHT", "INPUT_CURSOR_ACCEPT", "INPUT_CURSOR_CANCEL", "INPUT_FRONTEND_UP", "INPUT_FRONTEND_DOWN",
    "INPUT_FRONTEND_LEFT", "INPUT_FRONTEND_RIGHT", "INPUT_FRONTEND_ACCEPT", "INPUT_FRONTEND_CANCEL",
    "INPUT_FRONTEND_NAV_UP", "INPUT_FRONTEND_NAV_DOWN", "INPUT_FRONTEND_NAV_LEFT", "INPUT_FRONTEND_NAV_RIGHT",
    "INPUT_GAME_MENU_UP", "INPUT_GAME_MENU_DOWN", "INPUT_GAME_MENU_LEFT", "INPUT_GAME_MENU_RIGHT",
    "INPUT_GAME_MENU_ACCEPT", "INPUT_GAME_MENU_CANCEL",
    "INPUT_SELECT_RADAR_MODE", "INPUT_CINEMATIC_CAM_EXIT",
    "INPUT_VEH_RADIO_ON_OFF", "INPUT_VEH_OPEN_VEHICLE_MENU", "INPUT_VEH_INDICATOR_LEFT", "INPUT_VEH_INDICATOR_RIGHT",
    "INPUT_OPEN_PHOTO_MODE", "INPUT_PHONE_CAMERA", "INPUT_PHONE_CAMERA_TAP", "INPUT_TOGGLE_WEAPON_SCOPE",
];

// Unnamed D-pad actions from the build 1.0.2.1 control table.
const ACTION_RAW_HASHES: &[u32] = &[
    0x548B_5C3F, 0x8A7B_8833, 0xF848_0EED, // Down
    0x2019_0AB4, 0x23B3_BDBA, 0x2872_5E5D, 0x35FE_20E3, 0x41E8_0497, 0x51B5_B887, 0x52BE_9169, 0x5D1B_FA76, 0x953B_1C10,
    0xF72F_6DE8, // Right
    0x125A_70E5, 0x4689_11EE, 0x6BE9_C207, 0xF3B8_79F1, // Up
];

const LEFT_PAD_RAW_HASHES: &[u32] = &[
    0x1C69_712E, 0x3C99_CA5C, 0x540B_2C5C, 0x73AE_2036, 0x7851_FB31, 0x7D7C_F35A, 0x9046_260A, 0x9EDC_8D65, 0xB727_B129,
    0xC977_92B7, 0xE0D7_5B00, 0xE4FB_A92E,
];

const fn joaat(name: &str) -> u32 {
    let bytes = name.as_bytes();
    let mut hash = 0u32;
    let mut i = 0;
    while i < bytes.len() {
        hash = hash.wrapping_add(bytes[i].to_ascii_lowercase() as u32);
        hash = hash.wrapping_add(hash << 10);
        hash ^= hash >> 6;
        i += 1;
    }
    hash = hash.wrapping_add(hash << 3);
    hash ^= hash >> 11;
    hash = hash.wrapping_add(hash << 15);
    hash
}

const ACTION_COUNT: usize = ACTION_NAMES.len() + ACTION_RAW_HASHES.len() + LEFT_PAD_RAW_HASHES.len();
const ACTIONS: [u32; ACTION_COUNT] = {
    let mut out = [0u32; ACTION_COUNT];
    let mut i = 0;
    while i < ACTION_NAMES.len() {
        out[i] = joaat(ACTION_NAMES[i]);
        i += 1;
    }
    let mut j = 0;
    while j < ACTION_RAW_HASHES.len() {
        out[i + j] = ACTION_RAW_HASHES[j];
        j += 1;
    }
    let mut k = 0;
    while k < LEFT_PAD_RAW_HASHES.len() {
        out[i + j + k] = LEFT_PAD_RAW_HASHES[k];
        k += 1;
    }
    out
};

#[cfg(feature = "vise")]
pub(crate) fn block_response_left(mut disable: impl FnMut(u32)) {
    const LEFT_PAD_VEHICLE_ACTIONS: &[u32] = &[
        joaat("INPUT_VEH_PREV_RADIO"),
        joaat("INPUT_VEH_PREV_RADIO_TRACK"),
        joaat("INPUT_VEH_SELECT_PREV_WEAPON"),
        joaat("INPUT_VEH_FLY_SELECT_PREV_WEAPON"),
        joaat("INPUT_VEH_FLY_SELECT_TARGET_LEFT"),
        joaat("INPUT_VEH_INDICATOR_LEFT"),
        joaat("INPUT_SCRIPT_PAD_LEFT"),
    ];
    for &action in LEFT_PAD_RAW_HASHES.iter().chain(LEFT_PAD_VEHICLE_ACTIONS) {
        disable(action);
    }
}

#[derive(Default)]
struct Guard {
    open: bool,
    held_at_close: u32,
    released_at: Option<Instant>,
}

impl Guard {
    /// Returns whether control actions should be disabled this frame.
    /// `poll_buttons` is called only while closing or waiting for buttons held
    /// at close to be released.
    fn update(&mut self, open: bool, now: Instant, mut poll_buttons: impl FnMut() -> u32) -> bool {
        if open {
            self.open = true;
            self.held_at_close = 0;
            self.released_at = None;
            return true;
        }
        if self.open {
            self.open = false;
            self.held_at_close = poll_buttons() & MENU_BUTTONS;
            self.released_at = (self.held_at_close == 0).then_some(now);
            return true;
        }
        if self.held_at_close != 0 {
            self.held_at_close &= poll_buttons();
            if self.held_at_close == 0 {
                self.released_at = Some(now);
            }
            return true;
        }
        if self.released_at.is_some_and(|at| now.saturating_duration_since(at) < RELEASE_TAIL) {
            return true;
        }
        self.released_at = None;
        false
    }
}

static GUARD: Mutex<Guard> = Mutex::new(Guard {
    open: false,
    held_at_close: 0,
    released_at: None,
});
static FIRST_BLOCK: AtomicBool = AtomicBool::new(true);

/// Updates the menu guard once per script frame and calls `disable` for each
/// blocked action hash while active.
pub(crate) fn tick(mut disable: impl FnMut(u32)) {
    let blocking = {
        let mut guard = GUARD.lock().unwrap_or_else(PoisonError::into_inner);
        guard.update(menu::is_open(), Instant::now(), input::poll)
    };
    if !blocking {
        return;
    }
    if FIRST_BLOCK.swap(false, Ordering::AcqRel) {
        tracing::info!(actions = ACTIONS.len(), "GyroAim menu guard blocking pad actions");
    }
    for &action in &ACTIONS {
        disable(action);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn joaat_matches_known_values() {
        assert_eq!(joaat("adder"), 0xB779_A091);
        assert_eq!(joaat("ADDER"), 0xB779_A091);
        assert_eq!(joaat("Adder"), 0xB779_A091);
        assert_eq!(joaat(""), 0);
    }

    #[test]
    fn action_list_has_expected_entries_and_excludes_movement_and_combat() {
        assert_eq!(ACTION_NAMES.len(), 155);
        assert_eq!(ACTION_RAW_HASHES.len() + LEFT_PAD_RAW_HASHES.len(), 29);
        assert_eq!(ACTIONS.len(), ACTION_COUNT);

        let mut seen = HashSet::new();
        for &hash in &ACTIONS {
            assert!(seen.insert(hash), "duplicate action hash {hash:#010x}");
        }

        assert!(ACTIONS.contains(&joaat("INPUT_PHONE")));
        assert!(ACTIONS.contains(&joaat("INPUT_FRONTEND_UP")));

        for excluded in [
            "INPUT_ATTACK",
            "INPUT_AIM",
            "INPUT_MOVE_LR",
            "INPUT_MOVE_UD",
            "INPUT_LOOK_LR",
            "INPUT_LOOK_UD",
            "INPUT_VEH_ACCELERATE",
            "INPUT_VEH_BRAKE",
            "INPUT_VEH_MOVE_LR",
        ] {
            assert!(!ACTIONS.contains(&joaat(excluded)), "{excluded} must not be blocked");
        }
    }

    #[test]
    fn guard_blocks_while_open_and_until_held_buttons_are_released_plus_tail() {
        let t0 = Instant::now();
        let mut guard = Guard::default();
        let polls = Cell::new(0u32);
        let poll = |buttons| {
            polls.set(polls.get() + 1);
            buttons
        };

        // Idle never polls.
        assert!(!guard.update(false, t0, || poll(input::B)));
        assert_eq!(polls.get(), 0);

        // Open blocks without polling.
        assert!(guard.update(true, t0, || poll(0)));
        assert!(guard.update(true, t0 + Duration::from_millis(50), || poll(0)));
        assert_eq!(polls.get(), 0);

        // Closing with B held keeps blocking past 300 ms while B stays held.
        let t_close = t0 + Duration::from_millis(100);
        assert!(guard.update(false, t_close, || poll(input::B)));
        assert!(guard.update(false, t_close + Duration::from_millis(500), || poll(input::B | input::A)));
        assert_eq!(polls.get(), 2);

        // Releasing B while A (pressed after close) remains held starts the 300 ms tail.
        let t_release = t_close + Duration::from_millis(600);
        assert!(guard.update(false, t_release, || poll(input::A)));
        assert_eq!(polls.get(), 3);

        // The tail does not poll and a new press does not extend it.
        assert!(guard.update(false, t_release + Duration::from_millis(299), || poll(input::A | input::UP)));
        assert!(!guard.update(false, t_release + Duration::from_millis(300), || poll(input::A | input::UP)));
        assert!(!guard.update(false, t_release + Duration::from_millis(500), || poll(input::B)));
        assert_eq!(polls.get(), 3);

        // Opening again restarts blocking cleanly.
        assert!(guard.update(true, t_release + Duration::from_millis(600), || poll(0)));
        assert_eq!(polls.get(), 3);
    }
}
