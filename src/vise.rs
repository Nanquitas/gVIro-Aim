// SPDX-License-Identifier: GPL-3.0-or-later
//! Camera and vehicle context through VISE's script tick, independent of XInput.

use std::ffi::c_void;
use std::mem::size_of;
use std::ptr;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU8, Ordering};
use std::time::Instant;

use crate::{config, game, gyro, menu, menu_guard, steering, vodka};
use crate::hook::vehicle as steering_input;
use crate::steering_capture::{self, Event, TelemetryIssue, VehicleFrame};
use crate::steering::VehicleMode;
use crate::vehicle_response::{Adaptation, Family, ResponseSource, Vehicle};

#[path = "vise_menu.rs"]
pub(super) mod pause;
#[path = "steering_guide.rs"]
mod steering_guide;

const OK: i32 = 0;
const ABI_MISMATCH: i32 = 2;
const UNAVAILABLE: i32 = 7;
const IS_AIM_CAM_ACTIVE: u64 = 0x46F6_1F88_9670_BA90;
const GET_FINAL_RENDERED_CAM_FOV: u64 = 0xE1AF_7095_FB50_8868;
const IS_FIRST_PERSON_AIM_CAM_ACTIVE: u64 = 0xB491_3DED_09CE_CB3A;
const GET_FINAL_RENDERED_CAM_COORD: u64 = 0x13D4_BE90_ACAD_1FDA;
const GET_ENTITY_COORDS: u64 = 0x6C66_0BB2_5792_A0F9;
const SELECTED_WEAPON: u64 = 0xA8FE_D254_7BDA_3A0F;
const WEAPON_ENTITY: u64 = 0x650F_4A03_C4C6_F56C;
const HAS_WEAPON_MOD: u64 = 0x0BBE_7D0D_8098_1DB3;
const PLAYER_PED: u64 = 0x6471_F11F_F69D_8A77;
const VEHICLE_IN_USE: u64 = 0xE5D1_5782_9F6B_52FE;
const PED_IN_SEAT: u64 = 0x8F49_AC99_44BF_22DD;
const ENTITY_MODEL: u64 = 0x6DEF_2C9A_2589_560C;
const ENTITY_SPEED: u64 = 0x5ACC_207E_0494_5AEF;
const ENTITY_SPEED_VECTOR: u64 = 0x95BE_623A_0D24_F67E;
const ENTITY_MASS: u64 = 0xA558_E927_B96D_D88C;
const ENTITY_HEADING: u64 = 0x91D0_AAF8_3DCF_226A;
const ENTITY_ROTATION: u64 = 0x3CD3_4B70_1F63_5079;
const ENTITY_COLLIDED: u64 = 0x38B0_6F00_20E7_8AE1;
const ENTITY_IN_AIR: u64 = 0xB68D_FF49_7791_C813;
const ENTITY_IN_WATER: u64 = 0x53BB_98DC_221A_3EDA;
const BONE_INDEX: u64 = 0x3893_EDB1_4535_7016;
const BONE_POSITION: u64 = 0xCB97_E35A_7D30_5AF1;
const GAME_TIMER: u64 = 0x582C_0998_B098_1713;
const VEHICLE_STEERING_ANGLE: u64 = 0x44C7_D18B_3358_FD04;
const IS_CAR: u64 = 0x5385_2E42_645E_00E9;
const IS_PLANE: u64 = 0x5350_7852_9427_C5E3;
const IS_MOTORCYCLE: u64 = 0xDEDA_3388_8CCE_42E0;
const IS_BICYCLE: u64 = 0xD7CA_5AE9_D45F_5198;
const IS_QUAD: u64 = 0xEAFC_EB0E_8164_EABF;
const IS_WATERCRAFT: u64 = 0xB987_4E62_FB53_9C94;
const IS_BOAT: u64 = 0xA48B_C4EA_8663_0383;
const IS_HELICOPTER: u64 = 0x6241_EB3F_464A_92E9;
const PHONE_ACTIVE: u64 = 0x7030_AF24_5D52_AA90;

static HOST: AtomicPtr<Host> = AtomicPtr::new(ptr::null_mut());
static DRIVING: AtomicU8 = AtomicU8::new(0);
static FIRST_TICK: AtomicBool = AtomicBool::new(true);
static SHOULDER: LazyLock<Mutex<crate::scope::Shoulder>> = LazyLock::new(Mutex::default);
static ADAPTATION: LazyLock<Mutex<Adaptation>> = LazyLock::new(Mutex::default);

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

/// A selected gyro vehicle confirms the driver seat. Otherwise, use the
/// title's own detector for camera aiming and contextual remaps.
pub(super) fn driver_seat() -> Option<bool> {
    driver_mode().map(|_| true)
}

fn driver_mode() -> Option<VehicleMode> {
    VehicleMode::from_raw(DRIVING.load(Ordering::Acquire))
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
            if let Some(log) = api.log {
                // SAFETY: the host table outlives this call, and VISE copies the text.
                unsafe {
                    log(api.ctx, 3, View::new("gVIro Aim: not started, another copy is already running. Remove mods\\GyroAim.dll to use the VISE version"));
                }
            }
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
    clear_aim();
    DRIVING.store(0, Ordering::Release);
    let now = Instant::now();
    steering::update_context(false, false, true, now);
    steering_capture::set_active_mode(None, now);
    reset_response(true);
}

extern "C" fn script_tick(_user: *mut c_void, _seconds: f64) {
    let _ = std::panic::catch_unwind(tick);
}

fn clear_aim() {
    gyro::set_scope_view(false);
    crate::scope::clear();
    SHOULDER.lock().unwrap_or_else(PoisonError::into_inner).reset();
}

// Component IDs vary between weapon models. These are identification only,
// with one shared response curve per zoom range. No per-weapon tuning.
fn variable_parts(weapon: u32) -> Option<(u32, Option<u32>)> {
    Some(match weapon {
        0xF6F0_83A9 => (0x1129_278F, Some(0x5173_53FC)), // FF-50
        0x2F82_4957 => (0xDC1E_3E4B, Some(0xFA93_3EE2)), // FF-SR
        0x13A8_DC79 => (0xC9A2_2553, Some(0x77B7_FB86)), // Laird 350
        0x3DB0_3763 | 0xC4E9_D4ED => (0xDFB3_D1E8, Some(0x022E_369B)), // SM-69, SMS-01
        0xE685_E32F => (0x04FB_457E, None), // Mediator
        0xACBF_3E81 | 0xCF33_9C0D => (0xF37E_5781, None), // M306, M306 TMR
        0x7708_0F3E => (0x7AF8_1535, None), // W-14
        0x5694_B416 => (0x5334_5927, None), // W-22
        0x796A_1F2A => (0xF542_FFDD, None), // Morgan
        _ => return None,
    })
}

fn variable_gain(host: &Host, player: [u64; 2], gains: &config::AimMultipliers, fov: f32) -> Option<f32> {
    let weapon = host.call(SELECTED_WEAPON, player, 1)?[0] as u32;
    let (short, long) = variable_parts(weapon)?;
    let obj = host.call(WEAPON_ENTITY, [player[0], player[1], 0], 2)?;
    if obj[0] == 0 && obj[1] == 0 { return None; }
    let mounted = |id: u32| Some(host.call(HAS_WEAPON_MOD, [obj[0], obj[1], u64::from(id)], 1)?[0] & 0xFF != 0);
    // The 3x fixed and 3-9x variable have identical FOV at minimum zoom.
    if mounted(short)? {
        Some(crate::scope::aftermath_gain(gains, fov))
    } else if mounted(long?)? {
        Some(crate::scope::convert_gain(gains, fov))
    } else {
        None
    }
}

fn aim_gain(host: &Host, gains: &config::AimMultipliers, fov: f32, ms: u32, scoped: bool) -> Option<f32> {
    let player = host.call(PLAYER_PED, [], 2)?;
    let player = [player[0], player[1]];
    if player == [0, 0] { return None; }
    if scoped {
        let zoom = if gains.zoom_3_9.iter().chain(&gains.zoom_4_12).all(|&x| x == 1.0) {
            1.0
        } else {
            variable_gain(host, player, gains, fov).unwrap_or(1.0)
        };
        return Some(gains.scope * zoom);
    }
    // Red dots leave the first-person flag off. In Native the camera is
    // 6-9 cm from the player through a sight and over 1 m away at the shoulder.
    let [cx, cy, _] = vector(host.call(GET_FINAL_RENDERED_CAM_COORD, [], 2)?)?;
    let [px, py, _] = vector(host.call(GET_ENTITY_COORDS, [player[0], player[1], 1], 2)?)?;
    if (cx - px).hypot(cy - py) < 0.55 {
        return Some(gains.sight);
    }
    if gains.shoulder == gains.close_shoulder { return Some(gains.shoulder); }
    let weapon = host.call(SELECTED_WEAPON, player, 1)?[0] as u32;
    Some(SHOULDER.lock().unwrap_or_else(PoisonError::into_inner).gain(weapon, ms, fov, gains))
}

fn tick() {
    let host = HOST.load(Ordering::Acquire);
    if host.is_null() || game::title_base() == 0 {
        return;
    }
    // SAFETY: this callback runs on VISE's script thread under the registration owner.
    let host = unsafe { &*host };
    menu_guard::tick(|action| {
        host.call(menu_guard::DISABLE_CONTROL_ACTION, [0, u64::from(action), 0], 0);
    });
    pause::register(host);
    if FIRST_TICK.swap(false, Ordering::AcqRel) {
        tracing::info!("GyroAim VISE steering tick active");
    }
    let settings = config::current();
    let now = Instant::now();
    let manual = settings.aim_multipliers != config::AimMultipliers::default();
    let assist_by_view = settings.r2_assist() && settings.r2_freeze_mode == config::FreezeMode::ScopedWeapons;
    if settings.enabled && (settings.scope_matching > 0.0 || manual || assist_by_view) && gyro::weapon_drawn()
        && !gyro::world_paused() && !menu::is_open()
        && host.call(IS_AIM_CAM_ACTIVE, [], 1).is_some_and(|r| r[0] & 0xFF != 0)
    {
        // The camera flag works even with matching and all manual multipliers disabled.
        let scoped = if manual || assist_by_view {
            host.call(IS_FIRST_PERSON_AIM_CAM_ACTIVE, [], 1).map(|r| r[0] & 0xFF != 0)
        } else { None };
        gyro::set_scope_view(assist_by_view && scoped == Some(true));
        if settings.scope_matching > 0.0 || manual {
            let fov = host.call(GET_FINAL_RENDERED_CAM_FOV, [], 1).map(|r| f32::from_bits(r[0] as u32))
                .filter(|f| (0.5..180.0).contains(f));
            let ms = game::engine_time_ms();
            let gain = if manual {
                fov.zip(scoped).and_then(|(f, view)| aim_gain(host, &settings.aim_multipliers, f, ms, view)).unwrap_or(1.0)
            } else { 1.0 };
            crate::scope::publish(fov, settings.scope_matching, gain, ms);
        } else {
            crate::scope::clear();
        }
    } else {
        clear_aim();
    }
    if !vehicle_types(&settings).any(|(_, _, enabled)| enabled) {
        DRIVING.store(0, Ordering::Release);
        steering::update_context(false, false, false, now);
        steering_capture::set_active_mode(None, now);
        reset_response(true);
        return;
    }
    let ctx = gyro::game_ctx();
    let mut menu_open = 0;
    // SAFETY: VISE writes one i32 while the callback owns the host table.
    let querying_menu = host.is_menu_open.is_some_and(|query| unsafe { query(host.ctx, &mut menu_open) == OK });
    if !game::camera_active() || ctx.radio || menu::is_open() || !querying_menu || menu_open != 0 {
        steering::update_vehicle(driver_mode(), true, now);
        steering_capture::set_active_mode(None, now);
        reset_response(false);
        return;
    }

    let player = host.call(PLAYER_PED, [], 2).unwrap_or_default();
    let player = [player[0], player[1]];
    let vehicle = if steering_input::install_vehicle_stick() {
        driver_vehicle(host, player, &settings)
    } else {
        None
    };
    let mode = vehicle.map(|(_, mode, _)| mode);
    let driving = mode.is_some();
    let state = mode.map_or(0, |mode| mode as u8);
    let previous = DRIVING.swap(state, Ordering::AcqRel);
    if state != previous {
        tracing::info!(driving, ?mode, "GyroAim VISE driver seat changed");
    }
    let phone_open = driving && host.call(PHONE_ACTIVE, player, 1).is_some_and(|ret| ret[0] & 0xFF != 0);
    if driving && !phone_open && settings.response_toggle_pad == config::ResponseTogglePad::RightStickLeft
        && crate::input::response_left_reserved()
    {
        menu_guard::block_response_left(|action| {
            host.call(menu_guard::DISABLE_CONTROL_ACTION, [0, u64::from(action), 0], 0);
        });
    }
    let soften = mode.and_then(|mode| mode.lateral_settings(&settings))
        .map_or_else(|| settings.steering_tuning().speed_softening, |controls| controls.tuning().speed_softening);
    let capturing = mode.is_some_and(steering_capture::recording);
    let adapting = settings.adaptive_vehicle_response && settings.vehicle_response_strength > 0.0;
    let speed = vehicle.filter(|(_, mode, _)| !phone_open && (!mode.is_flight() || capturing || adapting))
        .and_then(|(vehicle, _, _)| host.call(ENTITY_SPEED, vehicle, 1))
        .map(|ret| f32::from_bits(ret[0] as u32))
        .filter(|value| value.is_finite() && *value >= 0.0);
    steering_input::update_steering_speed(speed.filter(|_| !mode.is_some_and(VehicleMode::is_flight)), soften);
    steering::update_vehicle(mode, phone_open, now);
    steering_capture::set_active_mode(mode.filter(|_| !phone_open), now);
    if !adapting || !driving || phone_open {
        reset_response(!adapting || !driving);
    }
    if let Some((entity, mode, model)) = vehicle.filter(|_| !phone_open && (capturing || adapting)) {
        let vehicle = Vehicle { entity, mode, model };
        let mut frame = VehicleFrame {
            model, speed_mps: speed,
            adaptive_response: settings.adaptive_vehicle_response,
            response_strength: settings.vehicle_response_strength,
            response_speed_kmh: response_speed_kmh(host, vehicle, speed),
            ..VehicleFrame::default()
        };
        if adapting {
            update_response(host, vehicle, now, &mut frame, capturing);
        }
        if capturing {
            read_vehicle_telemetry(host, vehicle, &mut frame);
            frame.steering_deg = (!mode.is_flight()).then(|| read_float(host, VEHICLE_STEERING_ANGLE, entity)).flatten();
            let sample = if mode.is_flight() {
                steering::current_flight_sample(mode)
            } else {
                steering::current_lateral_sample(mode)
            };
            frame.gyro_active = sample.is_some_and(|sample| !sample.clutched);
            steering_capture::record(mode, now, Event::Vehicle(frame));
        }
    }
}

fn reset_response(leave: bool) {
    let mut adaptation = ADAPTATION.lock().unwrap_or_else(PoisonError::into_inner);
    if leave { adaptation.leave(); } else { adaptation.pause(); }
    steering_input::set_response(None, Default::default(), false);
}

fn update_response(host: &Host, vehicle: Vehicle, now: Instant, frame: &mut VehicleFrame, capturing: bool) {
    let mut adaptation = ADAPTATION.lock().unwrap_or_else(PoisonError::into_inner);
    let changed = adaptation.select(vehicle);
    if changed {
        let family = Family::for_mode(vehicle.mode);
        let (geometry, mass) = if vehicle.mode == VehicleMode::Car {
            let mass = host.call(ENTITY_MASS, vehicle.entity, 1).map(|raw| f32::from_bits(raw[0] as u32));
            (wheelbase(host, vehicle.entity), mass)
        } else {
            (None, None)
        };
        adaptation.set_road_geometry(geometry, mass);
        tracing::info!(mode=?vehicle.mode, ?family, model=vehicle.model, wheelbase_m=?geometry,
            mass_kg=?mass, "GyroAim automatic vehicle response active");
    }
    if capturing && !changed {
        frame.command = steering_input::vehicle_command(vehicle.mode, now);
    }
    frame.control_speed_kmh = adaptation.control_speed(now, frame.response_speed_kmh);
    if let Some(speed) = frame.control_speed_kmh {
        (frame.tuning, frame.source) = adaptation.response(speed, frame.response_strength);
    } else {
        frame.source = [ResponseSource::MissingSpeed; 2];
    }
    steering_input::set_response(Some(vehicle.mode), frame.tuning, changed);
}

fn response_speed_kmh(host: &Host, vehicle: Vehicle, speed: Option<f32>) -> Option<f32> {
    let response_speed = if vehicle.mode == VehicleMode::Helicopter {
        // A climb in place still calls for the hover response. Fixed-wing
        // flight keeps the full velocity magnitude, including climbs/dives.
        host.call(ENTITY_SPEED_VECTOR, [vehicle.entity[0], vehicle.entity[1], 0], 2)
            .and_then(vector)
            .map(|[x, y, _]| x.hypot(y))
            .filter(|value| value.is_finite())
            .or(speed)
    } else {
        speed
    };
    response_speed.map(|value| value * 3.6).filter(|speed| speed.is_finite())
}

fn read_vehicle_telemetry(host: &Host, vehicle: Vehicle, frame: &mut VehicleFrame) {
    use TelemetryIssue::*;
    let entity = vehicle.entity;
    let support = match vehicle.mode {
        VehicleMode::Plane | VehicleMode::Helicopter => native_flag(host, ENTITY_IN_AIR, entity),
        VehicleMode::Boat | VehicleMode::Watercraft => native_flag(host, ENTITY_IN_WATER, entity),
        _ => native_flag(host, ENTITY_IN_AIR, entity).map(|in_air| !in_air),
    };
    frame.telemetry_rejection = match (native_flag(host, ENTITY_COLLIDED, entity), support) {
        (Some(true), _) => Some(Collision),
        (Some(false), Some(false)) => Some(UnsupportedMotion),
        (Some(false), Some(true)) => None,
        _ => Some(MissingTelemetry),
    };

    frame.game_ms = host.call(GAME_TIMER, [], 1).map(|raw| raw[0] as u32);
    let (angles, rejected) = if vehicle.mode.is_flight() {
        let attitude = host.call(ENTITY_ROTATION, [entity[0], entity[1], 2], 2).and_then(vector);
        let extreme = attitude.is_some_and(|[pitch, roll, _]| pitch.abs() > 0.78 || roll.abs() > 0.85);
        (attitude.map(|[pitch, roll, _]| [roll, pitch]), extreme.then_some(ExtremeAttitude))
    } else {
        // The benchmark measures forward motion. A reverse or a
        // sideways slide changes the relation between steering and heading.
        let rejected = frame.response_speed_kmh.and_then(|speed| {
            match host.call(ENTITY_SPEED_VECTOR, [entity[0], entity[1], 1], 2).and_then(vector) {
                Some([_, forward, _]) if forward < 0.65 * (speed / 3.6) => Some(ReverseOrSlide),
                Some(_) => None,
                None => Some(MissingTelemetry),
            }
        });
        (read_float(host, ENTITY_HEADING, entity).map(|heading| [heading, 0.0]), rejected)
    };
    frame.angles_rad = angles;
    frame.telemetry_rejection = frame.telemetry_rejection.or(rejected)
        .or_else(|| (angles.is_none() || frame.game_ms.is_none()).then_some(MissingTelemetry));
}

fn read_float<const N: usize>(host: &Host, hash: u64, args: [u64; N]) -> Option<f32> {
    host.call(hash, args, 1).map(|ret| f32::from_bits(ret[0] as u32)).filter(|value| value.is_finite())
}

fn native_flag(host: &Host, hash: u64, entity: [u64; 2]) -> Option<bool> {
    Some(host.call(hash, entity, 1)?[0] & 0xFF != 0)
}

fn vector(raw: [u64; 4]) -> Option<[f32; 3]> {
    let components = [raw[0] as u32, (raw[0] >> 32) as u32, raw[1] as u32].map(f32::from_bits);
    components.into_iter().all(f32::is_finite).then_some(components)
}

fn wheelbase(host: &Host, entity: [u64; 2]) -> Option<f32> {
    let bone = |name| {
        let index = host.call(BONE_INDEX, [entity[0], entity[1], u64::from(joaat(name))], 1)?[0] as i32;
        if index < 0 { return None; }
        vector(host.call(BONE_POSITION, [entity[0], entity[1], index as u64], 2)?)
    };
    let (lf, rf, lr, rr) = (bone(b"wheel_lf")?, bone(b"wheel_rf")?, bone(b"wheel_lr")?, bone(b"wheel_rr")?);
    let distance = |a: [f32; 3], b: [f32; 3]| a.into_iter().zip(b).map(|(x, y)| (x - y).powi(2)).sum::<f32>().sqrt();
    if distance(lf, rf) < 0.3 || distance(lr, rr) < 0.3 { return None; }
    let midpoint = |a: [f32; 3], b: [f32; 3]| std::array::from_fn(|i| (a[i] + b[i]) * 0.5);
    let length = distance(midpoint(lf, rf), midpoint(lr, rr));
    (1.4..=6.8).contains(&length).then_some(length)
}

fn joaat(name: &[u8]) -> u32 {
    let mut hash = 0u32;
    for &byte in name {
        hash = hash.wrapping_add(u32::from(byte));
        hash = hash.wrapping_add(hash << 10);
        hash ^= hash >> 6;
    }
    hash = hash.wrapping_add(hash << 3);
    hash ^= hash >> 11;
    hash.wrapping_add(hash << 15)
}

fn vehicle_types(settings: &config::Settings) -> impl Iterator<Item = (VehicleMode, u64, bool)> {
    [
        (VehicleMode::Car, IS_CAR, settings.steering),
        // Specific classes must win even when their gyro is disabled.
        (VehicleMode::Quad, IS_QUAD, settings.quad().enabled),
        (VehicleMode::Bicycle, IS_BICYCLE, settings.bicycle().enabled),
        (VehicleMode::Motorcycle, IS_MOTORCYCLE, settings.motorcycle.enabled),
        (VehicleMode::Plane, IS_PLANE, settings.plane.enabled),
        (VehicleMode::Helicopter, IS_HELICOPTER, settings.helicopter.enabled),
        (VehicleMode::Watercraft, IS_WATERCRAFT, settings.watercraft().enabled),
        (VehicleMode::Boat, IS_BOAT, settings.boat.enabled),
    ].into_iter()
}

fn driver_vehicle(host: &Host, player: [u64; 2], settings: &config::Settings) -> Option<([u64; 2], VehicleMode, u64)> {
    if player == [0; 2] {
        return None;
    }
    let vehicle = host.call(VEHICLE_IN_USE, [player[0], player[1], 0], 2)?;
    let vehicle = [vehicle[0], vehicle[1]];
    if vehicle == [0; 2] {
        return None;
    }
    let driver = host.call(PED_IN_SEAT, [vehicle[0], vehicle[1], u64::from(u32::MAX)], 2)?;
    if [driver[0], driver[1]] != player {
        return None;
    }
    let model = host.call(ENTITY_MODEL, vehicle, 1)?[0];
    let (mode, _, enabled) = vehicle_types(settings).find(|&(_, hash, _)| {
        host.call(hash, [model], 1).is_some_and(|ret| ret[0] & 0xFF != 0)
    })?;
    enabled.then_some((vehicle, mode, model))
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
    fn scope_gain_uses_the_mounted_component_and_rendered_fov() {
        struct Optic {
            component: u32,
        }
        unsafe extern "C" fn invoke(ctx: *mut c_void, hash: u64, call: *mut NativeCall) -> i32 {
            // SAFETY: this test owns both the simulated optic and the native call.
            let (optic, call) = unsafe { (&*ctx.cast::<Optic>(), &mut *call) };
            call.returns[0] = match hash {
                PLAYER_PED | WEAPON_ENTITY => 1,
                SELECTED_WEAPON => 0xF6F0_83A9,
                HAS_WEAPON_MOD => u64::from(call.args[2] == u64::from(optic.component)),
                _ => return UNAVAILABLE,
            };
            OK
        }
        let mut gains = config::AimMultipliers { scope: 0.75, ..Default::default() };
        gains.zoom_3_9[0] = 0.5;
        gains.zoom_4_12[8] = 1.5;
        let sample = |component, fov| {
            let mut optic = Optic { component };
            let host = Host {
                size: size_of::<Host>() as u32, major: 1, minor: 2, ctx: ptr::from_mut(&mut optic).cast(),
                log: None, register_tick: None, unregister_tick: None, query_capability: 0,
                register_ui: 0, unregister_ui: 0, invoke_native: Some(invoke), invoke_interface: 0,
                resolve_native_name: 0, is_menu_open: None,
            };
            aim_gain(&host, &gains, fov, 0, true)
        };
        assert_eq!(sample(0x1129_278F, 18.18055), Some(0.75 * 0.5));
        assert_eq!(sample(0x5173_53FC, 5.0), Some(0.75 * 1.5));
        assert_eq!(sample(0x5173_53FC, f32::NAN), Some(0.75));
        assert_eq!(sample(0, 18.18055), Some(0.75));
    }

    #[test]
    fn helicopter_telemetry_uses_horizontal_speed_and_retains_rejected_attitude() {
        struct Telemetry {
            airborne: bool,
            pitch: f32,
            velocity_available: bool,
        }

        unsafe extern "C" fn invoke(ctx: *mut c_void, hash: u64, call: *mut NativeCall) -> i32 {
            // SAFETY: the test supplies a live context and the call owns the writable buffer.
            let (state, call) = unsafe { (&*ctx.cast::<Telemetry>(), &mut *call) };
            let pack = |x: f32, y: f32| u64::from(x.to_bits()) | (u64::from(y.to_bits()) << 32);
            match hash {
                ENTITY_SPEED_VECTOR if state.velocity_available => {
                    assert_eq!(&call.args[..3], &[1, 2, 0]);
                    call.returns[..2].copy_from_slice(&[pack(3.0, 4.0), pack(12.0, 0.0)]);
                }
                ENTITY_ROTATION => {
                    assert_eq!(&call.args[..3], &[1, 2, 2]);
                    call.returns[..2].copy_from_slice(&[pack(state.pitch, 0.2), 0]);
                }
                ENTITY_COLLIDED => call.returns[0] = 0,
                ENTITY_IN_AIR => call.returns[0] = u64::from(state.airborne),
                GAME_TIMER => call.returns[0] = 1900,
                _ => return UNAVAILABLE,
            }
            OK
        }

        let mut state = Telemetry { airborne: false, pitch: 0.4, velocity_available: true };
        let mut host = Host {
            size: size_of::<Host>() as u32, major: 1, minor: 2, ctx: ptr::from_mut(&mut state).cast(),
            log: None, register_tick: None, unregister_tick: None, query_capability: 0,
            register_ui: 0, unregister_ui: 0, invoke_native: Some(invoke), invoke_interface: 0,
            resolve_native_name: 0, is_menu_open: None,
        };
        let vehicle = Vehicle { entity: [1, 2], mode: VehicleMode::Helicopter, model: 4 };
        assert_eq!(response_speed_kmh(&host, vehicle, Some(13.0)), Some(18.0));
        let mut frame = VehicleFrame { response_speed_kmh: Some(18.0), ..VehicleFrame::default() };
        read_vehicle_telemetry(&host, vehicle, &mut frame);
        assert_eq!(frame.telemetry_rejection, Some(TelemetryIssue::UnsupportedMotion));
        assert_eq!(frame.angles_rad, Some([0.2, 0.4]));
        assert_eq!(frame.game_ms, Some(1900));

        state = Telemetry { airborne: true, pitch: 1.0, velocity_available: false };
        host.ctx = ptr::from_mut(&mut state).cast();
        assert_eq!(response_speed_kmh(&host, vehicle, Some(13.0)), Some(13.0 * 3.6));
        read_vehicle_telemetry(&host, vehicle, &mut frame);
        assert_eq!(frame.telemetry_rejection, Some(TelemetryIssue::ExtremeAttitude));
        assert_eq!(frame.angles_rad, Some([0.2, 1.0]));
    }

    #[test]
    fn vise_selects_only_enabled_vehicle_types_when_the_local_ped_is_the_driver() {
        #[derive(Default)]
        struct State {
            driver: [u64; 2],
            has_car: bool,
            model_kind: u64,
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
                IS_CAR | IS_PLANE | IS_MOTORCYCLE | IS_QUAD | IS_BICYCLE | IS_BOAT | IS_WATERCRAFT | IS_HELICOPTER if prefix(&[31]) => {
                    call.returns[0] = u64::from(hash == state.model_kind
                        || (hash == IS_MOTORCYCLE && state.model_kind == IS_BICYCLE)
                        || (hash == IS_BOAT && state.model_kind == IS_WATERCRAFT));
                }
                _ => return UNAVAILABLE,
            }
            OK
        }

        let mut state = State { driver: [11, 12], has_car: true, model_kind: IS_CAR };
        let mut host = Host {
            size: size_of::<Host>() as u32, major: 1, minor: 2, ctx: ptr::null_mut(),
            log: None, register_tick: None, unregister_tick: None, query_capability: 0,
            register_ui: 0, unregister_ui: 0, invoke_native: Some(invoke), invoke_interface: 0,
            resolve_native_name: 0, is_menu_open: None,
        };
        let run = |host: &mut Host, state: &mut State, settings: &config::Settings| {
            host.ctx = ptr::from_mut(state).cast();
            driver_vehicle(host, [11, 12], settings)
        };
        let mut settings = config::Settings { steering: true, ..config::Settings::default() };
        assert_eq!(run(&mut host, &mut state, &settings), Some(([21, 22], VehicleMode::Car, 31)));
        state.driver = [11, 13];
        assert_eq!(run(&mut host, &mut state, &settings), None);
        state.driver = [11, 12];
        state.model_kind = IS_PLANE;
        assert_eq!(run(&mut host, &mut state, &settings), None);
        settings.plane.enabled = true;
        assert_eq!(run(&mut host, &mut state, &settings), Some(([21, 22], VehicleMode::Plane, 31)));
        state.model_kind = IS_MOTORCYCLE;
        assert_eq!(run(&mut host, &mut state, &settings), None);
        settings.steering = false;
        settings.plane.enabled = false;
        settings.motorcycle.enabled = true;
        assert_eq!(run(&mut host, &mut state, &settings), Some(([21, 22], VehicleMode::Motorcycle, 31)));
        state.model_kind = IS_QUAD;
        assert_eq!(run(&mut host, &mut state, &settings), None);
        let inherited = config::Settings { quad: None, ..settings };
        assert_eq!(run(&mut host, &mut state, &inherited), Some(([21, 22], VehicleMode::Quad, 31)));
        settings.quad_mut().enabled = true;
        assert_eq!(run(&mut host, &mut state, &settings), Some(([21, 22], VehicleMode::Quad, 31)));
        state.model_kind = IS_BICYCLE;
        assert_eq!(run(&mut host, &mut state, &settings), None);
        let inherited = config::Settings { bicycle: None, ..settings };
        assert_eq!(run(&mut host, &mut state, &inherited), Some(([21, 22], VehicleMode::Bicycle, 31)));
        settings.bicycle_mut().enabled = true;
        assert_eq!(run(&mut host, &mut state, &settings), Some(([21, 22], VehicleMode::Bicycle, 31)));
        settings.bicycle_mut().enabled = false;
        assert_eq!(run(&mut host, &mut state, &settings), None);
        state.model_kind = IS_BOAT;
        assert_eq!(run(&mut host, &mut state, &settings), None);
        settings.boat.enabled = true;
        assert_eq!(run(&mut host, &mut state, &settings), Some(([21, 22], VehicleMode::Boat, 31)));
        state.model_kind = IS_WATERCRAFT;
        assert_eq!(run(&mut host, &mut state, &settings), None);
        let inherited = config::Settings { watercraft: None, ..settings };
        assert_eq!(run(&mut host, &mut state, &inherited), Some(([21, 22], VehicleMode::Watercraft, 31)));
        settings.watercraft_mut().enabled = true;
        assert_eq!(run(&mut host, &mut state, &settings), Some(([21, 22], VehicleMode::Watercraft, 31)));
        settings.watercraft_mut().enabled = false;
        assert_eq!(run(&mut host, &mut state, &settings), None);
        state.model_kind = IS_HELICOPTER;
        assert_eq!(run(&mut host, &mut state, &settings), None);
        settings.helicopter.enabled = true;
        assert_eq!(run(&mut host, &mut state, &settings), Some(([21, 22], VehicleMode::Helicopter, 31)));
        state.has_car = false;
        assert_eq!(run(&mut host, &mut state, &settings), None);
    }

    #[test]
    fn vise_defers_to_the_game_when_no_gyro_vehicle_is_selected() {
        let previous = DRIVING.swap(0, Ordering::AcqRel);
        let fallback = driver_seat();
        DRIVING.store(VehicleMode::Car as u8, Ordering::Release);
        let selected = driver_seat();
        DRIVING.store(previous, Ordering::Release);

        assert_eq!(fallback, None);
        assert_eq!(selected, Some(true));
    }
}
