// SPDX-License-Identifier: GPL-3.0-or-later
//! Vehicle analog input used by the VISE plugin.

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use minhook::MinHook;

use crate::{game, steering};
use crate::steering_capture::{self, Event};
use crate::steering::VehicleMode;
use crate::vehicle_response::{Tuning, smoothstep};

use super::readable;

const NORMALIZE_STICK_RVA: usize = 0x001f_ed50;
const NORMALIZE_STICK_PROLOGUE: [u8; 9] = [0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x28];
const LEFT_STICK_CALL_RVA: usize = 0x001f_ecff;
const LEFT_STICK_CALL: [u8; 5] = [0xe8, 0x4c, 0, 0, 0];
const LEFT_STICK_X_OFFSET: usize = 0x38;
const PAD_SLOT_OFFSET: usize = 0x2c;
const STICK_OVERRIDE_THRESHOLD: f32 = 0.18;
const CAR_STICK_TAKEOVER: f32 = 0.34;
static ORIG_NORMALIZE_STICK: AtomicUsize = AtomicUsize::new(0);
static VEHICLE_STICK_HOOK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
static PLANE_STICK_SEEN: AtomicBool = AtomicBool::new(false);
static CAR_STICK_SEEN: AtomicBool = AtomicBool::new(false);
static CAR_MANUAL_SEEN: AtomicBool = AtomicBool::new(false);
static CAR_SPEED_TUNING: AtomicU64 = AtomicU64::new(0);
static RESPONSE_ENABLED: AtomicBool = AtomicBool::new(false);
static RESPONSE: Mutex<ResponseExchange> = Mutex::new(ResponseExchange {
    mode: None, tuning: [Tuning { gain_delta: 0.0, smoothing_s: 0.0 }; 2], generation: 0, command: None,
});

thread_local! {
    static LOW_SPEED_GYRO: RefCell<LowSpeedGyro> = const { RefCell::new(LowSpeedGyro::new()) };
    static RESPONSE_FILTER: RefCell<[ResponseFilter; 2]> = const { RefCell::new([ResponseFilter { previous: None }; 2]) };
}

struct ResponseExchange {
    mode: Option<VehicleMode>,
    tuning: [Tuning; 2],
    generation: u64,
    command: Option<(Instant, [f32; 2])>,
}

pub(crate) fn set_response(mode: Option<VehicleMode>, tuning: [Tuning; 2], reset: bool) {
    let mut exchange = RESPONSE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if reset || exchange.mode != mode {
        exchange.generation = exchange.generation.wrapping_add(1);
        exchange.command = None;
    }
    exchange.mode = mode;
    exchange.tuning = tuning;
    RESPONSE_ENABLED.store(mode.is_some(), Ordering::Release);
}

pub(crate) fn vehicle_command(mode: VehicleMode, now: Instant) -> Option<[f32; 2]> {
    let exchange = RESPONSE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if exchange.mode != Some(mode) {
        return None;
    }
    exchange.command.filter(|(at, _)| now.saturating_duration_since(*at) < Duration::from_millis(85))
        .map(|(_, command)| command)
}

fn publish_vehicle_command(mode: VehicleMode, now: Instant, command: [f32; 2]) {
    if !RESPONSE_ENABLED.load(Ordering::Acquire) {
        return;
    }
    if let Ok(mut exchange) = RESPONSE.try_lock() && exchange.mode == Some(mode) {
        exchange.command = Some((now, command));
    }
}

type Grip = Option<(u64, u32)>;

fn adapt_gyro(mode: VehicleMode, now: Instant, grip: Grip, gyro: [f32; 2]) -> ([f32; 2], Option<[Tuning; 2]>) {
    if !RESPONSE_ENABLED.load(Ordering::Acquire) {
        return (gyro, None);
    }
    let (generation, tuning) = {
        let Ok(exchange) = RESPONSE.try_lock() else { return (gyro, None) };
        if exchange.mode != Some(mode) {
            return (gyro, None);
        }
        (exchange.generation, exchange.tuning)
    };
    let output = RESPONSE_FILTER.with_borrow_mut(|filters| {
        std::array::from_fn(|axis| filters[axis].update(now, generation, grip, gyro[axis], tuning[axis]))
    });
    (output, Some(tuning))
}

#[derive(Clone, Copy)]
struct ResponseFilter {
    previous: Option<(Instant, u64, Grip, f32)>,
}

impl ResponseFilter {
    fn update(&mut self, now: Instant, generation: u64, grip: Grip, gyro: f32, tuning: Tuning) -> f32 {
        let target = (gyro * (1.0 + tuning.gain_delta * (1.0 - gyro * gyro))).clamp(-1.0, 1.0);
        let smoothing = tuning.smoothing_s * (1.0 - smoothstep((target.abs() - 0.22) / 0.48));
        let output = if smoothing > 0.0 && target != 0.0
            && let Some((at, previous_generation, previous_grip, previous)) = self.previous
            && generation == previous_generation && grip == previous_grip
            && target * previous >= 0.0 && target.abs() > previous.abs()
            && now.saturating_duration_since(at) < Duration::from_millis(100)
        {
            let dt = now.saturating_duration_since(at).as_secs_f32();
            previous + (target - previous) * (1.0 - (-dt / smoothing).exp())
        } else {
            target
        };
        self.previous = (tuning.smoothing_s > 0.0).then_some((now, generation, grip, output));
        output
    }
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
    // the player countersteers, fade out gyro continuously until the stick
    // takes over at the threshold.
    let remaining_gyro = if manual * gyro < 0.0 {
        1.0 - smoothstep((manual.abs() - 0.045) / (CAR_STICK_TAKEOVER - 0.045))
    } else {
        1.0 - manual.abs()
    };
    (manual + remaining_gyro * gyro).clamp(-1.0, 1.0)
}

fn countersteer_takes_over(manual: f32, gyro: f32) -> bool {
    manual.abs() >= CAR_STICK_TAKEOVER && manual * gyro < 0.0
}

fn adapt_lateral(
    manual: f32, gyro: f32, softening: f32, filter: impl FnOnce(f32) -> f32,
) -> (f32, f32) {
    let filtered = filter(if countersteer_takes_over(manual, gyro) { 0.0 } else { gyro });
    (car_axis(manual, filtered, softening), filtered)
}

/// The gyro value for one flight axis, unless the gyro is neutral or the raw stick has taken over.
fn flight_axis(raw_stick: f32, gyro: f32) -> Option<f32> {
    (gyro != 0.0 && gyro.is_finite() && raw_stick.abs() < STICK_OVERRIDE_THRESHOLD).then_some(gyro)
}

#[test]
fn flight_input_leaves_neutral_or_manually_moved_axes_to_the_stick() {
    assert_eq!(flight_axis(0.04, 0.0), None);
    assert_eq!(flight_axis(0.0, f32::NAN), None);
    assert_eq!(flight_axis(-0.02, 0.65), Some(0.65));
    assert_eq!(flight_axis(0.02, -0.05), Some(-0.05));
    assert_eq!(flight_axis(0.5, -0.65), None);
    assert_eq!(flight_axis(-0.5, 0.65), None);
}

#[test]
fn adaptive_smoothing_yields_to_neutral_reverse_full_input_and_new_grips() {
    let start = Instant::now();
    let mut filter = ResponseFilter { previous: None };
    let tuning = Tuning { gain_delta: -0.25, smoothing_s: 0.075 };
    let grip = Some((1, 0));
    let at = |ms| start + Duration::from_millis(ms);
    assert_eq!(filter.update(at(0), 1, grip, 0.0, tuning), 0.0);
    let eased = filter.update(at(20), 1, grip, 0.2, tuning);
    assert!((0.025..0.08).contains(&eased));
    assert!(filter.update(at(40), 1, grip, -0.2, tuning) < -0.14);
    assert_eq!(filter.update(at(60), 1, grip, 0.0, tuning), 0.0);
    assert_eq!(filter.update(at(80), 1, grip, 1.0, tuning), 1.0);
    assert!(filter.update(at(100), 2, grip, 0.2, tuning) > 0.14);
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
fn adaptive_lateral_mix_is_continuous_across_stick_takeover() {
    let start = Instant::now();
    for smoothing_s in [0.0, 0.030] {
        for gain_delta in [-0.12, 0.13125] {
            for sign in [-1.0, 1.0] {
                for stick_direction in [-1.0, 1.0] {
                    let tuning = Tuning { gain_delta, smoothing_s };
                    let grip = Some((1, 0));
                    let mut filter = ResponseFilter { previous: None };
                    let mut previous: Option<f32> = None;
                    for (i, stick) in [0.339, 0.340, 0.341, 0.340, 0.339].into_iter().enumerate() {
                        let time = start + Duration::from_millis(i as u64 * 16);
                        let manual = stick * sign * stick_direction;
                        let (output, adapted) = adapt_lateral(manual, 0.4 * sign, 0.0, |gyro| {
                            filter.update(time, 1, grip, gyro, tuning)
                        });
                        if let Some(last) = previous {
                            assert!((output - last).abs() < 0.002, "{output} after {last}");
                        }
                        if stick_direction < 0.0 && stick >= CAR_STICK_TAKEOVER {
                            assert_eq!((output, adapted), (manual, 0.0));
                        } else if stick_direction > 0.0 {
                            assert!(adapted.abs() > 0.3);
                        }
                        previous = Some(output);
                    }
                }
            }
        }
    }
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
    x: f32,
    y: f32,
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
    let mode = vehicle_stick.then(steering::active_mode).flatten();
    // SAFETY: forward the same output fields and calibration to the engine.
    unsafe { original(output_x, output_y, x, y, deadzone_x, deadzone_y) };
    if let Some(mode) = mode.filter(|mode| mode.is_flight() && !output_y.is_null()) {
        // Written after the normalizer: its radial deadzone would swallow small
        // tilts. It only scales the stick, so the signs are the same on both sides:
        // X is positive to the right, and Y is positive toward the player.
        let sample = steering::current_flight_sample(mode);
        let [roll, pitch] = sample.map_or([0.0; 2], |sample| sample.plane);
        let now = Instant::now();
        let grip = sample.map(|sample| (sample.id, sample.recenter_count));
        let ([roll, pitch], tuning) = adapt_gyro(mode, now, grip, [
            if x.abs() >= STICK_OVERRIDE_THRESHOLD { 0.0 } else { roll },
            if y.abs() >= STICK_OVERRIDE_THRESHOLD { 0.0 } else { pitch },
        ]);
        for (output, raw, gyro) in [(output_x, x, roll), (output_y, y, pitch)] {
            if let Some(value) = flight_axis(raw, gyro) {
                // SAFETY: the original call above wrote both of these output fields.
                unsafe { output.write_unaligned(value) };
                if !PLANE_STICK_SEEN.swap(true, Ordering::Relaxed) {
                    tracing::info!(roll, pitch, deadzone = deadzone_x, "GyroAim gyro flight is moving the stick in the pilot seat");
                }
            }
        }
        // SAFETY: the verified left-stick caller initialized both outputs.
        let output = unsafe { [output_x.read_unaligned(), output_y.read_unaligned()] };
        if steering_capture::recording(mode) {
            publish_vehicle_command(mode, now, output);
            steering_capture::record(mode, now, Event::FlightAxes {
                raw: [x, y], gyro: sample, output, adapted: [roll, pitch], tuning,
            });
        }
    }
    if let Some(mode) = mode.filter(|mode| !mode.is_flight()) {
        if !CAR_STICK_SEEN.swap(true, Ordering::Relaxed) {
            tracing::info!("GyroAim Native driving stick active in the driver seat");
        }
        // SAFETY: the verified left-stick caller passed this initialized X-channel
        // output to the original normalizer. Preserve its deadzone and Y axis.
        let manual = unsafe { output_x.read_unaligned() };
        let sample = steering::current_lateral_sample(mode);
        let gyro = sample.map_or(0.0, |sample| sample.car);
        let speed_tuning = CAR_SPEED_TUNING.load(Ordering::Relaxed);
        let low = f32::from_bits((speed_tuning >> 32) as u32);
        let high = f32::from_bits(speed_tuning as u32);
        let softening = car_softening(low, high);
        let now = Instant::now();
        let grip = sample.map(|sample| (sample.id, sample.recenter_count));
        let filtered = LOW_SPEED_GYRO.with_borrow_mut(|steering| steering.update(now, grip, gyro, low));
        let mut tuning = None;
        let (output, adapted) = adapt_lateral(manual, filtered, softening, |gyro| {
            let ([adapted, _], applied) = adapt_gyro(mode, now, grip, [gyro, 0.0]);
            tuning = applied;
            adapted
        });
        if countersteer_takes_over(manual, filtered) && !CAR_MANUAL_SEEN.swap(true, Ordering::Relaxed) {
            tracing::info!(manual, "GyroAim Native car stick has manual priority");
        }
        if adapted != 0.0 {
            // SAFETY: the verified left-stick caller initialized this output.
            unsafe { output_x.write_unaligned(output) };
        }
        if steering_capture::recording(mode) {
            publish_vehicle_command(mode, now, [output, 0.0]);
            steering_capture::record(mode, now, Event::Axis {
                raw_stick_x: x,
                manual,
                gyro: sample,
                softening: high,
                output,
                filtered_gyro: adapted,
                low_speed_gyro: filtered,
                tuning,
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
