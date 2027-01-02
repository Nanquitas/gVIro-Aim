// SPDX-License-Identifier: GPL-3.0-or-later
//! Gravity-based gyro steering wheel (ported from `joisful/vodka-dualsense`).
//! Tracks rotation about the controller face and uses gravity to correct drift
//! when the controller returns to a steady, upright grip.
//! Side Tilt steers by lowering one grip. Auto blends Side Tilt into Wheel
//! as the trigger edge rises from flat to upright.
//! The configured touchpad gesture recenters the current controls.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::config::{LateralSettings, PlaneSettings, RecenterGesture, Settings, SteeringMode, TouchGate};
use crate::touchpad::{RecenterTap, TouchPackets};

const SETTLE_S: f32 = 0.4;
const STALE: Duration = Duration::from_millis(250);
const CAR_REPORT_GAP: Duration = Duration::from_millis(125);
const OUT_RESET: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum VehicleMode {
    Car = 1,
    Plane = 2,
    Motorcycle = 3,
    Boat = 4,
    Helicopter = 5,
    Quad = 6,
    Bicycle = 7,
    Watercraft = 8,
}

impl VehicleMode {
    pub(crate) fn from_raw(value: u8) -> Option<Self> {
        match value {
            1 => Some(Self::Car),
            2 => Some(Self::Plane),
            3 => Some(Self::Motorcycle),
            4 => Some(Self::Boat),
            5 => Some(Self::Helicopter),
            6 => Some(Self::Quad),
            7 => Some(Self::Bicycle),
            8 => Some(Self::Watercraft),
            _ => None,
        }
    }

    pub(crate) fn is_flight(self) -> bool {
        matches!(self, Self::Plane | Self::Helicopter)
    }

    pub(crate) fn lateral_settings(self, settings: &Settings) -> Option<&LateralSettings> {
        match self {
            Self::Motorcycle => Some(settings.motorcycle()),
            Self::Quad => Some(settings.quad()),
            Self::Bicycle => Some(settings.bicycle()),
            Self::Boat => Some(settings.boat()),
            Self::Watercraft => Some(settings.watercraft()),
            _ => None,
        }
    }
}

static AIM_PRIORITY: AtomicBool = AtomicBool::new(false);
static ACTIVE_MODE: AtomicU8 = AtomicU8::new(0);
static RECENTER_GEN: AtomicU32 = AtomicU32::new(0);
static SEAT: Mutex<SeatContext> = Mutex::new(SeatContext { mode: None, left: None });
static PADS: LazyLock<Mutex<SteeringPads>> = LazyLock::new(Mutex::default);

#[derive(Default)]
struct SeatContext {
    mode: Option<VehicleMode>,
    left: Option<(VehicleMode, Instant)>,
}

impl SeatContext {
    fn controls(&self, now: Instant) -> Option<VehicleMode> {
        // A missing lateral seat cuts the output immediately. Keep integrating
        // sensor reports against its existing profile until the grace period ends.
        self.mode.or_else(|| {
            self.left.filter(|(mode, at)| !mode.is_flight() && now.saturating_duration_since(*at) < OUT_RESET)
                .map(|(mode, _)| mode)
        })
    }
}

// Seat changes invalidate the steering center across all controller instances.
#[cfg(test)]
pub(crate) static VEHICLE_CONTEXT_TEST_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy)]
pub(crate) struct Sample {
    pub id: u64,
    generation: u32,
    mode: Option<VehicleMode>,
    pub car: f32,
    #[cfg(all(not(pengvin), feature = "vise"))]
    pub recenter_count: u32,
    #[cfg(all(not(pengvin), feature = "vise"))]
    pub(crate) plane: [f32; 2],
    #[cfg(all(not(pengvin), feature = "vise"))]
    pub(crate) clutched: bool,
    pub at: Instant,
}

#[derive(Default)]
struct SteeringPads {
    samples: Vec<Sample>,
    owner: Option<u64>,
}

impl SteeringPads {
    fn select(&mut self, mode: VehicleMode, generation: u32, now: Instant) -> Option<Sample> {
        let gap = if mode.is_flight() { STALE } else { CAR_REPORT_GAP };
        let fresh = |p: &Sample| now.saturating_duration_since(p.at) < gap;
        let usable = |p: &Sample| p.mode == Some(mode) && p.generation == generation;
        // Give the current pad time to publish a usable pose after a mode
        // change or invalid report. Another pad can take over once it expires.
        if let Some(owner) = self.samples.iter().find(|p| Some(p.id) == self.owner && fresh(p)) {
            return usable(owner).then_some(*owner);
        }
        let candidate = self.samples.iter().find(|p| fresh(p) && usable(p)).copied();
        self.owner = candidate.map(|p| p.id);
        candidate
    }

    fn forget(&mut self, id: u64) {
        self.samples.retain(|p| p.id != id);
        if self.owner == Some(id) {
            self.owner = None;
        }
    }
}

// Keep the seat and the physical stick intact while aiming. Invalidate the
// last tilt before restoring control so a short aim cannot replay an old turn.
pub(crate) fn set_aim_priority(active: bool) {
    if aim_priority() != active {
        if !active {
            request_recenter();
        }
        AIM_PRIORITY.store(active, Ordering::Release);
        tracing::info!(active, "GyroAim driver weapon priority");
    }
}

pub(crate) fn aim_priority() -> bool {
    AIM_PRIORITY.load(Ordering::Acquire)
}

fn live_mode() -> u8 {
    if aim_priority() { 0 } else { ACTIVE_MODE.load(Ordering::Acquire) }
}

/// Whether the current seat requests gyro input, even if its sensor is missing.
pub fn is_live() -> bool {
    live_mode() != 0
}

/// Only a fresh steering source can take ownership of camera gyro. Windows
/// SDL pads publish camera motion but do not feed the Sony tilt reader.
pub(crate) fn has_control_sample() -> bool {
    VehicleMode::from_raw(live_mode())
        .is_some_and(|mode| latest(mode, |_| true))
}

pub fn is_active(mode: VehicleMode) -> bool {
    live_mode() == mode as u8
}

#[cfg(all(not(pengvin), feature = "vise"))]
pub(crate) fn active_mode() -> Option<VehicleMode> {
    VehicleMode::from_raw(live_mode())
}

/// Refreshes driver-seat lifecycle for automatic recentering and aim suppression.
pub fn update_context(enabled: bool, in_driving_seat: bool, blocked: bool, now: Instant) {
    if !enabled {
        let mut seat = SEAT.lock().unwrap_or_else(PoisonError::into_inner);
        ACTIVE_MODE.store(0, Ordering::Release);
        *seat = SeatContext::default();
        return;
    }
    update_vehicle(in_driving_seat.then_some(VehicleMode::Car), blocked, now);
}

/// Keeps the center across brief interruptions in the same lateral mode.
/// Recenters on flight entry, a change of mode, or a gap of at least 500 ms.
pub fn update_vehicle(mode: Option<VehicleMode>, blocked: bool, now: Instant) {
    let mut seat = SEAT.lock().unwrap_or_else(PoisonError::into_inner);
    let last = std::mem::replace(&mut seat.mode, mode);
    let Some(mode) = mode else {
        ACTIVE_MODE.store(0, Ordering::Release);
        if let Some(last) = last {
            seat.left = Some((last, now));
        }
        return;
    };
    if last != Some(mode) {
        let left = seat.left.take();
        if last.is_some() || mode.is_flight()
            || left.is_none_or(|(kind, t)| kind != mode || now.saturating_duration_since(t) >= OUT_RESET)
        {
            ACTIVE_MODE.store(0, Ordering::Release);
            RECENTER_GEN.fetch_add(1, Ordering::Release);
        }
    }
    ACTIVE_MODE.store(if blocked { 0 } else { mode as u8 }, Ordering::Release);
}

/// Requests that every tilt steering pad treat its current angle as straight ahead.
pub fn request_recenter() {
    RECENTER_GEN.fetch_add(1, Ordering::Release);
}

pub fn forget(id: u64) {
    PADS.lock().unwrap_or_else(PoisonError::into_inner).forget(id);
}

pub fn current_value() -> f32 {
    latest(VehicleMode::Car, |sample| sample.car)
}

#[cfg(all(not(pengvin), feature = "vise"))]
pub(crate) fn current_lateral_sample(mode: VehicleMode) -> Option<Sample> {
    latest(mode, |sample| Some(*sample))
}

#[cfg(all(not(pengvin), feature = "vise"))]
pub(crate) fn current_flight_sample(mode: VehicleMode) -> Option<Sample> {
    latest(mode, |sample| Some(*sample))
}

fn latest<T: Default>(mode: VehicleMode, read: impl FnOnce(&Sample) -> T) -> T {
    let mut pads = PADS.lock().unwrap_or_else(PoisonError::into_inner);
    if !is_active(mode) { return T::default(); }
    pads.select(mode, RECENTER_GEN.load(Ordering::Acquire), Instant::now())
        .as_ref().map_or_else(T::default, read)
}

/// Converts a tilt angle (degrees right of center) into steering `[-1.0, 1.0]`.
pub fn wheel_curve(tilt_deg: f32, deadzone_deg: f32, lock_deg: f32, sensitivity: f32) -> f32 {
    let span = (lock_deg - deadzone_deg).max(1.0);
    let past = (tilt_deg.abs() - deadzone_deg).max(0.0) * tilt_deg.signum();
    (past * sensitivity / span).clamp(-1.0, 1.0)
}

#[derive(Clone, Copy)]
struct GravityReference {
    bank_deg: f32,
    normal: f32,
}

impl GravityReference {
    fn from_up(up: [f32; 3]) -> Option<Self> {
        (up[0].hypot(up[1]) >= 0.82).then(|| Self {
            bank_deg: (-up[0]).atan2(up[1]).to_degrees(),
            normal: up[2],
        })
    }
}

struct WheelRoll {
    angle_deg: f32,
    gravity: Option<GravityReference>,
    neutral_lateral: Option<f32>,
    steady_s: f32,
    center_s: f32,
    large_center_s: f32,
    previous_center: Option<f32>,
    correction: Correction,
    auto_wheel: f32,
    side_sign: f32,
}

#[derive(Clone, Copy, Default)]
#[cfg_attr(any(pengvin, not(feature = "vise")), allow(dead_code))]
pub(crate) enum Correction {
    #[default]
    NoReference,
    DuplicateSample,
    FlatGrip,
    NoLateralReference,
    UnreliableGravity,
    GripMoving,
    Settling,
    OutsideNeutralRange,
    Disagreement(f32),
    Applied { target_deg: f32, step_deg: f32 },
}

#[cfg(all(not(pengvin), feature = "vise"))]
#[derive(Clone, Copy)]
pub(crate) struct SteeringObservation {
    pub pose_valid: bool,
    pub up: Option<[f32; 3]>,
    pub angle_deg: f32,
    pub steady_s: f32,
    pub correction: Correction,
    pub recenter_count: u32,
    pub clutched: bool,
    pub input_before_smoothing: f32,
    pub smoothed_input: f32,
    pub wheel_weight: f32,
}

#[cfg(all(not(pengvin), feature = "vise"))]
#[derive(Clone, Copy)]
pub(crate) struct FlightObservation {
    pub angles_deg: [f32; 2],
    pub input: [f32; 2],
    pub output: [f32; 2],
}

impl WheelRoll {
    fn recenter(up: Option<[f32; 3]>) -> Self {
        Self {
            angle_deg: 0.0,
            gravity: up.and_then(GravityReference::from_up),
            neutral_lateral: up.map(|up| up[0]),
            steady_s: 0.0,
            center_s: 0.0,
            large_center_s: 0.0,
            previous_center: None,
            correction: Correction::NoReference,
            auto_wheel: up.and_then(wheel_weight).unwrap_or(1.0),
            // On Sony pads, the button face is up in the usual flat grip
            // when the measured up vector has a negative Z component.
            side_sign: up.filter(|up| up[2].abs() >= 0.45).map_or(-1.0, |up| up[2].signum()),
        }
    }

    fn reacquire(&mut self, up: [f32; 3]) {
        if let Some(neutral) = self.neutral_lateral {
            self.angle_deg = (neutral.clamp(-1.0, 1.0).asin() - up[0].clamp(-1.0, 1.0).asin()).to_degrees();
        }
        self.steady_s = 0.0;
        self.center_s = 0.0;
        self.large_center_s = 0.0;
        self.previous_center = None;
        self.correction = Correction::NoReference;
        if let Some(weight) = wheel_weight(up) {
            self.auto_wheel = weight;
        }
    }

    fn update(&mut self, mode: SteeringMode, up: [f32; 3], gyro_dps: [f32; 3], dt_s: f32, gravity_reliable: bool) {
        let [pitch, side_tilt, twist] = gyro_dps;
        // Use the incremental twist around the face. The twist of the whole
        // relative pose can change when combining two tilts, even if neither
        // was a steering motion. In a flat grip, also discount the small
        // face component that often accompanies tipping one side of the pad.
        let swing = pitch.hypot(side_tilt);
        let flat = ((0.75 - up[0].hypot(up[1])) / 0.45).clamp(0.0, 1.0);
        let bleed = ((swing - 15.0) / 45.0).clamp(0.0, 1.0)
            * (1.0 - (twist.abs() / (0.50 * swing.max(1.0))).clamp(0.0, 1.0));
        let wheel_rate = -twist * (1.0 - flat * bleed);
        let steering_rate = if mode == SteeringMode::Wheel {
            wheel_rate
        } else {
            if gravity_reliable && up[2].abs() >= 0.65 && side_tilt.abs() < 25.0 {
                self.side_sign = up[2].signum();
            }
            if mode == SteeringMode::Auto && let Some(target) = wheel_weight(up) {
                self.auto_wheel += (target - self.auto_wheel) * (1.0 - (-dt_s / 0.12).exp());
            }
            let a = self.wheel_share(mode);
            let b = side_tilt * self.side_sign;
            // Mix angular increments around A and B. Blending two separately
            // integrated angles would jump when the grip changes mid-turn.
            b + a * (wheel_rate - b)
        };
        self.angle_deg = (self.angle_deg + steering_rate * dt_s).clamp(-180.0, 180.0);

        if mode != SteeringMode::Wheel {
            self.correct_lateral(mode, up, gyro_dps, steering_rate, dt_s, gravity_reliable);
            return;
        }

        let Some(measured) = GravityReference::from_up(up) else {
            self.steady_s = 0.0;
            self.center_s = 0.0;
            self.large_center_s = 0.0;
            self.previous_center = None;
            self.correction = Correction::FlatGrip;
            return;
        };
        let steady_grip = gravity_reliable && dot(gyro_dps, gyro_dps) <= 36.0;
        self.steady_s = if steady_grip { self.steady_s + dt_s } else { 0.0 };

        // A pitch motion can keep the lateral component of gravity near the
        // calibrated center even while the total angular speed is high.
        // Check that the inferred roll is staying near center before allowing
        // a faster correction. A turn held off-center uses the usual path.
        let center = self.projected_bank(measured, up);
        let quiet_roll = center.zip(self.previous_center).is_some_and(|(now, last)| {
            signed_angle(now - last).abs() <= 38.0 * dt_s
        });
        self.previous_center = center;
        if self.recover_large_offset(center, dt_s, gravity_reliable && quiet_roll && wheel_rate.abs() <= 9.0) {
            return;
        }
        let recovery = center.filter(|target| {
            gravity_reliable && quiet_roll && gyro_dps[2].abs() < 33.0
                && target.abs() <= 7.0 && signed_angle(target - self.angle_deg).abs() <= 40.0
        });
        if let Some(target) = self.ready_center(recovery, dt_s) {
            self.correct_toward(target, dt_s, 0.15, 85.0);
            return;
        }

        if !steady_grip {
            self.correction = if gravity_reliable { Correction::GripMoving } else { Correction::UnreliableGravity };
            return;
        }
        if self.steady_s < 0.16 {
            self.correction = Correction::Settling;
            return;
        }
        let Some(target) = self.gravity_target(measured, up) else {
            self.correction = Correction::OutsideNeutralRange;
            return;
        };
        self.correct_toward(target, dt_s, 0.35, 30.0);
    }

    fn correct_lateral(
        &mut self, mode: SteeringMode, up: [f32; 3], gyro_dps: [f32; 3], steering_rate: f32,
        dt_s: f32, gravity_reliable: bool,
    ) {
        // The left-right component of gravity is invariant under pure pitch
        // about axis C. In B-only mode gravity cannot see a twist about B
        // when the trigger edge is nearly vertical.
        let a = self.wheel_share(mode);
        let lateral_projection = a * up[1] + (1.0 - a) * self.side_sign * up[2];
        let observable = up[0].abs() < 0.96 && lateral_projection >= 0.62;
        let Some(neutral) = self.neutral_lateral.filter(|_| observable) else {
            self.steady_s = 0.0;
            self.center_s = 0.0;
            self.large_center_s = 0.0;
            self.previous_center = None;
            self.correction = Correction::NoLateralReference;
            return;
        };
        let target = (neutral.clamp(-1.0, 1.0).asin() - up[0].asin()).to_degrees();
        let quiet_roll = self.previous_center.is_some_and(|last| (target - last).abs() <= 38.0 * dt_s);
        self.previous_center = Some(target);
        let steady_grip = gravity_reliable && dot(gyro_dps, gyro_dps) <= 36.0;
        self.steady_s = if steady_grip { self.steady_s + dt_s } else { 0.0 };
        if self.recover_large_offset(Some(target), dt_s, gravity_reliable && quiet_roll && steering_rate.abs() <= 9.0) {
            return;
        }
        let near_center = gravity_reliable && quiet_roll && steering_rate.abs() < 33.0
            && target.abs() <= 7.0 && (target - self.angle_deg).abs() <= 40.0;
        if let Some(target) = self.ready_center(near_center.then_some(target), dt_s) {
            self.correct_toward(target, dt_s, 0.15, 85.0);
        } else if !gravity_reliable {
            self.correction = Correction::UnreliableGravity;
        } else if !steady_grip {
            self.correction = Correction::GripMoving;
        } else if self.steady_s < 0.16 {
            self.correction = Correction::Settling;
        } else if (target - self.angle_deg).abs() <= 12.0 {
            self.correct_toward(target, dt_s, 0.35, 30.0);
        } else {
            self.correction = Correction::OutsideNeutralRange;
        }
    }

    fn ready_center(&mut self, target: Option<f32>, dt_s: f32) -> Option<f32> {
        self.center_s = if target.is_some() {
            (self.center_s + dt_s).min(0.10)
        } else {
            (self.center_s - 3.0 * dt_s).max(0.0)
        };
        target.filter(|_| self.center_s >= 0.085)
    }

    fn recover_large_offset(&mut self, target: Option<f32>, dt_s: f32, quiet: bool) -> bool {
        let Some(target) = target.filter(|target| quiet && target.abs() <= 6.0) else {
            self.large_center_s = 0.0;
            return false;
        };
        self.large_center_s = (self.large_center_s + dt_s).min(0.25);
        let error = target - self.angle_deg;
        if self.large_center_s < 0.24 || error.abs() <= 22.0 {
            return false;
        }
        // The observable grip is close to the calibrated neutral. Recover
        // even at lock, using the signed steering offset instead of wrapping
        // the angle onto the other side of a full turn.
        self.apply_correction(target, error, dt_s, 0.22, 100.0);
        true
    }

    fn wheel_share(&self, mode: SteeringMode) -> f32 {
        match mode {
            SteeringMode::Wheel => 1.0,
            SteeringMode::SideTilt => 0.0,
            SteeringMode::Auto => self.auto_wheel,
        }
    }

    fn correct_toward(&mut self, target: f32, dt_s: f32, time_constant: f32, max_rate: f32) {
        let error = signed_angle(target - self.angle_deg);
        // An inverted or folded-over grip can have an ambiguous horizon.
        if error.abs() < 90.0 {
            self.apply_correction(target, error, dt_s, time_constant, max_rate);
        } else {
            self.correction = Correction::Disagreement(target);
        }
    }

    fn apply_correction(&mut self, target: f32, error: f32, dt_s: f32, time_constant: f32, max_rate: f32) {
        let correction = error * (1.0 - (-dt_s / time_constant).exp());
        let step_deg = correction.clamp(-max_rate * dt_s, max_rate * dt_s);
        self.angle_deg += step_deg;
        self.correction = Correction::Applied { target_deg: target, step_deg };
    }

    fn projected_bank(&self, measured: GravityReference, up: [f32; 3]) -> Option<f32> {
        if up[1] <= 0.0 {
            return None;
        }
        if let Some(reference) = self.gravity
            && (measured.normal - reference.normal).abs() <= 0.20
        {
            return Some(signed_angle(measured.bank_deg - reference.bank_deg));
        }
        let neutral_lateral = self.neutral_lateral?;
        let in_face = up[0].hypot(up[1]);
        (neutral_lateral.abs() < in_face).then(|| {
            let neutral_bank = (-neutral_lateral / in_face).asin().to_degrees();
            signed_angle(measured.bank_deg - neutral_bank)
        })
    }

    fn gravity_target(&mut self, measured: GravityReference, up: [f32; 3]) -> Option<f32> {
        if let Some(reference) = self.gravity {
            if (measured.normal - reference.normal).abs() <= 0.20 {
                return Some(signed_angle(measured.bank_deg - reference.bank_deg));
            }
        }

        // Pitching around the left-to-right grip axis preserves the lateral
        // gravity component at neutral, even when the initial grip was flat.
        // Away from center a combination of pitch and bank is ambiguous.
        const NEAR_CENTER_DEG: f32 = 7.0;
        const MAX_DRIFT_DEG: f32 = 18.0;
        let neutral_lateral = self.neutral_lateral?;
        let in_face = up[0].hypot(up[1]);
        if up[1] <= 0.0 || neutral_lateral.abs() >= in_face || self.angle_deg.abs() > MAX_DRIFT_DEG {
            return None;
        }
        let neutral_bank = (-neutral_lateral / in_face).asin().to_degrees();
        let target = signed_angle(measured.bank_deg - neutral_bank);
        if target.abs() > NEAR_CENTER_DEG {
            return None;
        }
        self.gravity.get_or_insert(GravityReference { bank_deg: neutral_bank, normal: measured.normal });
        Some(target)
    }
}

/// Ignore lateral bank when estimating pitch. The trigger edge is high when
/// the controller's Y axis points up, and low when it points down.
fn wheel_weight(up: [f32; 3]) -> Option<f32> {
    let vertical = up[1].hypot(up[2]);
    (vertical >= 0.25).then(|| {
        let raised = (up[1] / vertical).max(0.0);
        // B below about 38 degrees from flat, A within 23 degrees of upright.
        let t = ((raised - 0.62) / 0.30).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    })
}

fn signed_angle(degrees: f32) -> f32 {
    (degrees + 180.0).rem_euclid(360.0) - 180.0
}

/// Per-controller gravity-fused tilt tracker.
pub struct Tilt {
    settings: Settings,
    seat: Option<VehicleMode>,
    up: Option<[f32; 3]>,
    neutral_right: Option<[f32; 3]>,
    neutral_top: [f32; 3],
    wheel: WheelRoll,
    mode: SteeringMode,
    recenter_for_mode: bool,
    last_fresh_report: Option<Instant>,
    reacquire_pending: bool,
    plane_roll_deg: f32,
    pitch_deg: f32,
    seen_gen: u32,
    tap: RecenterTap,
    recenter_gesture: RecenterGesture,
    pending_tap: bool,
    deadzone_deg: f32,
    lock_deg: f32,
    sensitivity: f32,
    inverted: bool,
    expo: f32,
    enabled: bool,
    touch_gate: TouchGate,
    smoothing_ms: f32,
    smoothed_car: f32,
    was_clutched: bool,
    pose_valid: bool,
    recenter_count: u32,
    touched: bool,
    shoulder_clutch: bool,
    plane: PlaneSettings,
}

impl Tilt {
    pub fn from_settings(s: Settings) -> Self {
        let tuning = s.steering_tuning();
        Self {
            settings: s,
            seat: None,
            up: None,
            neutral_right: None,
            neutral_top: [0.0, 1.0, 0.0],
            wheel: WheelRoll::recenter(None),
            mode: s.steering_mode,
            recenter_for_mode: false,
            last_fresh_report: None,
            reacquire_pending: false,
            plane_roll_deg: 0.0,
            pitch_deg: 0.0,
            seen_gen: RECENTER_GEN.load(Ordering::Acquire),
            tap: RecenterTap::default(),
            recenter_gesture: s.steering_recenter_gesture,
            pending_tap: false,
            deadzone_deg: tuning.deadzone_deg,
            lock_deg: tuning.lock_deg,
            sensitivity: tuning.sensitivity,
            inverted: s.steering_invert,
            expo: tuning.expo,
            enabled: s.steering,
            touch_gate: s.steering_touch_gate,
            smoothing_ms: tuning.smoothing_ms,
            smoothed_car: 0.0,
            was_clutched: false,
            pose_valid: false,
            recenter_count: 0,
            touched: false,
            shoulder_clutch: s.shoulder_clutch,
            plane: s.plane,
        }
    }

    pub fn set_settings(&mut self, s: Settings) {
        let touch_gate = self.seat_touch_gate();
        let shoulder_clutch = self.shoulder_clutch;
        self.settings = s;
        self.apply_controls();
        if touch_gate != self.seat_touch_gate() || shoulder_clutch != self.shoulder_clutch {
            self.was_clutched = false;
        }
    }

    fn select_seat(&mut self, seat: Option<VehicleMode>) {
        if self.seat != seat {
            self.seat = seat;
            self.tap = RecenterTap::default();
            self.pending_tap = false;
            self.was_clutched = false;
            self.apply_controls();
        }
    }

    fn seat_touch_gate(&self) -> TouchGate {
        if self.seat.is_some_and(VehicleMode::is_flight) { self.plane.touch_gate } else { self.touch_gate }
    }

    fn apply_controls(&mut self) {
        let s = &self.settings;
        let lateral = self.seat.and_then(|mode| mode.lateral_settings(s));
        let (mode, tuning, inverted, enabled, touch_gate) = lateral.map_or_else(
            || (s.steering_mode, s.steering_tuning(), s.steering_invert, s.steering, s.steering_touch_gate),
            |vehicle| (vehicle.mode, *vehicle.tuning(), vehicle.invert, vehicle.enabled, vehicle.touch_gate),
        );
        self.recenter_for_mode |= self.mode != mode;
        self.mode = mode;
        self.deadzone_deg = tuning.deadzone_deg;
        self.lock_deg = tuning.lock_deg;
        self.sensitivity = tuning.sensitivity;
        self.inverted = inverted;
        self.expo = tuning.expo;
        self.enabled = enabled;
        self.touch_gate = touch_gate;
        self.smoothing_ms = tuning.smoothing_ms;
        self.shoulder_clutch = s.shoulder_clutch;
        self.plane = match self.seat {
            Some(VehicleMode::Helicopter) => s.helicopter,
            _ => s.plane,
        };
        let gesture = match self.seat {
            Some(VehicleMode::Plane | VehicleMode::Helicopter) => self.plane.recenter_gesture,
            _ => lateral.map_or(s.steering_recenter_gesture, |vehicle| vehicle.recenter_gesture),
        };
        if self.recenter_gesture != gesture {
            self.recenter_gesture = gesture;
            self.tap = RecenterTap::default();
            self.pending_tap = false;
        }
        if !self.enabled && !self.plane.enabled {
            self.up = None;
            self.neutral_right = None;
            self.last_fresh_report = None;
            self.reacquire_pending = false;
        }
    }

    pub fn update(
        &mut self,
        id: u64,
        gyro_dps: [f32; 3],
        accel_g: [f32; 3],
        dt_s: f32,
        touch: &TouchPackets,
        clicked: bool,
        now: Instant,
    ) {
        let (controls, active, recenter_gen) = {
            let seat = SEAT.lock().unwrap_or_else(PoisonError::into_inner);
            (
                seat.controls(now),
                live_mode() != 0,
                RECENTER_GEN.load(Ordering::Acquire),
            )
        };
        self.select_seat(controls);
        if !self.enabled && !self.plane.enabled {
            return;
        }
        if !touch.as_slice().is_empty() {
            self.touched = touch.any_touch();
        }
        let shoulder_clutch = self.shoulder_clutch && crate::input::shoulder_clutch_held();
        let car_allowed = !shoulder_clutch && self.touch_gate.allows(self.touched);
        let plane_allowed = !shoulder_clutch && self.plane.touch_gate.allows(self.touched);
        let clutched = self.seat.is_some_and(|mode| {
            !(if mode.is_flight() { plane_allowed } else { car_allowed })
        });
        // A menu or phone can block output while the user is still holding the
        // clutch. Keep its input state until a valid pose can consume the release.
        if active && clutched {
            self.was_clutched = true;
        }
        if dt_s != 0.0 {
            self.resume_after_gap(now);
        }
        if active {
            self.pending_tap |= self.tap.update(self.recenter_gesture, touch, clicked, now);
        } else {
            self.tap = RecenterTap::default();
            self.pending_tap = false;
        }
        if dt_s == 0.0 {
            // A packet without a usable interval may be a duplicate or the first
            // packet after a timing gap. Only a fresh measurement resumes control.
            self.pose_valid = false;
            self.wheel.correction = Correction::DuplicateSample;
            if clutched {
                let mut pads = PADS.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(sample) = pads.samples.iter_mut().find(|sample| sample.id == id) {
                    sample.car = 0.0;
                    #[cfg(all(not(pengvin), feature = "vise"))]
                    {
                        sample.plane = [0.0; 2];
                        sample.clutched = true;
                    }
                }
            }
            return;
        }
        let reacquire = self.reacquire_pending;
        self.pose_valid = self.update_pose(gyro_dps, accel_g, dt_s);
        if !self.pose_valid {
            let mut pads = PADS.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(sample) = pads.samples.iter_mut().find(|sample| sample.id == id) {
                sample.mode = None;
            }
            return;
        }
        self.last_fresh_report = Some(now);
        let tapped = std::mem::take(&mut self.pending_tap);
        if tapped || recenter_gen != self.seen_gen || self.neutral_right.is_none()
            || (self.was_clutched && !clutched)
        {
            self.seen_gen = recenter_gen;
            self.recenter();
            if tapped {
                tracing::info!(?self.recenter_gesture, "GyroAim recentered vehicle gyro");
            }
        } else if self.recenter_for_mode {
            self.recenter_wheel();
        }
        self.was_clutched &= clutched;
        let car = self.car_input();
        self.smoothed_car = if !car_allowed {
            0.0
        } else if self.smoothing_ms == 0.0 || reacquire {
            car
        } else {
            let weight = 1.0 - (-1000.0 * dt_s / self.smoothing_ms).exp();
            self.smoothed_car + weight * (car - self.smoothed_car)
        };
        let sample = Sample {
            id,
            generation: recenter_gen,
            mode: self.seat,
            car: self.smoothed_car,
            #[cfg(all(not(pengvin), feature = "vise"))]
            recenter_count: self.recenter_count,
            #[cfg(all(not(pengvin), feature = "vise"))]
            plane: if plane_allowed { self.plane_inputs() } else { [0.0; 2] },
            #[cfg(all(not(pengvin), feature = "vise"))]
            clutched,
            at: now,
        };
        let mut pads = PADS.lock().unwrap_or_else(PoisonError::into_inner);
        match pads.samples.iter_mut().find(|p| p.id == id) {
            Some(entry) => *entry = sample,
            None => pads.samples.push(sample),
        }
    }

    fn car_input(&self) -> f32 {
        let linear = wheel_curve(self.wheel.angle_deg, self.deadzone_deg, self.lock_deg, self.sensitivity);
        invert(linear + self.expo * (linear * linear * linear - linear), self.inverted)
    }

    #[cfg(any(test, all(not(pengvin), feature = "vise")))]
    fn plane_inputs(&self) -> [f32; 2] {
        let plane = self.plane;
        let roll = wheel_curve(self.plane_roll_deg, plane.deadzone_deg, plane.roll_lock_deg, plane.roll_sensitivity);
        let pitch = wheel_curve(self.pitch_deg, plane.deadzone_deg, plane.pitch_lock_deg, plane.pitch_sensitivity);
        [invert(roll, plane.invert_roll), invert(pitch, plane.invert_pitch)]
    }

    fn recenter(&mut self) {
        self.recenter_wheel();
        self.neutral_right = Some([1.0, 0.0, 0.0]);
        self.neutral_top = [0.0, 1.0, 0.0];
        self.plane_roll_deg = 0.0;
        self.pitch_deg = 0.0;
    }

    fn recenter_wheel(&mut self) {
        self.recenter_count = self.recenter_count.wrapping_add(1);
        self.recenter_for_mode = false;
        self.reacquire_pending = false;
        self.wheel = WheelRoll::recenter(self.up);
        self.smoothed_car = 0.0;
    }

    fn begin_reacquire(&mut self) {
        self.up = None;
        self.reacquire_pending = self.neutral_right.is_some();
    }

    fn resume_after_gap(&mut self, now: Instant) {
        let flight = self.seat.is_some_and(VehicleMode::is_flight);
        let gap = if flight { STALE } else { CAR_REPORT_GAP };
        if self.last_fresh_report.is_none_or(|last| now.saturating_duration_since(last) < gap) {
            return;
        }
        self.tap = RecenterTap::default();
        if flight {
            // Gravity cannot recover the relative flight attitude after missed
            // rotation. Center both axes on the first steady grip after the gap.
            self.up = None;
            self.neutral_right = None;
            self.reacquire_pending = false;
        } else if self.enabled {
            // Keep the calibrated lateral center and reacquire from gravity.
            self.begin_reacquire();
        }
    }

    fn update_pose(&mut self, gyro_dps: [f32; 3], accel_g: [f32; 3], dt_s: f32) -> bool {
        let force = dot(accel_g, accel_g).sqrt();
        let steady = (0.7..1.3).contains(&force);
        let finite_gyro = gyro_dps.iter().all(|v| v.is_finite());
        if !(0.0..=0.1).contains(&dt_s) || !finite_gyro {
            if dt_s.is_finite() && dt_s > 0.1 && finite_gyro && self.enabled
                && !self.seat.is_some_and(VehicleMode::is_flight)
            {
                self.begin_reacquire();
            } else {
                self.up = None;
                self.neutral_right = None;
                self.reacquire_pending = false;
            }
            self.wheel.correction = Correction::NoReference;
            return false;
        }
        let Some(up) = self.up else {
            if steady {
                let measured = accel_g.map(|a| a / force);
                self.up = Some(measured);
                if self.reacquire_pending {
                    self.reacquire_pending = false;
                    self.wheel.reacquire(measured);
                }
            }
            return steady;
        };
        if dt_s == 0.0 {
            self.wheel.correction = Correction::DuplicateSample;
            return true; // Duplicate sensor timestamp.
        }
        // Express both world vectors in the new controller frame. Use a
        // second-order rotation step to keep pitch and roll axes consistent.
        let step = gyro_dps.map(|rate| -rate.to_radians() * dt_s);
        let predicted = unit(rotate_step(up, step));
        let mut gravity_reliable = false;
        let up = if steady {
            let measured = accel_g.map(|a| a / force);
            // A quick lift or drop changes apparent gravity. Trust the gyro
            // more when the acceleration magnitude or direction disagrees.
            let magnitude_confidence = ((0.25 - (force - 1.0).abs()) / 0.20).clamp(0.0, 1.0);
            let alignment = dot(predicted, measured);
            gravity_reliable = (force - 1.0).abs() < 0.08 && alignment >= 0.99;
            let direction_confidence = ((alignment - 0.93) / 0.06).clamp(0.05, 1.0);
            let share = (1.0 - (-dt_s / SETTLE_S).exp()) * magnitude_confidence * direction_confidence;
            unit(std::array::from_fn(|i| predicted[i] + (measured[i] - predicted[i]) * share))
        } else {
            predicted
        };
        self.up = Some(up);

        if let Some(right) = self.neutral_right {
            // Apply the same gravity correction to the grip reference. The
            // correction has no rotation about the estimated vertical axis.
            let correction = cross(predicted, up);
            let right = rotate_step(rotate_step(right, step), correction);
            let right = unit(right);
            self.neutral_right = Some(right);
            let top = rotate_step(rotate_step(self.neutral_top, step), correction);
            let lateral = dot(top, right);
            self.neutral_top = unit(std::array::from_fn(|i| top[i] - lateral * right[i]));
            self.wheel.update(self.mode, up, gyro_dps, dt_s, gravity_reliable);
            if self.plane.enabled {
                if right[0].hypot(right[1]) > 0.1 {
                    self.plane_roll_deg = right[1].atan2(right[0]).to_degrees();
                }
                let normal = cross(right, self.neutral_top);
                if self.neutral_top[2].hypot(normal[2]) > 0.1 {
                    self.pitch_deg = (-self.neutral_top[2]).atan2(normal[2]).to_degrees();
                }
            }
        }
        true
    }

    #[cfg(all(not(pengvin), feature = "vise"))]
    pub(crate) fn capture_observation(&self, mode: VehicleMode) -> Option<(SteeringObservation, Option<FlightObservation>)> {
        (self.seat == Some(mode)).then(|| {
            let flight = (mode.is_flight() && self.pose_valid).then(|| {
                let input = self.plane_inputs();
                FlightObservation {
                    angles_deg: [self.plane_roll_deg, self.pitch_deg],
                    input,
                    output: if self.was_clutched { [0.0; 2] } else { input },
                }
            });
            (self.observation(), flight)
        })
    }

    #[cfg(all(not(pengvin), feature = "vise"))]
    pub(crate) fn observation(&self) -> SteeringObservation {
        SteeringObservation {
            pose_valid: self.pose_valid,
            up: self.up,
            angle_deg: self.wheel.angle_deg,
            steady_s: self.wheel.steady_s,
            correction: self.wheel.correction,
            recenter_count: self.recenter_count,
            clutched: self.was_clutched,
            input_before_smoothing: self.car_input(),
            smoothed_input: self.smoothed_car,
            wheel_weight: self.wheel.wheel_share(self.mode),
        }
    }
}

fn invert(value: f32, inverted: bool) -> f32 {
    if inverted { -value } else { value }
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn unit(vector: [f32; 3]) -> [f32; 3] {
    let length = dot(vector, vector).sqrt();
    vector.map(|component| component / length)
}

fn rotate_step(vector: [f32; 3], step: [f32; 3]) -> [f32; 3] {
    let first = cross(step, vector);
    let second = cross(step, first);
    std::array::from_fn(|i| vector[i] + first[i] + 0.5 * second[i])
}

#[cfg(all(test, not(pengvin), feature = "vise"))]
#[path = "steering_replay.rs"]
mod replay;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SteeringProfile;

    fn gravity(right_deg: f32, pitch_deg: f32) -> [f32; 3] {
        let (r, p) = (right_deg.to_radians(), pitch_deg.to_radians());
        [-r.sin() * p.cos(), r.cos() * p.cos(), -p.sin()]
    }

    #[test]
    fn wheel_curve_applies_deadzone_sensitivity_and_clamp() {
        assert_eq!(wheel_curve(1.0, 1.5, 45.0, 1.0), 0.0);
        assert_eq!(wheel_curve(-1.4, 1.5, 45.0, 1.0), 0.0);
        assert!((wheel_curve(23.25, 1.5, 45.0, 1.0) - 0.5).abs() < 1e-4);
        assert_eq!(wheel_curve(90.0, 1.5, 45.0, 1.0), 1.0);
        assert_eq!(wheel_curve(-20.0, 1.5, 45.0, 5.0), -1.0);
    }

    #[test]
    fn steering_sign_is_the_same_when_pointing_up_flat_or_down() {
        let s = wheel_settings();
        for pitch in [-105.0, -55.0, 0.0, 55.0, 90.0, 105.0] {
            for direction in [-1.0, 1.0] {
                let mut tilt = Tilt::from_settings(s);
                assert!(tilt.update_pose([0.0; 3], gravity(0.0, pitch), 0.0));
                tilt.recenter();
                for step in 1..=100 {
                    let roll = direction * 0.25 * step as f32;
                    assert!(tilt.update_pose([0.0, 0.0, -direction * 125.0], gravity(roll, pitch), 0.002));
                }
                assert!((tilt.wheel.angle_deg - direction * 25.0).abs() < 0.1, "pitch {pitch}: {}", tilt.wheel.angle_deg);
            }
        }
    }

    #[test]
    fn side_tilt_steers_with_b_while_wheel_steers_with_a() {
        for pitch in [85.0, 115.0] {
            for direction in [-1.0, 1.0] {
                let mut side = Tilt::from_settings(Settings { steering_mode: SteeringMode::SideTilt, ..Settings::default() });
                let mut auto = Tilt::from_settings(Settings { steering_mode: SteeringMode::Auto, ..Settings::default() });
                let mut wheel = Tilt::from_settings(wheel_settings());
                for tilt in [&mut side, &mut auto, &mut wheel] {
                    assert!(tilt.update_pose([0.0; 3], gravity(0.0, pitch), 0.0));
                    tilt.recenter();
                    rotate_wheel(tilt, [0.0, -100.0 * direction, 0.0], 100);
                }
                assert!((side.wheel.angle_deg - 20.0 * direction).abs() < 0.05);
                assert!((auto.wheel.angle_deg - 20.0 * direction).abs() < 0.05);
                assert!(wheel.wheel.angle_deg.abs() < 0.05);
            }
        }
    }

    #[test]
    fn auto_changes_axes_when_raised_without_changing_a_held_turn() {
        let mut tilt = Tilt::from_settings(Settings::default());
        assert!(tilt.update_pose([0.0; 3], gravity(0.0, 90.0), 0.0));
        tilt.recenter();
        rotate_wheel(&mut tilt, [0.0, -100.0, 0.0], 100);
        assert!((tilt.wheel.angle_deg - 20.0).abs() < 0.05);

        let mut previous = 0.0;
        let mut blended = false;
        for _ in 0..300 {
            rotate_wheel(&mut tilt, [-150.0, 0.0, 0.0], 1);
            assert!((tilt.wheel.angle_deg - 20.0).abs() < 0.05);
            let weight = tilt.wheel.auto_wheel;
            assert!(weight >= previous && weight - previous < 0.02);
            blended |= (0.25..0.75).contains(&weight);
            previous = weight;
        }
        rotate_wheel(&mut tilt, [0.0; 3], 350);
        assert!(blended && tilt.wheel.auto_wheel > 0.99);
        rotate_wheel(&mut tilt, [0.0, 0.0, -100.0], 50);
        assert!((tilt.wheel.angle_deg - 30.0).abs() < 0.1);
    }

    #[test]
    fn observable_neutral_recovers_a_saturated_offset_in_both_directions() {
        for (mode, pitch) in [(SteeringMode::Wheel, 0.0), (SteeringMode::SideTilt, 90.0), (SteeringMode::Auto, 25.0)] {
            for drift in [-115.0, -55.0, 55.0, 115.0] {
                let mut tilt = Tilt::from_settings(Settings { steering_mode: mode, ..Settings::default() });
                let up = gravity(0.0, pitch);
                assert!(tilt.update_pose([0.0; 3], up, 0.0));
                tilt.recenter();
                tilt.wheel.angle_deg = drift;
                let mut previous = drift;
                for _ in 0..1_350 {
                    assert!(tilt.update_pose([0.0; 3], up, 0.002));
                    let angle = tilt.wheel.angle_deg;
                    assert!((angle - previous).abs() <= 0.201, "recovery must ramp");
                    assert!(angle.abs() <= previous.abs() + 0.001);
                    previous = angle;
                }
                assert!(tilt.wheel.angle_deg.abs() < 1.0, "residual in {mode:?}: {previous}");
            }
        }
    }

    #[test]
    fn a_held_side_tilt_is_preserved_when_its_axis_is_aligned_with_gravity() {
        for (mode, pitch) in [(SteeringMode::SideTilt, 0.0), (SteeringMode::Auto, 180.0)] {
            let mut tilt = Tilt::from_settings(Settings { steering_mode: mode, ..Settings::default() });
            let up = gravity(0.0, pitch);
            assert!(tilt.update_pose([0.0; 3], up, 0.0));
            tilt.recenter();
            rotate_wheel(&mut tilt, [0.0, -135.0, 0.0], 200);
            let held = tilt.wheel.angle_deg;
            for _ in 0..600 {
                assert!(tilt.update_pose([0.0; 3], up, 0.002));
            }
            assert!((held - 54.0).abs() < 0.1);
            assert!((tilt.wheel.angle_deg - held).abs() < 0.05);
        }
    }

    #[test]
    fn requesting_steering_only_suppresses_aim_with_a_fresh_motion_source() {
        let _context = VEHICLE_CONTEXT_TEST_LOCK.lock().unwrap();
        let now = Instant::now();
        update_vehicle(Some(VehicleMode::Car), false, now);
        assert!(is_live());
        assert!(!has_control_sample());
        let mut tilt = Tilt::from_settings(Settings { steering: true, ..Settings::default() });
        let report = |tilt: &mut Tilt, at| {
            tilt.update(7098, [0.0; 3], gravity(0.0, 0.0), 0.002, &TouchPackets::default(), false, at);
        };
        report(&mut tilt, now - Duration::from_secs(1));
        assert!(!has_control_sample());
        report(&mut tilt, now);
        assert!(has_control_sample());
        set_aim_priority(true);
        assert!(!is_live());
        report(&mut tilt, now);
        assert!(!has_control_sample());
        set_aim_priority(false);
        assert!(is_live());
        assert!(!has_control_sample());
        report(&mut tilt, now);
        assert!(has_control_sample());
        assert_eq!(current_value(), 0.0);
        forget(7098);
        assert!(!has_control_sample());
        update_vehicle(None, false, now);
    }

    #[test]
    fn a_hid_gap_discards_duplicates_and_reacquires_on_fresh_input() {
        let _context = VEHICLE_CONTEXT_TEST_LOCK.lock().unwrap();
        let mut tilt = upright_wheel();
        let start = Instant::now();
        let contact = TouchPackets::default();
        tilt.update(734, [0.0; 3], gravity(0.0, 0.0), 0.001, &contact, false, start);
        let recenter_count = tilt.recenter_count;
        tilt.wheel.angle_deg = 57.0;
        let late = start + Duration::from_millis(220);
        tilt.update(734, [0.0; 3], gravity(0.0, 0.0), 0.0, &contact, false, late);
        assert_eq!(tilt.last_fresh_report, Some(start));
        let fresh = gravity(3.0, 10.0);
        tilt.update(734, [0.0; 3], fresh, 0.001, &contact, false, late);
        let expected = (-unit(fresh)[0]).asin().to_degrees();
        assert!((tilt.wheel.angle_deg - expected).abs() < 0.05);
        assert_eq!(tilt.recenter_count, recenter_count);
        assert!(tilt.neutral_right.is_some());
        assert_eq!(tilt.last_fresh_report, Some(late));
        forget(734);
    }

    #[test]
    fn a_25_degree_turn_survives_a_hid_gap_and_returns_to_zero_when_levelled() {
        let _context = VEHICLE_CONTEXT_TEST_LOCK.lock().unwrap();
        let contact = TouchPackets::default();
        for (id, settings, start_up, turn_rate) in [
            (735, Settings { steering: true, ..Settings::default() }, gravity(0.0, 90.0), [0.0, -100.0, 0.0]),
            (736, wheel_settings(), gravity(0.0, 0.0), [0.0, 0.0, -100.0]),
        ] {
            let mut tilt = Tilt::from_settings(settings);
            let mut now = Instant::now();
            let mut up = start_up;
            tilt.update(id, [0.0; 3], up, 0.002, &contact, false, now);
            drive_update(&mut tilt, id, turn_rate, &mut up, 125, &mut now);
            drive_update(&mut tilt, id, [0.0; 3], &mut up, 100, &mut now);
            let pre_output = tilt.smoothed_car;
            let recenter_count = tilt.recenter_count;
            assert!(tilt.wheel.steady_s > 0.1);
            assert!(tilt.wheel.previous_center.is_some());

            now += Duration::from_millis(150);
            tilt.update(id, [0.0; 3], up, 0.002, &contact, false, now);
            assert!(tilt.pose_valid);
            assert!(!tilt.reacquire_pending);
            assert!((tilt.wheel.angle_deg - 25.0).abs() < 0.05);
            assert!((tilt.smoothed_car - pre_output).abs() < 0.05);
            assert_eq!(tilt.wheel.steady_s, 0.0);
            assert_eq!(tilt.wheel.center_s, 0.0);
            assert_eq!(tilt.wheel.large_center_s, 0.0);
            assert!(tilt.wheel.previous_center.is_none());
            assert_eq!(tilt.recenter_count, recenter_count);
            assert!(tilt.neutral_right.is_some());

            drive_update(&mut tilt, id, turn_rate.map(|rate| -rate), &mut up, 125, &mut now);
            drive_update(&mut tilt, id, [0.0; 3], &mut up, 100, &mut now);
            assert!(tilt.wheel.angle_deg.abs() < 0.05);
            assert!(tilt.smoothed_car.abs() < 0.05);
            forget(id);
        }
    }

    #[test]
    fn moving_the_controller_during_a_hid_gap_reacquires_the_new_angle() {
        let _context = VEHICLE_CONTEXT_TEST_LOCK.lock().unwrap();
        // Compare to the linear wheel curve, independent of the selected factory preset.
        let mut tilt = Tilt::from_settings(Settings {
            steering: true, steering_profile: SteeringProfile::Custom, ..Settings::default()
        });
        let mut now = Instant::now();
        let mut up = gravity(0.0, 90.0);
        let contact = TouchPackets::default();
        tilt.update(737, [0.0; 3], up, 0.002, &contact, false, now);
        drive_update(&mut tilt, 737, [0.0, -100.0, 0.0], &mut up, 125, &mut now);
        drive_update(&mut tilt, 737, [0.0; 3], &mut up, 100, &mut now);
        assert!(tilt.wheel.auto_wheel < 0.01);
        let recenter_count = tilt.recenter_count;
        assert!(tilt.smoothed_car > 0.4);

        now += Duration::from_millis(150);
        // Unsteady reading right after the gap must wait without emitting output.
        tilt.update(737, [0.0; 3], [0.0, 2.0, 0.0], 0.002, &contact, false, now);
        assert!(!tilt.pose_valid);
        assert!(tilt.reacquire_pending);
        assert!(tilt.up.is_none());

        let moved = gravity(-20.0, 0.0);
        let expected_car = wheel_curve(-20.0, tilt.deadzone_deg, tilt.lock_deg, tilt.sensitivity);
        now += Duration::from_millis(2);
        tilt.update(737, [300.0; 3], moved, 0.002, &contact, false, now);
        assert!(tilt.pose_valid);
        assert!(!tilt.reacquire_pending);
        assert!((tilt.wheel.angle_deg + 20.0).abs() < 0.05);
        assert!((tilt.smoothed_car - expected_car).abs() < 1e-4);
        assert!(tilt.wheel.auto_wheel > 0.99);
        assert_eq!(tilt.recenter_count, recenter_count);
        forget(737);
    }

    #[test]
    fn a_recenter_gen_change_during_a_hid_gap_still_recenters() {
        let _context = VEHICLE_CONTEXT_TEST_LOCK.lock().unwrap();
        let mut tilt = upright_wheel();
        let start = Instant::now();
        let contact = TouchPackets::default();
        tilt.update(738, [0.0; 3], gravity(0.0, 0.0), 0.002, &contact, false, start);
        let recenter_count = tilt.recenter_count;
        // Simulate a RECENTER_GEN increment without mutating the shared static.
        tilt.seen_gen = tilt.seen_gen.wrapping_sub(1);
        let tilted = gravity(25.0, 0.0);
        tilt.update(738, [0.0; 3], tilted, 0.002, &contact, false, start + Duration::from_millis(150));
        assert!(tilt.pose_valid);
        assert!(!tilt.reacquire_pending);
        assert_eq!(tilt.wheel.angle_deg, 0.0);
        assert_eq!(tilt.smoothed_car, 0.0);
        assert_eq!(tilt.recenter_count, recenter_count + 1);
        assert!((tilt.wheel.neutral_lateral.unwrap() - tilted[0]).abs() < 1e-5);
        forget(738);
    }

    #[test]
    fn a_dt_over_point_one_keeps_the_steering_center() {
        let _context = VEHICLE_CONTEXT_TEST_LOCK.lock().unwrap();
        let mut tilt = upright_wheel();
        let mut now = Instant::now();
        let mut up = gravity(0.0, 0.0);
        let contact = TouchPackets::default();
        tilt.update(739, [0.0; 3], up, 0.002, &contact, false, now);
        drive_update(&mut tilt, 739, [0.0, 0.0, -100.0], &mut up, 125, &mut now);
        drive_update(&mut tilt, 739, [0.0; 3], &mut up, 100, &mut now);
        let pre_output = tilt.smoothed_car;
        let recenter_count = tilt.recenter_count;
        let neutral_right = tilt.neutral_right;
        let neutral_top = tilt.neutral_top;
        assert!(tilt.wheel.gravity.is_some());

        now += Duration::from_millis(110);
        tilt.update(739, [500.0; 3], up, 0.11, &contact, false, now);
        assert!(!tilt.pose_valid);
        assert!(tilt.reacquire_pending);
        assert!(tilt.up.is_none());
        assert_eq!(tilt.neutral_right, neutral_right);
        assert_eq!(tilt.neutral_top, neutral_top);

        now += Duration::from_millis(2);
        tilt.update(739, [0.0; 3], up, 0.002, &contact, false, now);
        assert!(tilt.pose_valid);
        assert!(!tilt.reacquire_pending);
        assert!((tilt.wheel.angle_deg - 25.0).abs() < 0.05);
        assert!((tilt.smoothed_car - pre_output).abs() < 0.05);
        assert_eq!(tilt.recenter_count, recenter_count);
        assert_eq!(tilt.neutral_right, neutral_right);
        assert!(tilt.wheel.gravity.is_some());
        forget(739);
    }

    fn drive_update(tilt: &mut Tilt, id: u64, rate: [f32; 3], up: &mut [f32; 3], samples: usize, now: &mut Instant) {
        let contact = TouchPackets::default();
        let dt = 0.002;
        let step = rate.map(|rate| -rate.to_radians() * dt);
        for _ in 0..samples {
            *up = unit(rotate_step(*up, step));
            *now += Duration::from_millis(2);
            tilt.update(id, rate, *up, dt, &contact, false, *now);
            assert!(tilt.pose_valid);
        }
    }

    #[test]
    fn a_missing_lateral_seat_mutes_output_and_preserves_center_for_less_than_500_ms() {
        let _context = VEHICLE_CONTEXT_TEST_LOCK.lock().unwrap();
        let id = 742;
        let contact = TouchPackets::default();
        for mode in [VehicleMode::Motorcycle, VehicleMode::Quad, VehicleMode::Bicycle, VehicleMode::Boat, VehicleMode::Watercraft] {
            for car_enabled in [false, true] {
                for gap_ms in [20, 499, 500] {
                    let mut now = Instant::now();
                    update_context(false, false, false, now);
                    let mut settings = Settings {
                        steering: car_enabled, steering_mode: SteeringMode::SideTilt,
                        quad: None, bicycle: None, watercraft: None, ..Settings::default()
                    };
                    settings.motorcycle.enabled = true;
                    settings.motorcycle.mode = SteeringMode::Wheel;
                    settings.motorcycle.profile = SteeringProfile::Custom;
                    settings.motorcycle.tuning_mut().smoothing_ms = 0.0;
                    settings.motorcycle.tuning_mut().lock_deg = 45.0;
                    settings.boat = settings.motorcycle;
                    let mut tilt = Tilt::from_settings(settings);
                    let mut up = gravity(0.0, 0.0);
                    update_vehicle(Some(mode), false, now);
                    drive_update(&mut tilt, id, [0.0; 3], &mut up, 1, &mut now);
                    drive_update(&mut tilt, id, [0.0, 0.0, -100.0], &mut up, 100, &mut now);
                    let before = tilt.smoothed_car;
                    let count = tilt.recenter_count;
                    assert!(before > 0.4 && has_control_sample());

                    update_vehicle(None, false, now);
                    assert!(!has_control_sample());
                    for ms in (1..gap_ms).step_by(2) {
                        tilt.update(id, [0.0; 3], up, 0.002, &contact, false, now + Duration::from_millis(ms));
                        assert_eq!(tilt.mode, SteeringMode::Wheel);
                        assert!(!has_control_sample());
                    }
                    now += Duration::from_millis(gap_ms);
                    update_vehicle(Some(mode), false, now);
                    tilt.update(id, [0.0; 3], up, 0.002, &contact, false, now);
                    if gap_ms == 500 {
                        assert_eq!(tilt.recenter_count, count + 1);
                        assert_eq!(tilt.smoothed_car, 0.0);
                    } else {
                        assert_eq!(tilt.recenter_count, count);
                        assert!((tilt.smoothed_car - before).abs() < 0.001);
                        drive_update(&mut tilt, id, [0.0, 0.0, 100.0], &mut up, 100, &mut now);
                        assert!(tilt.smoothed_car.abs() < 0.001);
                    }
                    forget(id);
                    update_context(false, false, false, now);
                }
            }
        }
    }

    #[test]
    fn brief_seat_loss_still_centers_on_a_new_category_or_flight_entry() {
        let _context = VEHICLE_CONTEXT_TEST_LOCK.lock().unwrap();
        let id = 743;
        for (previous, next) in [
            (VehicleMode::Motorcycle, VehicleMode::Boat),
            (VehicleMode::Motorcycle, VehicleMode::Plane),
            (VehicleMode::Plane, VehicleMode::Plane),
        ] {
            let mut now = Instant::now();
            update_context(false, false, false, now);
            let mut settings = wheel_settings();
            settings.motorcycle.enabled = true;
            settings.motorcycle.mode = SteeringMode::Wheel;
            settings.boat = settings.motorcycle;
            settings.plane.enabled = true;
            let mut tilt = Tilt::from_settings(settings);
            let mut up = gravity(0.0, 0.0);
            update_vehicle(Some(previous), false, now);
            drive_update(&mut tilt, id, [0.0; 3], &mut up, 1, &mut now);
            drive_update(&mut tilt, id, [60.0, 0.0, -100.0], &mut up, 100, &mut now);
            assert!(tilt.smoothed_car > 0.2);
            let count = tilt.recenter_count;

            update_vehicle(None, false, now);
            drive_update(&mut tilt, id, [0.0; 3], &mut up, 10, &mut now);
            update_vehicle(Some(next), false, now);
            drive_update(&mut tilt, id, [0.0; 3], &mut up, 1, &mut now);
            assert_eq!(tilt.recenter_count, count + 1);
            assert_eq!(tilt.smoothed_car, 0.0);
            assert_eq!(tilt.plane_inputs(), [0.0; 2]);
            forget(id);
            update_context(false, false, false, now);
        }
    }

    #[test]
    fn steering_keeps_one_pad_until_it_expires_or_disconnects() {
        let _context = VEHICLE_CONTEXT_TEST_LOCK.lock().unwrap();
        let (first, second) = (744, 745);
        let mut settings = wheel_settings();
        settings.steering_profile = SteeringProfile::Custom;
        settings.steering_tuning_mut().smoothing_ms = 0.0;
        let mut now = Instant::now();
        update_context(false, false, false, now);
        update_vehicle(Some(VehicleMode::Car), false, now);
        let mut turn = Tilt::from_settings(settings);
        let mut idle = Tilt::from_settings(settings);
        let mut up = gravity(0.0, 0.0);
        let level = up;
        let contact = TouchPackets::default();
        drive_update(&mut turn, first, [0.0; 3], &mut up, 1, &mut now);
        drive_update(&mut turn, first, [0.0, 0.0, -100.0], &mut up, 100, &mut now);
        let turning = current_value();
        assert!(turning > 0.4);
        for _ in 0..10 {
            now += Duration::from_millis(1);
            idle.update(second, [0.0; 3], level, 0.002, &contact, false, now);
            assert!((current_value() - turning).abs() < 0.001);
            drive_update(&mut turn, first, [0.0; 3], &mut up, 1, &mut now);
        }

        let generation = RECENTER_GEN.load(Ordering::Acquire);
        let selected = |at| PADS.lock().unwrap().select(VehicleMode::Car, generation, at).map(|p| p.id);
        let expires = now + CAR_REPORT_GAP;
        turn.update(first, [0.0; 3], up, 0.11, &contact, false, now + Duration::from_millis(1));
        idle.update(second, [0.0; 3], level, 0.002, &contact, false, expires - Duration::from_millis(1));
        assert_eq!(selected(expires - Duration::from_millis(1)), None);
        assert_eq!(selected(expires), Some(second));

        turn.update(first, [0.0; 3], up, 0.002, &contact, false, expires);
        assert_eq!(selected(expires), Some(second));
        forget(second);
        assert_eq!(selected(expires), Some(first));
        forget(first);
        update_context(false, false, false, expires);
    }

    #[test]
    fn a_blocked_seat_waits_for_the_clutch_release_and_a_valid_pose() {
        use crate::input::{self, LB, RB};
        use crate::touchpad::{TouchFrame, TouchPoint};

        let _context = VEHICLE_CONTEXT_TEST_LOCK.lock().unwrap();
        let id = 746;
        let no_touch = TouchPackets::default();
        let down = TouchPackets::one(TouchFrame {
            width: 1920, points: [Some(TouchPoint { id: 1, x: 120, y: 200 }), None],
        });
        let up_touch = TouchPackets::one(TouchFrame { width: 1920, points: [None; 2] });
        let publish_buttons = |buttons| {
            #[cfg(not(pengvin))]
            input::publish_buttons(input::Source::Hid, id, buttons, 0, crate::remap::bindings::Layout::DualSense);
            #[cfg(pengvin)]
            input::publish(input::Source::Hid, id, buttons);
        };
        for mode in [VehicleMode::Car, VehicleMode::Plane] {
            // None releases touch. In the shoulder cases the other button stays held.
            for remaining_shoulder in [None, Some(LB), Some(RB)] {
                for release_during_block in [false, true] {
                    let mut settings = wheel_settings();
                    settings.steering_touch_gate = TouchGate::PauseWhileTouched;
                    settings.steering_recenter_gesture = RecenterGesture::Off;
                    settings.shoulder_clutch = remaining_shoulder.is_some();
                    settings.plane.enabled = true;
                    settings.plane.touch_gate = TouchGate::PauseWhileTouched;
                    settings.plane.recenter_gesture = RecenterGesture::Off;
                    let mut tilt = Tilt::from_settings(settings);
                    let mut now = Instant::now();
                    let mut up = gravity(0.0, 0.0);
                    update_context(false, false, false, now);
                    update_vehicle(Some(mode), false, now);
                    drive_update(&mut tilt, id, [0.0; 3], &mut up, 1, &mut now);
                    drive_update(&mut tilt, id, [60.0, 0.0, -100.0], &mut up, 100, &mut now);
                    let count = tilt.recenter_count;
                    assert!(tilt.smoothed_car > 0.2);

                    let (held, release) = if remaining_shoulder.is_some() {
                        publish_buttons(LB | RB);
                        (&no_touch, &no_touch)
                    } else {
                        (&down, &up_touch)
                    };
                    tilt.update(id, [0.0; 3], up, 0.0, held, false, now);
                    update_vehicle(Some(mode), true, now);
                    for _ in 0..10 {
                        now += Duration::from_millis(2);
                        tilt.update(id, [0.0; 3], up, 0.002, held, false, now);
                        assert_eq!(tilt.recenter_count, count);
                    }
                    if !release_during_block {
                        update_vehicle(Some(mode), false, now);
                        tilt.update(id, [0.0; 3], up, 0.002, held, false, now);
                        assert_eq!(tilt.recenter_count, count);
                        assert_eq!(tilt.smoothed_car, 0.0);
                    }

                    // Set a different neutral grip before releasing the clutch.
                    drive_update(&mut tilt, id, [-30.0, 0.0, 50.0], &mut up, 100, &mut now);
                    assert_eq!(tilt.recenter_count, count);
                    if let Some(buttons) = remaining_shoulder {
                        publish_buttons(buttons);
                    }
                    now += Duration::from_millis(2);
                    tilt.update(id, [0.0; 3], up, 0.0, release, false, now);
                    tilt.update(id, [0.0; 3], up, 0.11, release, false, now);
                    assert_eq!(tilt.recenter_count, count);
                    now += Duration::from_millis(2);
                    tilt.update(id, [0.0; 3], up, 0.002, release, false, now);
                    assert_eq!(tilt.recenter_count, count + 1);
                    update_vehicle(Some(mode), false, now);
                    drive_update(&mut tilt, id, [0.0; 3], &mut up, 1, &mut now);
                    assert_eq!(tilt.recenter_count, count + 1);
                    assert_eq!(tilt.smoothed_car, 0.0);
                    assert!(tilt.plane_inputs().iter().all(|axis| axis.abs() < 0.001));
                    input::forget(input::Source::Hid, id);
                    forget(id);
                    update_context(false, false, false, now);
                }
            }
        }
    }

    #[test]
    fn pitching_the_grip_leaves_steering_unchanged() {
        let mut tilt = Tilt::from_settings(wheel_settings());
        assert!(tilt.update_pose([0.0; 3], gravity(0.0, -70.0), 0.0));
        tilt.recenter();
        for step in 1..=100 {
            assert!(tilt.update_pose([125.0, 0.0, 0.0], gravity(0.0, -70.0 + 0.25 * step as f32), 0.002));
        }
        assert!(tilt.wheel.angle_deg.abs() < 0.01);
        for step in 1..=100 {
            assert!(tilt.update_pose([0.0, 0.0, -125.0], gravity(0.25 * step as f32, -45.0), 0.002));
        }
        let (sin, cos) = 25.0_f32.to_radians().sin_cos();
        for step in 1..=560 {
            assert!(tilt.update_pose([125.0 * cos, 125.0 * sin, 0.0], gravity(25.0, -45.0 + 0.25 * step as f32), 0.002));
        }
        assert!((tilt.wheel.angle_deg - 25.0).abs() < 0.1);
        tilt.recenter();
        assert_eq!(tilt.wheel.angle_deg, 0.0);
    }

    #[test]
    fn a_quick_pitch_around_the_controller_axis_keeps_an_existing_turn() {
        let mut tilt = upright_wheel();
        rotate_wheel(&mut tilt, [0.0, 0.0, -250.0], 50);
        let dt = 0.002;
        for _ in 0..50 {
            rotate_wheel(&mut tilt, [650.0, 0.0, 0.0], 1);
            assert!((tilt.wheel.angle_deg - 25.0).abs() < 0.02, "steering was {}", tilt.wheel.angle_deg);
        }
        let up = tilt.up.unwrap();
        assert!(tilt.update_pose([0.0; 3], up, dt));
        rotate_wheel(&mut tilt, [0.0, 0.0, -80.0], 20);
        assert!((tilt.wheel.angle_deg - 28.2).abs() < 0.02);
    }

    fn wheel_settings() -> Settings {
        Settings { steering: true, steering_mode: SteeringMode::Wheel, ..Settings::default() }
    }

    fn upright_wheel() -> Tilt {
        let mut tilt = Tilt::from_settings(wheel_settings());
        assert!(tilt.update_pose([0.0; 3], gravity(0.0, 0.0), 0.0));
        tilt.recenter();
        tilt
    }

    fn rotate_wheel(tilt: &mut Tilt, rate: [f32; 3], samples: usize) {
        let dt = 0.002;
        let step = rate.map(|rate| -rate.to_radians() * dt);
        let mut up = tilt.up.unwrap();
        for _ in 0..samples {
            up = unit(rotate_step(up, step));
            assert!(tilt.update_pose(rate, up, dt));
        }
    }

    #[test]
    fn upright_wheel_ignores_a_swivel_followed_by_a_lift() {
        let mut tilt = upright_wheel();
        rotate_wheel(&mut tilt, [0.0, -100.0, 0.0], 150);
        rotate_wheel(&mut tilt, [-100.0, 0.0, 0.0], 150);
        assert!(tilt.wheel.angle_deg.abs() < 0.05);
        rotate_wheel(&mut tilt, [0.0, 0.0, -100.0], 100);
        assert!((tilt.wheel.angle_deg - 20.0).abs() < 0.05);
    }

    #[test]
    fn steady_gravity_removes_drift_without_recentering_a_held_turn() {
        for expected in [0.0, 23.0, -23.0] {
            let mut tilt = upright_wheel();
            rotate_wheel(&mut tilt, [0.0, 0.0, -expected * 5.0], 100);
            tilt.wheel.angle_deg += 9.0;
            let up = tilt.up.unwrap();
            // A translation cannot be trusted as the new static reference.
            for _ in 0..200 {
                assert!(tilt.update_pose([0.0; 3], up.map(|v| v * 1.3), 0.002));
            }
            assert!((tilt.wheel.angle_deg - expected - 9.0).abs() < 0.05);
            for _ in 0..1000 {
                assert!(tilt.update_pose([0.0; 3], up, 0.002));
            }
            assert!((tilt.wheel.angle_deg - expected).abs() < 0.06);
        }
    }

    #[test]
    fn a_straight_upright_wheel_recenters_even_if_the_grip_pitch_changed() {
        let mut tilt = upright_wheel();
        rotate_wheel(&mut tilt, [100.0, 0.0, 0.0], 125);
        tilt.wheel.angle_deg = 8.0;
        for _ in 0..750 {
            assert!(tilt.update_pose([0.0; 3], gravity(0.0, 25.0), 0.002));
        }
        assert!(tilt.wheel.angle_deg.abs() < 0.4);
    }

    #[test]
    fn drift_correction_at_a_new_pitch_keeps_a_small_intentional_turn() {
        let mut tilt = upright_wheel();
        rotate_wheel(&mut tilt, [100.0, 0.0, 0.0], 125);
        rotate_wheel(&mut tilt, [0.0, 0.0, -50.0], 50);
        tilt.wheel.angle_deg += 6.0;
        for _ in 0..750 {
            assert!(tilt.update_pose([0.0; 3], gravity(5.0, 25.0), 0.002));
        }
        assert!((tilt.wheel.angle_deg - 5.0).abs() < 0.4);
    }

    #[test]
    fn returning_from_a_flat_grip_does_not_calibrate_in_steering_drift() {
        let mut tilt = Tilt::from_settings(wheel_settings());
        assert!(tilt.update_pose([0.0; 3], gravity(0.0, 90.0), 0.0));
        tilt.recenter();
        rotate_wheel(&mut tilt, [-100.0, 0.0, 0.0], 450);
        tilt.wheel.angle_deg = -8.0;
        for _ in 0..750 {
            assert!(tilt.update_pose([0.0; 3], gravity(0.0, 0.0), 0.002));
        }
        assert!(tilt.wheel.angle_deg.abs() < 0.4);
    }

    #[test]
    fn pitch_motion_allows_drift_recovery_after_raising_a_flat_grip() {
        let mut tilt = Tilt::from_settings(wheel_settings());
        assert!(tilt.update_pose([0.0; 3], gravity(0.0, 65.0), 0.0));
        tilt.recenter();
        rotate_wheel(&mut tilt, [-100.0, 0.0, 0.0], 200);
        tilt.wheel.angle_deg = 22.0;
        rotate_wheel(&mut tilt, [-35.0, 0.0, 0.0], 220);
        assert!(tilt.wheel.angle_deg.abs() < 4.0, "residual {}", tilt.wheel.angle_deg);
        assert_eq!(tilt.wheel.steady_s, 0.0, "pitch never stopped");
    }

    #[test]
    fn combined_pitch_and_side_tilt_do_not_steer_a_flat_controller() {
        for side in [-1.0, 1.0] {
            let mut tilt = Tilt::from_settings(wheel_settings());
            assert!(tilt.update_pose([0.0; 3], gravity(0.0, 87.0), 0.0));
            tilt.recenter();
            rotate_wheel(&mut tilt, [0.0, 200.0 * side, 4.0 * side], 60);
            rotate_wheel(&mut tilt, [180.0, 0.0, 0.0], 38);
            assert!(tilt.wheel.angle_deg.abs() < 0.2, "swing leaked into steering");
            let angle = tilt.wheel.angle_deg;
            rotate_wheel(&mut tilt, [0.0, 0.0, -180.0 * side], 40);
            assert!((tilt.wheel.angle_deg - angle - 14.4 * side).abs() < 0.05);
        }
    }

    #[test]
    fn switching_between_motorcycle_and_car_uses_their_own_controls() {
        let mut settings = Settings { steering: true, steering_mode: SteeringMode::Wheel, ..Settings::default() };
        settings.motorcycle.enabled = true;
        settings.motorcycle.mode = SteeringMode::SideTilt;
        settings.motorcycle.invert = true;
        settings.motorcycle.touch_gate = TouchGate::PauseWhileTouched;
        settings.motorcycle.tuning_mut().lock_deg = 28.0;
        let mut tilt = Tilt::from_settings(settings);
        tilt.select_seat(Some(VehicleMode::Motorcycle));
        assert_eq!(tilt.mode, SteeringMode::SideTilt);
        assert_eq!(tilt.lock_deg, 28.0);
        assert_eq!(tilt.touch_gate, TouchGate::PauseWhileTouched);
        assert!(tilt.inverted);
        tilt.select_seat(Some(VehicleMode::Car));
        assert_eq!(tilt.mode, SteeringMode::Wheel);
        assert_eq!(tilt.lock_deg, settings.steering_tuning().lock_deg);
        assert!(!tilt.inverted);
    }

    #[cfg(all(not(pengvin), feature = "vise"))]
    #[test]
    fn flight_duplicates_expire_and_the_first_steady_report_centers_both_axes() {
        let _context = VEHICLE_CONTEXT_TEST_LOCK.lock().unwrap();
        let contact = TouchPackets::default();
        let flight = PlaneSettings { enabled: true, touch_gate: TouchGate::PauseWhileTouched, ..PlaneSettings::default() };
        for mode in [VehicleMode::Plane, VehicleMode::Helicopter] {
            let mut tilt = Tilt::from_settings(Settings { plane: flight, helicopter: flight, ..Settings::default() });
            let id = 740;
            let mut now = Instant::now() - Duration::from_secs(2);
            update_vehicle(Some(mode), false, now);
            let mut up = gravity(0.0, 20.0);
            tilt.update(id, [0.0; 3], up, 0.002, &contact, false, now);
            drive_update(&mut tilt, id, [60.0, 0.0, -100.0], &mut up, 100, &mut now);
            assert!(tilt.plane_inputs().iter().all(|axis| axis.abs() > 0.1));
            let last = tilt.last_fresh_report;
            now = Instant::now();
            assert!(current_flight_sample(mode).is_none());
            tilt.update(id, [0.0; 3], up, 0.0, &contact, false, now);
            assert!(current_flight_sample(mode).is_none());
            assert_eq!(tilt.last_fresh_report, last);

            tilt.update(id, [0.0; 3], [0.0; 3], 0.002, &contact, false, now);
            assert!(current_flight_sample(mode).is_none());
            tilt.update(id, [0.0; 3], up, 0.002, &contact, false, now);
            assert_eq!(current_flight_sample(mode).unwrap().plane, [0.0; 2]);

            drive_update(&mut tilt, id, [60.0, 0.0, -100.0], &mut up, 100, &mut now);
            tilt.update(id, [0.0; 3], up, 0.11, &contact, false, now);
            assert!(current_flight_sample(mode).is_none());
            tilt.update(id, [0.0; 3], up, 0.002, &contact, false, now);
            assert_eq!(current_flight_sample(mode).unwrap().plane, [0.0; 2]);

            drive_update(&mut tilt, id, [60.0, 0.0, -100.0], &mut up, 100, &mut now);
            let fresh = current_flight_sample(mode).unwrap();
            assert!(fresh.plane.iter().all(|axis| axis.abs() > 0.1));
            let touched = TouchPackets::one(crate::touchpad::TouchFrame {
                width: 1920, points: [Some(crate::touchpad::TouchPoint { id: 1, x: 100, y: 100 }), None],
            });
            tilt.update(id, [0.0; 3], up, 0.0, &touched, false, now + Duration::from_millis(1));
            let clutched = current_flight_sample(mode).unwrap();
            assert!(clutched.clutched);
            assert_eq!(clutched.plane, [0.0; 2]);
            assert_eq!(clutched.at, fresh.at);
            forget(id);
            update_vehicle(None, false, now);
        }
    }

    #[test]
    fn touchpad_release_without_sensor_time_recenters_on_the_next_measurement() {
        use crate::touchpad::{TouchFrame, TouchPoint};
        let _context = VEHICLE_CONTEXT_TEST_LOCK.lock().unwrap();
        let mut tilt = Tilt::from_settings(Settings {
            steering_recenter_gesture: RecenterGesture::TwoFingerTap, ..wheel_settings()
        });
        let id = 741;
        let mut now = Instant::now();
        let mut up = gravity(0.0, 0.0);
        let contact = TouchPackets::default();
        update_vehicle(Some(VehicleMode::Car), false, now);
        tilt.update(id, [0.0; 3], up, 0.002, &contact, false, now);
        drive_update(&mut tilt, id, [0.0, 0.0, -100.0], &mut up, 100, &mut now);
        let count = tilt.recenter_count;
        let finger = |id, x| Some(TouchPoint { id, x, y: 100 });
        let down = TouchPackets::one(TouchFrame { width: 1920, points: [finger(1, 120), finger(2, 600)] });
        let up_touch = TouchPackets::one(TouchFrame { width: 1920, points: [None; 2] });
        tilt.update(id, [0.0; 3], up, 0.0, &down, false, now + Duration::from_millis(2));
        tilt.update(id, [0.0; 3], up, 0.0, &up_touch, false, now + Duration::from_millis(20));
        assert_eq!(tilt.last_fresh_report, Some(now));
        assert_eq!(tilt.recenter_count, count);
        tilt.update(id, [0.0; 3], up, 0.002, &up_touch, false, now + Duration::from_millis(22));
        assert_eq!(tilt.recenter_count, count + 1);
        assert_eq!(tilt.smoothed_car, 0.0);
        forget(id);
        update_vehicle(None, false, now);
    }

    #[test]
    fn plane_pitch_and_roll_center_on_the_grip_and_have_independent_outputs() {
        let plane = PlaneSettings { enabled: true, invert_pitch: true, ..PlaneSettings::default() };
        let mut tilt = Tilt::from_settings(Settings { plane, ..Settings::default() });
        assert!(tilt.update_pose([0.0; 3], gravity(0.0, -35.0), 0.0));
        tilt.recenter();
        assert_eq!(tilt.plane_inputs(), [0.0; 2]);
        for step in 1..=100 {
            assert!(tilt.update_pose([50.0, 0.0, 0.0], gravity(0.0, -35.0 + 0.1 * step as f32), 0.002));
        }
        assert_eq!(tilt.plane_inputs()[0], 0.0);
        assert!((tilt.plane_inputs()[1] + 8.0 / 23.0).abs() < 0.002);
        for step in 1..=100 {
            assert!(tilt.update_pose([0.0, 0.0, -75.0], gravity(0.15 * step as f32, -25.0), 0.002));
        }
        let [roll, pitch] = tilt.plane_inputs();
        assert!((roll - 13.0 / 33.0).abs() < 0.002);
        assert!((pitch + 8.0 / 23.0).abs() < 0.002);
        tilt.recenter();
        assert_eq!(tilt.plane_inputs(), [0.0; 2]);
    }
}
