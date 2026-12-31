// SPDX-License-Identifier: GPL-3.0-or-later
//! Steering through VISE's script tick, independently of Windows' XInput devices.

use std::ffi::c_void;
use std::mem::size_of;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU8, Ordering};
use std::time::Instant;

use crate::{config, game, gyro, menu, steering, vodka};

#[path = "vise_menu.rs"]
pub(super) mod pause;

const OK: i32 = 0;
const ABI_MISMATCH: i32 = 2;
const UNAVAILABLE: i32 = 7;
const PLAYER_PED: u64 = 0x6471_F11F_F69D_8A77;
const VEHICLE_IN_USE: u64 = 0xE5D1_5782_9F6B_52FE;
const PED_IN_SEAT: u64 = 0x8F49_AC99_44BF_22DD;
const ENTITY_MODEL: u64 = 0x6DEF_2C9A_2589_560C;
const IS_CAR: u64 = 0x5385_2E42_645E_00E9;
const PHONE_ACTIVE: u64 = 0x7030_AF24_5D52_AA90;
const SET_VEHICLE_INPUT_FLOAT: u64 = 0x67EC_BD98_2B3D_09A5;
const STEERING_INPUT: u64 = 0x74D5_E091;

static HOST: AtomicPtr<Host> = AtomicPtr::new(ptr::null_mut());
static DRIVING: AtomicU8 = AtomicU8::new(0);
static FIRST_TICK: AtomicBool = AtomicBool::new(true);
static OUTPUTS: AtomicU8 = AtomicU8::new(0);

#[repr(C)]
#[derive(Clone, Copy)]
struct View {
    data: *const u8,
    len: usize,
}

impl View {
    fn new(text: &str) -> Self {
        Self { data: text.as_ptr(), len: text.len() }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Handle {
    id: u32,
    generation: u32,
}

#[repr(C)]
struct NativeCall {
    size: u32,
    arg_count: u32,
    return_count: u32,
    flags: u32,
    args: [u64; 32],
    returns: [u64; 4],
}

type Tick = extern "C" fn(*mut c_void, f64);
type Invoke = unsafe extern "C" fn(*mut c_void, u64, *mut NativeCall) -> i32;

/// Prefix of vise_host_api_v1 through ABI 1.2's menu state query.
#[repr(C)]
pub struct Host {
    size: u32,
    major: u16,
    minor: u16,
    ctx: *mut c_void,
    log: Option<unsafe extern "C" fn(*mut c_void, i32, View)>,
    register_tick: Option<unsafe extern "C" fn(*mut c_void, Tick, *mut c_void, *mut Handle) -> i32>,
    unregister_tick: Option<unsafe extern "C" fn(*mut c_void, Handle) -> i32>,
    query_capability: usize,
    register_ui: usize,
    unregister_ui: usize,
    invoke_native: Option<Invoke>,
    invoke_interface: usize,
    resolve_native_name: usize,
    is_menu_open: Option<unsafe extern "C" fn(*mut c_void, *mut i32) -> i32>,
}

#[repr(C)]
pub struct Info {
    size: u32,
    major: u16,
    minor: u16,
    name: View,
    version: View,
    author: View,
}

/// None lets the standalone version continue using the original seat detector.
pub(super) fn driver_seat() -> Option<bool> {
    match DRIVING.load(Ordering::Acquire) {
        0 => None,
        state => Some(state == 2),
    }
}

/// # Safety
/// VISE provides a borrowed host table that lives until shutdown, and writable plugin info.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vise_plugin_init(host: *const Host, info: *mut Info) -> i32 {
    if host.is_null() || info.is_null() {
        return ABI_MISMATCH;
    }
    // SAFETY: VISE's ABI header is the first eight bytes of any host table.
    if unsafe { (*host).major != 1 || (*host).minor < 2 || (*host).size < size_of::<Host>() as u32 } {
        return ABI_MISMATCH;
    }
    // SAFETY: the size check above covers every field used below.
    let api = unsafe { &*host };
    let (Some(register), Some(unregister), Some(_), Some(_)) =
        (api.register_tick, api.unregister_tick, api.invoke_native, api.is_menu_open)
    else {
        return UNAVAILABLE;
    };
    if HOST.compare_exchange(ptr::null_mut(), host.cast_mut(), Ordering::AcqRel, Ordering::Acquire).is_err() {
        return UNAVAILABLE;
    }
    let mut tick = Handle::default();
    // SAFETY: the pointer passed for the handle is valid for this registration call.
    let status = unsafe { register(api.ctx, script_tick, ptr::null_mut(), &mut tick) };
    if status != OK || !vodka::start_vise() {
        HOST.store(ptr::null_mut(), Ordering::Release);
        if status == OK {
            // SAFETY: this is the handle returned by the host above.
            unsafe { unregister(api.ctx, tick) };
        }
        return UNAVAILABLE;
    }
    // SAFETY: VISE supplied storage for this stable plugin info layout; all strings are static.
    unsafe {
        *info = Info {
            size: size_of::<Info>() as u32,
            major: 1,
            minor: 2,
            name: View::new("gVIro Aim"),
            version: View::new(env!("CARGO_PKG_VERSION")),
            author: View::new("SixEyedVixen"),
        };
        if let Some(log) = api.log {
            log(api.ctx, 2, View::new("gVIro Aim: registered analog steering on the VISE script tick"));
        }
    }
    OK
}

/// VISE removes its callbacks before this notification.
#[unsafe(no_mangle)]
pub extern "C" fn vise_plugin_shutdown(_host: *const Host) {
    HOST.store(ptr::null_mut(), Ordering::Release);
    pause::shutdown();
    DRIVING.store(0, Ordering::Release);
    steering::update_context(false, false, true, Instant::now());
}

extern "C" fn script_tick(_user: *mut c_void, _seconds: f64) {
    let _ = std::panic::catch_unwind(tick);
}

fn tick() {
    let host = HOST.load(Ordering::Acquire);
    if host.is_null() || game::title_base() == 0 {
        return;
    }
    // SAFETY: this callback runs on VISE's script thread under the registration owner.
    let host = unsafe { &*host };
    pause::register(host);
    if FIRST_TICK.swap(false, Ordering::AcqRel) {
        tracing::info!("GyroAim VISE steering tick active");
    }
    let enabled = config::current().steering;
    let now = Instant::now();
    if !enabled {
        DRIVING.store(0, Ordering::Release);
        steering::update_context(false, false, false, now);
        return;
    }
    let ctx = gyro::game_ctx();
    let mut menu_open = 0;
    // SAFETY: VISE writes one i32 while the callback owns the host table.
    let querying_menu = host.is_menu_open.is_some_and(|query| unsafe { query(host.ctx, &mut menu_open) == OK });
    if !game::camera_active() || ctx.radio || menu::is_open() || !querying_menu || menu_open != 0 {
        steering::update_context(enabled, driver_seat().unwrap_or(false), true, now);
        return;
    }

    let player = host.call(PLAYER_PED, [], 2).unwrap_or_default();
    let player = [player[0], player[1]];
    let car = driver_car(host, player);
    let driving = car.is_some();
    let previous = DRIVING.swap(1 + u8::from(driving), Ordering::AcqRel);
    if driving != (previous == 2) {
        tracing::info!(driving, "GyroAim VISE driver seat changed");
    }
    let phone_open = driving && host.call(PHONE_ACTIVE, player, 1).is_some_and(|ret| ret[0] & 0xFF != 0);
    steering::update_context(enabled, driving, phone_open, now);

    let Some(car) = car else { return };
    let steer = steering::current_value();
    if phone_open || !steer.is_finite() || steer == 0.0 {
        return;
    }
    // Override only this analog input for the current car, leaving the game's throttle and brake in charge.
    let sent = host.call(SET_VEHICLE_INPUT_FLOAT, [car[0], car[1], STEERING_INPUT, u64::from(steer.to_bits()), 0], 0).is_some();
    let outcome = if !sent { 4 } else if steer < 0.0 { 1 } else { 2 };
    if OUTPUTS.fetch_or(outcome, Ordering::Relaxed) & outcome == 0 {
        tracing::info!(steer, sent, "GyroAim VISE vehicle steering input submitted");
    }
}

fn driver_car(host: &Host, player: [u64; 2]) -> Option<[u64; 2]> {
    if player == [0; 2] {
        return None;
    }
    let car = host.call(VEHICLE_IN_USE, [player[0], player[1], 0], 2)?;
    let car = [car[0], car[1]];
    if car == [0; 2] {
        return None;
    }
    let driver = host.call(PED_IN_SEAT, [car[0], car[1], u64::from(u32::MAX)], 2)?;
    if [driver[0], driver[1]] != player {
        return None;
    }
    let model = host.call(ENTITY_MODEL, car, 1)?[0];
    let is_car = host.call(IS_CAR, [model], 1)?[0] & 0xFF != 0;
    is_car.then_some(car)
}

impl Host {
    fn call<const N: usize>(&self, hash: u64, args: [u64; N], returns: u32) -> Option<[u64; 4]> {
        let invoke = self.invoke_native?;
        let mut call = NativeCall {
            size: size_of::<NativeCall>() as u32,
            arg_count: N as u32,
            return_count: returns,
            flags: 0,
            args: [0; 32],
            returns: [0; 4],
        };
        call.args[..N].copy_from_slice(&args);
        // SAFETY: the call uses the SDK's argument and return cells on this VISE script tick.
        (unsafe { invoke(self.ctx, hash, &mut call) } == OK).then_some(call.returns)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vise_driving_requires_the_local_ped_in_the_driver_seat_of_a_car() {
        #[derive(Default)]
        struct State {
            driver: [u64; 2],
            has_car: bool,
            is_car: bool,
        }

        unsafe extern "C" fn invoke(ctx: *mut c_void, hash: u64, call: *mut NativeCall) -> i32 {
            let (state, call) = unsafe { (&*ctx.cast::<State>(), &mut *call) };
            let prefix = |args: &[u64]| call.arg_count as usize == args.len() && call.args[..args.len()] == *args;
            match hash {
                VEHICLE_IN_USE if prefix(&[11, 12, 0]) => {
                    if state.has_car { call.returns[..2].copy_from_slice(&[21, 22]); }
                }
                PED_IN_SEAT if prefix(&[21, 22, u64::from(u32::MAX)]) => call.returns[..2].copy_from_slice(&state.driver),
                ENTITY_MODEL if prefix(&[21, 22]) => call.returns[0] = 31,
                IS_CAR if prefix(&[31]) => call.returns[0] = u64::from(state.is_car),
                _ => return UNAVAILABLE,
            }
            OK
        }

        let mut state = State { driver: [11, 12], has_car: true, is_car: true };
        let mut host = Host {
            size: size_of::<Host>() as u32, major: 1, minor: 2, ctx: ptr::null_mut(),
            log: None, register_tick: None, unregister_tick: None, query_capability: 0,
            register_ui: 0, unregister_ui: 0, invoke_native: Some(invoke), invoke_interface: 0,
            resolve_native_name: 0, is_menu_open: None,
        };
        let run = |host: &mut Host, state: &mut State| {
            host.ctx = ptr::from_mut(state).cast();
            driver_car(host, [11, 12])
        };
        assert_eq!(run(&mut host, &mut state), Some([21, 22]));
        state.driver = [11, 13];
        assert_eq!(run(&mut host, &mut state), None);
        state.driver = [11, 12];
        state.is_car = false;
        assert_eq!(run(&mut host, &mut state), None);
        state.has_car = false;
        assert_eq!(run(&mut host, &mut state), None);
    }
}
