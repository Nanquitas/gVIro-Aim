// SPDX-License-Identifier: GPL-3.0-or-later
//! Locates GTA VI build 1.0.2.1's mapped image and installs an ABI-safe
//! return-address detour on `look_pull` (`0x00e4_e3d0`) via MinHook.

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use minhook::MinHook;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_IMAGE, MEMORY_BASIC_INFORMATION, PAGE_GUARD, PAGE_NOACCESS, VirtualQuery,
};
use windows_sys::w;

use crate::{game, hid, sdl, steering};
use crate::steering_capture::{self, Event};

const LOOK_PULL_RVA: usize = 0x00e4_e3d0;
const LOOK_PULL_PROLOGUE: [u8; 8] = [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53];
const STALE_US: u64 = 100_000;
const NORMALIZE_STICK_RVA: usize = 0x001f_ed50;
const NORMALIZE_STICK_PROLOGUE: [u8; 9] = [0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x28];
const LEFT_STICK_CALL_RVA: usize = 0x001f_ecff;
const LEFT_STICK_CALL: [u8; 5] = [0xe8, 0x4c, 0, 0, 0];
const LEFT_STICK_X_OFFSET: usize = 0x38;
const PAD_SLOT_OFFSET: usize = 0x2c;
const STICK_OVERRIDE_THRESHOLD: f32 = 0.18;
const CAR_STICK_TAKEOVER: f32 = 0.34;

static ORIG_LOOK_PULL: AtomicUsize = AtomicUsize::new(0);
static START_TIME: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
static HOOK_STATE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static FIRST_TICK_LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static ORIG_NORMALIZE_STICK: AtomicUsize = AtomicUsize::new(0);
static VEHICLE_STICK_HOOK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
static PLANE_STICK_SEEN: AtomicBool = AtomicBool::new(false);
static CAR_STICK_SEEN: AtomicBool = AtomicBool::new(false);
static CAR_MANUAL_SEEN: AtomicBool = AtomicBool::new(false);
static CAR_SPEED_TUNING: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static LOW_SPEED_GYRO: RefCell<LowSpeedGyro> = const { RefCell::new(LowSpeedGyro::new()) };
}

/// Native's input reader updates this stick after script PAD overrides.
pub(crate) fn install_vehicle_stick() -> bool {
    *VEHICLE_STICK_HOOK.get_or_init(|| {
        let base = game::title_base();
        let target = base + NORMALIZE_STICK_RVA;
        let matches = |address, expected: &[u8]| {
            readable(address, expected.len())
                // SAFETY: the bytes were checked against this process's mapped memory.
                && unsafe { std::slice::from_raw_parts(address as *const u8, expected.len()) } == expected
        };
        if !matches(target, &NORMALIZE_STICK_PROLOGUE) || !matches(base + LEFT_STICK_CALL_RVA, &LEFT_STICK_CALL) {
            tracing::warn!("GyroAim could not verify the Native left-stick handler for vehicle control");
            return false;
        }
        // SAFETY: the title build and the exact function entry were verified.
        let result = unsafe {
            MinHook::create_hook(target as *mut c_void, normalize_stick_entry as *const () as *mut c_void)
                .and_then(|original| {
                    ORIG_NORMALIZE_STICK.store(original as usize, Ordering::Release);
                    MinHook::enable_hook(target as *mut c_void)
                })
        };
        match &result {
            Ok(()) => tracing::info!("GyroAim hooked the Native left-stick input for vehicles"),
            Err(error) => tracing::warn!(?error, "GyroAim could not hook Native vehicle input"),
        }
        result.is_ok()
    })
}

pub(crate) fn update_steering_speed(speed_mps: Option<f32>, amount: f32) {
    let (low, high) = speed_mps.map_or((0.0, 0.0), |speed| {
        (low_speed_weight(speed * 3.6), speed_softening(speed, amount))
    });
    CAR_SPEED_TUNING.store(u64::from(low.to_bits()) << 32 | u64::from(high.to_bits()), Ordering::Relaxed);
}

fn speed_softening(speed_mps: f32, amount: f32) -> f32 {
    amount * smoothstep((speed_mps * 3.6 - 25.0) / 75.0)
}

pub(crate) fn low_speed_weight(speed_kmh: f32) -> f32 {
    1.0 - smoothstep((speed_kmh - 8.0) / 26.0)
}

fn smoothstep(value: f32) -> f32 {
    let value = value.clamp(0.0, 1.0);
    value * value * (3.0 - 2.0 * value)
}

pub(crate) struct LowSpeedGyro {
    previous: Option<(Instant, f32)>,
    grip: Option<(u64, u32)>,
}

impl LowSpeedGyro {
    pub(crate) const fn new() -> Self {
        Self { previous: None, grip: None }
    }

    pub(crate) fn update(&mut self, now: Instant, grip: Option<(u64, u32)>, gyro: f32, weight: f32) -> f32 {
        // Keep small corrections gentle, but need less controller rotation
        // for full lock in a parking manoeuvre or a tight city turn.
        let push = smoothstep((gyro.abs() - 0.23) / 0.41);
        let target = (gyro * (1.0 + weight * 0.56 * push)).clamp(-1.0, 1.0);
        let output = if target != 0.0 && weight > 0.0 && grip == self.grip
            && let Some((at, previous)) = self.previous
            && now.saturating_duration_since(at) < Duration::from_millis(125)
        {
            let dt = now.saturating_duration_since(at).as_secs_f32();
            let delta = (target - previous) * (1.0 - (-dt / 0.032).exp());
            let building_lock = if target.abs() > previous.abs() && target * previous >= 0.0 {
                smoothstep((target.abs() - 0.54) / 0.42)
            } else {
                0.0
            };
            let near_center = 1.0 - smoothstep(target.abs() / 0.15);
            let returning = smoothstep((previous.abs() - target.abs() - 0.18) / 0.42);
            let limit = dt * (1.85 + 3.65 * building_lock + 2.85 * near_center.max(returning));
            let eased = previous + delta.clamp(-limit, limit);
            target + weight.sqrt() * (eased - target)
        } else {
            target
        };
        // A touchpad pause outputs zero immediately. Restart from zero after
        // that pause, and use the fresh gyro value on a new grip or vehicle.
        self.previous = Some((now, output));
        self.grip = grip;
        output
    }
}

pub(crate) fn car_softening(low: f32, high: f32) -> f32 {
    high.max(low * 0.16)
}

pub(crate) fn car_axis(manual: f32, gyro: f32, softening: f32) -> f32 {
    let gyro = gyro * (1.0 - softening * (1.0 - gyro * gyro));
    // Let a small correction increase steering in the same direction. If
    // the player countersteers, fade out gyro continuously. Strong stick
    // input still takes over immediately and bypasses the gyro filter.
    let remaining_gyro = if manual * gyro < 0.0 {
        1.0 - smoothstep((manual.abs() - 0.045) / (CAR_STICK_TAKEOVER - 0.045))
    } else {
        1.0 - manual.abs()
    };
    (manual + remaining_gyro * gyro).clamp(-1.0, 1.0)
}

fn flight_axis(manual: f32, gyro: f32) -> f32 {
    if gyro == 0.0 || !gyro.is_finite() || manual.abs() >= STICK_OVERRIDE_THRESHOLD { manual } else { gyro }
}

#[test]
fn flight_input_leaves_neutral_or_manually_moved_axes_to_the_stick() {
    assert_eq!(flight_axis(0.04, 0.0), 0.04);
    assert_eq!(flight_axis(-0.02, 0.65), 0.65);
    assert_eq!(flight_axis(0.02, -0.65), -0.65);
    assert_eq!(flight_axis(0.5, -0.65), 0.5);
    assert_eq!(flight_axis(-0.5, 0.65), -0.5);
}

#[test]
fn car_input_allows_small_countersteer_and_gives_the_stick_full_authority() {
    assert_eq!(car_axis(0.0, 0.6, 0.0), 0.6);
    assert!((0.55..0.60).contains(&car_axis(-0.02, 0.6, 0.0)));
    assert!(car_axis(0.02, 0.6, 0.0) > 0.6);
    assert_eq!(car_axis(0.34, -1.0, 0.5), 0.34);
    assert_eq!(car_axis(-0.8, 1.0, 0.5), -0.8);
    assert_eq!(car_axis(0.04, 0.0, 0.5), 0.04);
    assert!(car_axis(0.0, 0.2, 0.5) < 0.12);
    assert_eq!(car_axis(0.0, 1.0, 0.5), 1.0);
}

#[test]
fn speed_softening_reaches_a_plateau_and_keeps_full_steering() {
    let amount = 0.25;
    assert_eq!(speed_softening(25.0 / 3.6, amount), 0.0);
    assert!((speed_softening(62.5 / 3.6, amount) - 0.125).abs() < 0.001);
    for speed_kmh in [100.0, 200.0, 250.0] {
        let softening = speed_softening(speed_kmh / 3.6, amount);
        assert!((softening - amount).abs() < 0.001);
        assert_eq!(car_axis(0.0, 1.0, softening), 1.0);
    }
}

#[test]
fn city_filter_eases_gyro_only_and_releases_immediately() {
    let now = Instant::now();
    let grip = Some((0, 1));
    let mut filter = LowSpeedGyro::new();
    let low = low_speed_weight(12.0);
    assert_eq!(filter.update(now, grip, 0.2, low), 0.2);
    let next = now + Duration::from_millis(32);
    let gyro = filter.update(next, grip, 0.5, low);
    assert!((0.2..0.45).contains(&gyro));
    assert_eq!(car_axis(-0.7, gyro, car_softening(low, 0.0)), -0.7);
    assert_eq!(filter.update(next + Duration::from_millis(32), grip, 0.0, low), 0.0);
    assert_eq!(filter.update(next + Duration::from_millis(40), Some((0, 2)), 0.05, low), 0.05);
    assert_eq!(filter.update(next + Duration::from_millis(72), Some((0, 2)), 0.5, low_speed_weight(40.0)), 0.5);
}

#[test]
fn low_frame_rates_do_not_hold_previous_steering_when_fresh_input_centers() {
    let low = low_speed_weight(12.0);
    let grip = Some((0, 1));
    for frame_ms in [16, 71, 110, 150, 500] {
        let now = Instant::now();
        let mut filter = LowSpeedGyro::new();
        assert!(filter.update(now, grip, 0.82, low) > 0.80);
        let next = now + Duration::from_millis(frame_ms);
        assert_eq!(filter.update(next, grip, 0.0, low), 0.0);
        let reversed = filter.update(next + Duration::from_millis(frame_ms), grip, -0.5, low);
        assert!(reversed < 0.0);
    }
}

#[test]
fn city_lock_needs_less_controller_rotation_without_amplifying_small_inputs() {
    let now = Instant::now();
    let grip = Some((0, 1));
    let low = low_speed_weight(10.0);
    let mut city = LowSpeedGyro::new();
    let mut road = LowSpeedGyro::new();
    let fine = city.update(now, grip, 0.10, low);
    assert!(car_axis(0.0, fine, car_softening(low, 0.0)) < 0.10);
    let mut output = 0.0;
    for tick in 1..=8 {
        output = city.update(now + Duration::from_millis(tick * 30), grip, 0.67, low);
    }
    assert!(output > 0.98, "city lock {output}");
    assert_eq!(road.update(now, grip, 0.67, low_speed_weight(50.0)), 0.67);
}

unsafe extern "system" fn normalize_stick_detour(
    output_x: *mut f32,
    output_y: *mut f32,
    mut x: f32,
    mut y: f32,
    deadzone_x: f32,
    deadzone_y: f32,
    caller: usize,
) {
    // SAFETY: the trampoline has the verified handler's calling convention.
    let original: unsafe extern "system" fn(*mut f32, *mut f32, f32, f32, f32, f32) =
        unsafe { std::mem::transmute(ORIG_NORMALIZE_STICK.load(Ordering::Acquire)) };
    let vehicle_stick = steering::is_live()
        // The helper is shared by both sticks. Only the verified left-stick caller
        // passes the address of the pad player's X field at this offset.
        && caller == game::title_base() + LEFT_STICK_CALL_RVA + LEFT_STICK_CALL.len()
        && !output_x.is_null()
        // SAFETY: the left-stick caller's output is a field in a live engine pad.
        && unsafe { output_x.cast::<u8>().sub(LEFT_STICK_X_OFFSET - PAD_SLOT_OFFSET).cast::<u32>().read_unaligned() } == 0
        && game::camera_active();
    if vehicle_stick && steering::is_active(steering::VehicleMode::Plane) {
        let [roll, pitch] = steering::current_plane();
        if !PLANE_STICK_SEEN.swap(true, Ordering::Relaxed) {
            tracing::info!("GyroAim Native flight stick active in the pilot seat");
        }
        // Stick X is positive to the right, and Y is positive toward the player.
        x = flight_axis(x, roll);
        y = flight_axis(y, pitch);
    }
    // SAFETY: forward the same output fields and calibration to the engine.
    unsafe { original(output_x, output_y, x, y, deadzone_x, deadzone_y) };
    if vehicle_stick && steering::is_active(steering::VehicleMode::Car) {
        if !CAR_STICK_SEEN.swap(true, Ordering::Relaxed) {
            tracing::info!("GyroAim Native driving stick active in the driver seat");
        }
        // SAFETY: the verified left-stick caller passed this initialized X-channel
        // output to the original normalizer. Preserve its deadzone and Y axis.
        let manual = unsafe { output_x.read_unaligned() };
        let sample = steering::current_car_sample();
        let gyro = sample.map_or(0.0, |sample| sample.car);
        let speed_tuning = CAR_SPEED_TUNING.load(Ordering::Relaxed);
        let low = f32::from_bits((speed_tuning >> 32) as u32);
        let high = f32::from_bits(speed_tuning as u32);
        let softening = car_softening(low, high);
        let now = Instant::now();
        let grip = sample.map(|sample| (sample.id, sample.recenter_count));
        let filtered = LOW_SPEED_GYRO.with_borrow_mut(|steering| steering.update(now, grip, gyro, low));
        if manual.abs() >= CAR_STICK_TAKEOVER && manual * gyro <= 0.0
            && !CAR_MANUAL_SEEN.swap(true, Ordering::Relaxed)
        {
            tracing::info!(manual, "GyroAim Native car stick has manual priority");
        }
        let output = if filtered != 0.0 {
            let output = car_axis(manual, filtered, softening);
            unsafe { output_x.write_unaligned(output) };
            output
        } else {
            manual
        };
        if steering_capture::recording() {
            steering_capture::record(now, Event::Axis {
                raw_stick_x: x,
                manual,
                gyro: sample,
                softening: high,
                output,
                filtered_gyro: filtered,
                low_speed_weight: low,
            });
        }
    }
}

// Forward the two stack arguments and add the caller's return address as the
// seventh argument. The four register arguments retain their Windows x64 ABI.
core::arch::global_asm!(
    ".global normalize_stick_entry",
    ".seh_proc normalize_stick_entry",
    "normalize_stick_entry:",
    "sub rsp, 0x38",
    ".seh_stackalloc 0x38",
    ".seh_endprologue",
    "mov rax, [rsp+0x60]",
    "mov [rsp+0x20], rax",
    "mov rax, [rsp+0x68]",
    "mov [rsp+0x28], rax",
    "mov rax, [rsp+0x38]",
    "mov [rsp+0x30], rax",
    "call {detour}",
    "add rsp, 0x38",
    "ret",
    ".seh_endproc",
    detour = sym normalize_stick_detour,
);

unsafe extern "system" {
    fn normalize_stick_entry();
}

pub fn status_label() -> &'static str {
    match HOOK_STATE.load(Ordering::Acquire) {
        1 => "OK",
        2 => "Failed",
        _ => "Waiting...",
    }
}

thread_local! {
    static CALL_STACK: RefCell<Vec<(u64, u64)>> = const { RefCell::new(Vec::new()) };
}

#[derive(Default)]
struct GyroLatch {
    block: usize,
    us: u64,
    ms: u32,
    angle: [f32; 2],
}

static LATCH: Mutex<GyroLatch> = Mutex::new(GyroLatch {
    block: 0,
    us: 0,
    ms: 0,
    angle: [0.0; 2],
});

fn now_us() -> u64 {
    START_TIME.get_or_init(Instant::now).elapsed().as_micros() as u64
}

#[inline]
fn same_tick(last_us: u64, now: u64, last_ms: u32, engine_ms: u32) -> bool {
    let dt = now.saturating_sub(last_us);
    dt < 1_500 || (engine_ms != 0 && engine_ms == last_ms && dt < 50_000)
}

unsafe extern "C" fn on_look_enter(block: u64, ret_addr: u64) -> u64 {
    if !game::ptr_ok(block) {
        return ret_addr;
    }
    CALL_STACK.with(|s| s.borrow_mut().push((block, ret_addr)));
    look_pull_after as *const () as usize as u64
}

unsafe extern "C" fn on_look_return() -> u64 {
    let Some((block, ret_addr)) = CALL_STACK.with(|s| s.borrow_mut().pop()) else {
        return 0;
    };
    let _ = std::panic::catch_unwind(|| {
        apply_gyro(block);
    });
    ret_addr
}

fn apply_gyro(block: u64) {
    if !FIRST_TICK_LOGGED.swap(true, Ordering::AcqRel) {
        tracing::info!("GyroAim look_pull hook fired (camera loop active)");
    }
    let block_locked = unsafe {
        let count = (block as *const u8).add(0x34c).cast::<u32>().read_unaligned();
        let s20 = (block as *const u8).add(0x20).cast::<f32>().read_unaligned();
        let s24 = (block as *const u8).add(0x24).cast::<f32>().read_unaligned();
        let s30 = (block as *const u8).add(0x30).cast::<f32>().read_unaligned();
        let s34 = (block as *const u8).add(0x34).cast::<f32>().read_unaligned();
        count == 0 || (s20 == 0.0 && s24 == 0.0) || (s30 == 0.0 && s34 == 0.0)
    };
    let now = now_us();
    let engine_ms = game::engine_time_ms();
    let active = !block_locked && game::camera_active();

    let [gx, gy] = {
        let mut latch = LATCH.lock().unwrap_or_else(|e| e.into_inner());
        if active && latch.block != 0 && latch.block != block as usize && same_tick(latch.us, now, latch.ms, engine_ms) {
            latch.angle
        } else {
            let h = hid::take_gyro();
            let s = sdl::take_gyro();
            let angle = if h[0] != 0.0 || h[1] != 0.0 { h } else { s };
            latch.angle = if active && latch.block != 0 && now.saturating_sub(latch.us) <= STALE_US {
                angle
            } else {
                [0.0; 2]
            };
            latch.block = if active { block as usize } else { 0 };
            latch.us = now;
            latch.ms = engine_ms;
            latch.angle
        }
    };
    if gx == 0.0 && gy == 0.0 {
        return;
    }
    unsafe {
        let zoom = |at: usize| {
            let z = (block as *const u8).add(at).cast::<f32>().read_unaligned();
            if z.is_finite() && (0.02..=2.0).contains(&z) { z } else { 1.0 }
        };
        let dh = -gx * zoom(0x30);
        let dp = gy * zoom(0x34);
        let heading = (block as *mut u8).cast::<f32>();
        let pitch = (block as *mut u8).add(0x04).cast::<f32>();
        let (h, p) = (heading.read_unaligned(), pitch.read_unaligned());
        heading.write_unaligned(if h.is_finite() { h + dh } else { dh });
        pitch.write_unaligned(if p.is_finite() { p + dp } else { dp });
        (block as *mut u8).add(0x8c).cast::<f32>().write_unaligned(1.0);
        (block as *mut u8).add(0x90).cast::<u32>().write_unaligned(engine_ms);
        (block as *mut u8).add(0x94).write(1);
    }
}

#[cfg(target_arch = "x86_64")]
core::arch::global_asm!(
    ".global look_pull_detour",
    "look_pull_detour:",
    // Preserve volatile integer + XMM argument registers (rcx, rdx, r8, r9, xmm0..xmm3).
    "sub rsp, 0x68",
    "mov [rsp+0x20], rcx",
    "mov [rsp+0x28], rdx",
    "mov [rsp+0x30], r8",
    "mov [rsp+0x38], r9",
    "movdqu [rsp+0x40], xmm0",
    "movdqu [rsp+0x50], xmm1",
    "mov rdx, [rsp+0x68]", // caller return address
    // rcx already holds LookInputBlock*
    "sub rsp, 0x20",
    "movdqu [rsp+0x00], xmm2",
    "movdqu [rsp+0x10], xmm3",
    "sub rsp, 0x20",
    "call {enter}",
    "add rsp, 0x20",
    "movdqu xmm2, [rsp+0x00]",
    "movdqu xmm3, [rsp+0x10]",
    "add rsp, 0x20",
    "mov [rsp+0x68], rax", // replace return address with look_pull_after (or original if invalid)
    "movdqu xmm0, [rsp+0x40]",
    "movdqu xmm1, [rsp+0x50]",
    "mov rcx, [rsp+0x20]",
    "mov rdx, [rsp+0x28]",
    "mov r8, [rsp+0x30]",
    "mov r9, [rsp+0x38]",
    "add rsp, 0x68",
    "jmp qword ptr [rip + {orig}]",

    ".global look_pull_after",
    "look_pull_after:",
    // On entry after `ret`, rsp is 16n. Allocate 0x60 so rsp stays 16-byte aligned before `call`.
    "sub rsp, 0x60",
    "mov [rsp+0x00], rax",
    "movdqu [rsp+0x10], xmm0",
    "movdqu [rsp+0x20], xmm1",
    "movdqu [rsp+0x30], xmm2",
    "movdqu [rsp+0x40], xmm3",
    "sub rsp, 0x20",
    "call {ret}",
    "add rsp, 0x20",
    "mov r11, rax",        // save original return address
    "mov rax, [rsp+0x00]",
    "movdqu xmm0, [rsp+0x10]",
    "movdqu xmm1, [rsp+0x20]",
    "movdqu xmm2, [rsp+0x30]",
    "movdqu xmm3, [rsp+0x40]",
    "add rsp, 0x60",
    "jmp r11",
    enter = sym on_look_enter,
    ret = sym on_look_return,
    orig = sym ORIG_LOOK_PULL,
);

unsafe extern "C" {
    fn look_pull_detour();
    fn look_pull_after();
}

/// Waits for the mapped GTA VI 1.0.2.1 title image, validates its PE header
/// and `look_pull` entry, and installs the MinHook detour.
pub fn wait_and_install() -> Result<usize, String> {
    let deadline = Instant::now() + Duration::from_secs(120);
    // The layer maps the game a moment after this starts and puts its own hooks
    // on it right then: wait for the mapped image, then a little longer, so that
    // this neither reads too early nor races the layer's own look_pull hook.
    let settle = Duration::from_secs(2);
    let mut seen: Option<(usize, Instant)> = None;
    let mut last_err = String::new();
    let (base, target) = loop {
        match find_title_base() {
            Some(b) if seen.is_some_and(|(at, _)| at == b) => {
                let since = seen.map_or(Duration::ZERO, |(_, t)| t.elapsed());
                if since >= settle {
                    let target = b + LOOK_PULL_RVA;
                    if !readable(target, LOOK_PULL_PROLOGUE.len()) {
                        last_err = "look_pull RVA is not readable".into();
                    } else {
                        let bytes = unsafe { std::slice::from_raw_parts(target as *const u8, LOOK_PULL_PROLOGUE.len()) };
                        let ok_entry = bytes == LOOK_PULL_PROLOGUE || bytes[0] == 0xE9 || (bytes[0] == 0xFF && bytes[1] == 0x25);
                        if ok_entry {
                            break (b, target);
                        }
                        last_err = format!("unexpected look_pull prologue: {bytes:02x?}");
                    }
                }
            }
            Some(b) => {
                tracing::info!(base = format_args!("{b:#x}"), "GyroAim found the game image; hooking in {} s", settle.as_secs());
                seen = Some((b, Instant::now()));
            }
            None => {}
        }
        if Instant::now() >= deadline {
            if !last_err.is_empty() {
                return Err(last_err);
            }
            return Err("timed out waiting for GTA VI build 1.0.2.1 image".into());
        }
        std::thread::sleep(Duration::from_millis(250));
    };
    // SAFETY: verified build 1.0.2.1 target; module is pinned for process lifetime.
    unsafe {
        let orig = MinHook::create_hook(target as *mut c_void, look_pull_detour as *const () as *mut c_void)
            .map_err(|e| format!("MinHook create_hook failed: {e:?}"))?;
        ORIG_LOOK_PULL.store(orig as usize, Ordering::Release);
        MinHook::enable_hook(target as *mut c_void)
            .map_err(|e| format!("MinHook enable_hook failed: {e:?}"))?;
    }
    game::set_title_base(base);
    HOOK_STATE.store(1, Ordering::Release);
    Ok(base)
}

pub fn mark_failed() {
    HOOK_STATE.store(2, Ordering::Release);
}

fn find_title_base() -> Option<usize> {
    if let Some(base) = find_via_vicehook() {
        return Some(base);
    }
    scan_memory_for_title()
}

fn find_via_vicehook() -> Option<usize> {
    unsafe {
        let vh = GetModuleHandleW(w!("ViceHook.dll"));
        if vh.is_null() {
            return None;
        }
        let get_ver: unsafe extern "C" fn() -> u32 =
            std::mem::transmute(GetProcAddress(vh, c"getGameVersion".as_ptr().cast())?);
        let get_base: unsafe extern "C" fn() -> *mut c_void =
            std::mem::transmute(GetProcAddress(vh, c"getGameBase".as_ptr().cast())?);
        if get_ver() != game::BUILD_TIMESTAMP {
            return None;
        }
        let base = get_base() as usize;
        is_target_pe(base).then_some(base)
    }
}

fn scan_memory_for_title() -> Option<usize> {
    let mut addr = 0x1_0000usize;
    while addr < 0x0000_7fff_0000_0000 {
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        let got = unsafe { VirtualQuery(addr as *const c_void, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
        if got == 0 {
            break;
        }
        let base = info.BaseAddress as usize;
        let next = base.saturating_add(info.RegionSize);
        // Only a mapped image: a plain copy of the game file in memory (as the
        // layer reads it before mapping it) has the same header but not the
        // same layout.
        if info.State == MEM_COMMIT
            && info.Type == MEM_IMAGE
            && info.Protect & (PAGE_NOACCESS | PAGE_GUARD) == 0
            && is_target_pe(base)
        {
            return Some(base);
        }
        if next <= addr {
            break;
        }
        addr = next;
    }
    None
}

fn is_target_pe(base: usize) -> bool {
    if base == 0 || !readable(base, 0x100) {
        return false;
    }
    unsafe {
        if *(base as *const u16) != 0x5A4D {
            return false;
        }
        let e_lfanew = *((base + 0x3C) as *const u32) as usize;
        if e_lfanew < 0x40 || e_lfanew > 0x1000 || !readable(base + e_lfanew, 0x58) {
            return false;
        }
        let nt = base + e_lfanew;
        if *(nt as *const u32) != 0x4550 {
            return false;
        }
        let timestamp = *((nt + 0x08) as *const u32);
        let size_of_image = *((nt + 0x50) as *const u32) as usize;
        timestamp == game::BUILD_TIMESTAMP && size_of_image >= game::MIN_IMAGE_SIZE
    }
}

fn readable(addr: usize, len: usize) -> bool {
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    let got = unsafe { VirtualQuery(addr as *const c_void, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
    got != 0
        && info.State == MEM_COMMIT
        && info.Protect & (PAGE_NOACCESS | PAGE_GUARD) == 0
        && addr.checked_add(len).is_some_and(|end| end <= info.BaseAddress as usize + info.RegionSize)
}
