// SPDX-License-Identifier: GPL-3.0-or-later
//! The `XInputGetState` hook of the Windows build: hands remapped buttons and
//! tilt steering to the game, and holds the pad back while the overlay is open.
//! (On PengVIn `pengvin::pad` does this job.)

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use minhook::MinHook;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::w;

use crate::steering::current_value;

type XInputGetStateFn = unsafe extern "system" fn(u32, *mut XInputState) -> u32;
static ORIG_XINPUT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static XI_CALLS: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
static INJECT_LOGS: AtomicU32 = AtomicU32::new(0);

/// `(last change made to the pad state, packet number offset)`.
static PACKET: Mutex<(u32, u32)> = Mutex::new((0, 0));

/// Amount to add to the packet number: goes up by one each time the remap
/// layer's change to the pad state differs from the previous call's, because
/// games may skip a state whose packet number has not moved.
fn packet_offset(last: &mut (u32, u32), change: u32) -> u32 {
    if last.0 != change {
        *last = (change, last.1.wrapping_add(1));
    }
    last.1
}

/// How many times the game (or its layer) has called the hooked `XInputGetState`, per slot.
pub fn xinput_call_counts() -> [u32; 4] {
    [0, 1, 2, 3].map(|i| XI_CALLS[i].load(Ordering::Relaxed))
}

#[repr(C)]
#[derive(Default)]
struct XInputGamepad {
    buttons: u16,
    left_trigger: u8,
    right_trigger: u8,
    thumb_lx: i16,
    thumb_ly: i16,
    thumb_rx: i16,
    thumb_ry: i16,
}

#[repr(C)]
#[derive(Default)]
struct XInputState {
    packet_number: u32,
    gamepad: XInputGamepad,
}

unsafe extern "system" fn xinput_get_state_detour(user_index: u32, state: *mut XInputState) -> u32 {
    let orig_addr = ORIG_XINPUT.load(Ordering::Acquire);
    if orig_addr == 0 {
        return 1167; // ERROR_DEVICE_NOT_CONNECTED
    }
    let orig: XInputGetStateFn = unsafe { std::mem::transmute(orig_addr) };
    let res = unsafe { orig(user_index, state) };
    if let Some(calls) = XI_CALLS.get(user_index as usize)
        && calls.fetch_add(1, Ordering::Relaxed) == 0
    {
        let buttons = if res == 0 && !state.is_null() { unsafe { (*state).gamepad.buttons } } else { 0 };
        tracing::info!(user_index, result = res, buttons = format_args!("{buttons:#06x}"), "GyroAim XInputGetState first call");
    }
    if res != 0 || state.is_null() {
        return res;
    }
    if crate::menu::is_open() {
        // The menu is driven with the D-pad / A / B: keep those presses (and
        // the sticks) from also reaching the game. Flipping the top bit of the
        // packet number makes the game re-read the real state once it closes.
        unsafe {
            (*state).packet_number ^= 0x8000_0000;
            (*state).gamepad = XInputGamepad::default();
        }
        return res;
    }
    if user_index == 0 {
        // Context-aware remap of extra inputs (grips, trackpads) onto Xbox buttons.
        let (injected, change) = unsafe {
            let gp = &mut (*state).gamepad;
            let (buttons, lt, rt) = (gp.buttons, gp.left_trigger, gp.right_trigger);
            let injected = crate::remap::apply(
                &mut gp.buttons,
                &mut gp.left_trigger,
                &mut gp.right_trigger,
                crate::gyro::game_ctx(),
            );
            let change = u32::from(buttons ^ gp.buttons)
                | u32::from(lt != gp.left_trigger) << 16
                | u32::from(rt != gp.right_trigger) << 17;
            (injected, change)
        };
        if injected {
            if INJECT_LOGS.fetch_add(1, Ordering::Relaxed) < 10 {
                tracing::info!(
                    driving = crate::gyro::driving_seat(),
                    blocked = crate::gyro::world_paused(),
                    buttons = format_args!("{:#06x}", unsafe { (*state).gamepad.buttons }),
                    "GyroAim remap injected into XInput slot 0"
                );
            }
        }
        let offset = packet_offset(&mut PACKET.lock().unwrap_or_else(|e| e.into_inner()), change);
        unsafe { (*state).packet_number = (*state).packet_number.wrapping_add(offset) };
        let steer = current_value();
        if steer != 0.0 {
            let cur = unsafe { f32::from((*state).gamepad.thumb_lx) / 32767.0 };
            let next = (cur + steer).clamp(-1.0, 1.0);
            unsafe {
                (*state).gamepad.thumb_lx = (next * 32767.0).round() as i16;
            }
        }
    }
    res
}

fn loaded_xinput_get_state() -> Option<XInputGetStateFn> {
    unsafe {
        let module = [w!("xinput1_4.dll"), w!("xinput9_1_0.dll"), w!("xinput1_3.dll")]
            .into_iter()
            .map(|name| GetModuleHandleW(name))
            .find(|m| !m.is_null())?;
        let target = GetProcAddress(module, c"XInputGetState".as_ptr().cast())?;
        Some(std::mem::transmute::<unsafe extern "system" fn() -> isize, XInputGetStateFn>(target))
    }
}

/// Reads one XInput slot's buttons without the menu masking or steering
/// applied (`None` when no XInput DLL is loaded or the slot is empty).
pub fn xinput_raw_buttons(user_index: u32) -> Option<u16> {
    let orig_addr = ORIG_XINPUT.load(Ordering::Acquire);
    let get: XInputGetStateFn = if orig_addr != 0 {
        unsafe { std::mem::transmute::<usize, XInputGetStateFn>(orig_addr) }
    } else {
        loaded_xinput_get_state()?
    };
    let mut state = XInputState::default();
    (unsafe { get(user_index, &mut state) } == 0).then_some(state.gamepad.buttons)
}

/// Hooks `xinput1_4.dll!XInputGetState` (when loaded) so gyro steering blends
/// cleanly into the driver's left stick without patching game memory, and the
/// menu can hold controller input back from the game while it is open.
/// Returns `false` while no XInput DLL is loaded yet, so the caller can retry.
pub fn install_xinput_hook() -> bool {
    if ORIG_XINPUT.load(Ordering::Acquire) != 0 {
        return true;
    }
    let Some(target) = loaded_xinput_get_state() else {
        return false;
    };
    let target = target as *mut c_void;
    unsafe {
        match MinHook::create_hook(target, xinput_get_state_detour as *const () as *mut c_void) {
            Ok(orig) => {
                ORIG_XINPUT.store(orig as usize, Ordering::Release);
                if let Err(err) = MinHook::enable_hook(target) {
                    tracing::warn!(?err, "GyroAim failed to enable XInputGetState hook");
                } else {
                    tracing::info!("GyroAim hooked XInputGetState (gyro steering + menu input)");
                }
            }
            Err(err) => {
                tracing::warn!(?err, "GyroAim failed to create XInputGetState hook");
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_offset_moves_whenever_the_injected_input_changes() {
        let mut last = (0, 0);
        assert_eq!(packet_offset(&mut last, 0), 0);
        assert_eq!(packet_offset(&mut last, 0x100), 1);
        assert_eq!(packet_offset(&mut last, 0x100), 1);
        assert_eq!(packet_offset(&mut last, 0x2100), 2, "a second button while the first is held");
        assert_eq!(packet_offset(&mut last, 0), 3);
    }
}
