// SPDX-License-Identifier: GPL-3.0-or-later
//! Gravity-based gyro steering wheel (ported from `joisful/vodka-dualsense`).
//! Tracks the direction of the neutral grip with gyro and gravity. Turning
//! about the controller face steers while pitching about the neutral grip
//! leaves the steering angle unchanged.
//! Recenters automatically when entering a driving seat and on a two-finger
//! touchpad tap.

use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::config::{PlaneSettings, Settings};
use crate::touchpad::{TouchPackets, TwoFingerTap};

const SETTLE_S: f32 = 0.4;
const STALE: Duration = Duration::from_millis(250);
const OUT_RESET: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum VehicleMode {
    Car = 1,
    Plane = 2,
}

static ACTIVE_MODE: AtomicU8 = AtomicU8::new(0);
static RECENTER_GEN: AtomicU32 = AtomicU32::new(0);
static LAST_SEAT_MODE: AtomicU8 = AtomicU8::new(0);
static LEFT_SEAT: LazyLock<Mutex<Option<(u8, Instant)>>> = LazyLock::new(Mutex::default);
static PADS: LazyLock<Mutex<Vec<Sample>>> = LazyLock::new(Mutex::default);

struct Sample {
    id: u64,
    generation: u32,
    car: f32,
    plane: [f32; 2],
    at: Instant,
}

/// Whether steering is actively controlling a vehicle (gyro aiming should pause).
pub fn is_live() -> bool {
    ACTIVE_MODE.load(Ordering::Acquire) != 0
}

pub fn is_active(mode: VehicleMode) -> bool {
    ACTIVE_MODE.load(Ordering::Acquire) == mode as u8
}

/// Refreshes driver-seat lifecycle for automatic recentering and aim suppression.
pub fn update_context(enabled: bool, in_driving_seat: bool, blocked: bool, now: Instant) {
    if !enabled {
        ACTIVE_MODE.store(0, Ordering::Release);
        LAST_SEAT_MODE.store(0, Ordering::Release);
        return;
    }
    update_vehicle(in_driving_seat.then_some(VehicleMode::Car), blocked, now);
}

/// Tracks which vehicle has gyro control and invalidates the previous grip sample on entry.
pub fn update_vehicle(mode: Option<VehicleMode>, blocked: bool, now: Instant) {
    let mode = mode.map_or(0, |mode| mode as u8);
    let last = LAST_SEAT_MODE.swap(mode, Ordering::AcqRel);
    if mode == 0 {
        ACTIVE_MODE.store(0, Ordering::Release);
        if last != 0 {
            *LEFT_SEAT.lock().unwrap_or_else(PoisonError::into_inner) = Some((last, now));
        }
        return;
    }
    if last != mode {
        let left = LEFT_SEAT.lock().unwrap_or_else(PoisonError::into_inner).take();
        if last != 0 || mode == VehicleMode::Plane as u8
            || left.is_none_or(|(kind, t)| kind != mode || now.saturating_duration_since(t) >= OUT_RESET)
        {
            ACTIVE_MODE.store(0, Ordering::Release);
            RECENTER_GEN.fetch_add(1, Ordering::Release);
        }
    }
    ACTIVE_MODE.store(if blocked { 0 } else { mode }, Ordering::Release);
}

/// Requests that every tilt steering pad treat its current angle as straight ahead.
pub fn request_recenter() {
    RECENTER_GEN.fetch_add(1, Ordering::Release);
}

pub fn forget(id: u64) {
    PADS.lock().unwrap_or_else(PoisonError::into_inner).retain(|p| p.id != id);
}

pub fn current_value() -> f32 {
    latest(VehicleMode::Car, |sample| sample.car)
}

pub fn current_plane() -> [f32; 2] {
    latest(VehicleMode::Plane, |sample| sample.plane)
}

fn latest<T: Default>(mode: VehicleMode, read: impl FnOnce(&Sample) -> T) -> T {
    if !is_active(mode) { return T::default(); }
    let generation = RECENTER_GEN.load(Ordering::Acquire);
    let now = Instant::now();
    PADS.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter(|p| p.generation == generation && now.saturating_duration_since(p.at) < STALE)
        .max_by_key(|p| p.at)
        .map_or_else(T::default, read)
}

/// Converts a tilt angle (degrees right of center) into steering `[-1.0, 1.0]`.
pub fn wheel_curve(tilt_deg: f32, deadzone_deg: f32, lock_deg: f32, sensitivity: f32) -> f32 {
    let span = (lock_deg - deadzone_deg).max(1.0);
    let past = (tilt_deg.abs() - deadzone_deg).max(0.0) * tilt_deg.signum();
    (past * sensitivity / span).clamp(-1.0, 1.0)
}

/// Per-controller gravity-fused tilt tracker.
pub struct Tilt {
    up: Option<[f32; 3]>,
    neutral_right: Option<[f32; 3]>,
    neutral_top: [f32; 3],
    angle_deg: f32,
    pitch_deg: f32,
    seen_gen: u32,
    tap: TwoFingerTap,
    deadzone_deg: f32,
    lock_deg: f32,
    sensitivity: f32,
    inverted: bool,
    expo: f32,
    enabled: bool,
    plane: PlaneSettings,
}

impl Tilt {
    pub fn from_settings(s: Settings) -> Self {
        Self {
            up: None,
            neutral_right: None,
            neutral_top: [0.0, 1.0, 0.0],
            angle_deg: 0.0,
            pitch_deg: 0.0,
            seen_gen: RECENTER_GEN.load(Ordering::Acquire),
            tap: TwoFingerTap::default(),
            deadzone_deg: s.steering_deadzone_deg,
            lock_deg: s.steering_lock_deg,
            sensitivity: s.steering_sensitivity,
            inverted: s.steering_invert,
            expo: s.steering_expo,
            enabled: s.steering,
            plane: s.plane,
        }
    }

    pub fn set_settings(&mut self, s: Settings) {
        self.deadzone_deg = s.steering_deadzone_deg;
        self.lock_deg = s.steering_lock_deg;
        self.sensitivity = s.steering_sensitivity;
        self.inverted = s.steering_invert;
        self.expo = s.steering_expo;
        self.enabled = s.steering;
        self.plane = s.plane;
        if !self.enabled && !self.plane.enabled {
            self.up = None;
            self.neutral_right = None;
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
        if !self.enabled && !self.plane.enabled {
            return;
        }
        let tapped = self.tap.update(touch, clicked, now) && is_live();
        if !self.update_pose(gyro_dps, accel_g, dt_s) {
            return;
        }
        let recenter_gen = RECENTER_GEN.load(Ordering::Acquire);
        if tapped || recenter_gen != self.seen_gen || self.neutral_right.is_none() {
            self.seen_gen = recenter_gen;
            self.recenter();
            if tapped {
                tracing::info!("GyroAim recentered gyro steering (two-finger touchpad tap)");
            }
        }
        let sample = Sample { id, generation: recenter_gen, car: self.car_input(), plane: self.plane_inputs(), at: now };
        let mut pads = PADS.lock().unwrap_or_else(PoisonError::into_inner);
        match pads.iter_mut().find(|p| p.id == id) {
            Some(entry) => *entry = sample,
            None => pads.push(sample),
        }
    }

    fn car_input(&self) -> f32 {
        let linear = wheel_curve(self.angle_deg, self.deadzone_deg, self.lock_deg, self.sensitivity);
        invert(linear + self.expo * (linear * linear * linear - linear), self.inverted)
    }

    fn plane_inputs(&self) -> [f32; 2] {
        let plane = self.plane;
        let roll = wheel_curve(self.angle_deg, plane.deadzone_deg, plane.roll_lock_deg, plane.roll_sensitivity);
        let pitch = wheel_curve(self.pitch_deg, plane.deadzone_deg, plane.pitch_lock_deg, plane.pitch_sensitivity);
        [invert(roll, plane.invert_roll), invert(pitch, plane.invert_pitch)]
    }

    fn recenter(&mut self) {
        self.neutral_right = Some([1.0, 0.0, 0.0]);
        self.neutral_top = [0.0, 1.0, 0.0];
        self.angle_deg = 0.0;
        self.pitch_deg = 0.0;
    }

    fn update_pose(&mut self, gyro_dps: [f32; 3], accel_g: [f32; 3], dt_s: f32) -> bool {
        let force = dot(accel_g, accel_g).sqrt();
        let steady = (0.7..1.3).contains(&force);
        let Some(up) = self.up else {
            if steady {
                self.up = Some(accel_g.map(|a| a / force));
            }
            return steady;
        };
        if dt_s == 0.0 {
            return true; // Duplicate sensor timestamp.
        }
        if !(0.0..=0.1).contains(&dt_s) || !gyro_dps.iter().all(|v| v.is_finite()) {
            self.up = None;
            self.neutral_right = None;
            return false;
        }

        // Express both world vectors in the new controller frame. Use a
        // second-order rotation step to keep pitch and roll axes consistent.
        let step = gyro_dps.map(|rate| -rate.to_radians() * dt_s);
        let predicted = unit(rotate_step(up, step));
        let up = if steady {
            let share = 1.0 - (-dt_s / SETTLE_S).exp();
            unit(std::array::from_fn(|i| predicted[i] + (accel_g[i] / force - predicted[i]) * share))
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
            // The component in the controller face measures wheel rotation.
            // Preserve the last angle if the reference points through the face.
            if right[0].hypot(right[1]) > 0.1 {
                self.angle_deg = right[1].atan2(right[0]).to_degrees();
            }
            if self.plane.enabled {
                let top = rotate_step(rotate_step(self.neutral_top, step), correction);
                let lateral = dot(top, right);
                self.neutral_top = unit(std::array::from_fn(|i| top[i] - lateral * right[i]));
                let normal = cross(right, self.neutral_top);
                if self.neutral_top[2].hypot(normal[2]) > 0.1 {
                    self.pitch_deg = (-self.neutral_top[2]).atan2(normal[2]).to_degrees();
                }
            }
        }
        true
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

#[cfg(test)]
mod tests {
    use super::*;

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
        let s = Settings { steering: true, ..Settings::default() };
        for pitch in [-105.0, -55.0, 0.0, 55.0, 90.0, 105.0] {
            for direction in [-1.0, 1.0] {
                let mut tilt = Tilt::from_settings(s);
                assert!(tilt.update_pose([0.0; 3], gravity(0.0, pitch), 0.0));
                tilt.recenter();
                for step in 1..=100 {
                    let roll = direction * 0.25 * step as f32;
                    assert!(tilt.update_pose([0.0, 0.0, -direction * 125.0], gravity(roll, pitch), 0.002));
                }
                assert!((tilt.angle_deg - direction * 25.0).abs() < 0.1, "pitch {pitch}: {}", tilt.angle_deg);
            }
        }
    }

    #[test]
    fn pitching_the_grip_leaves_steering_unchanged() {
        let mut tilt = Tilt::from_settings(Settings::default());
        assert!(tilt.update_pose([0.0; 3], gravity(0.0, -70.0), 0.0));
        tilt.recenter();
        for step in 1..=100 {
            assert!(tilt.update_pose([125.0, 0.0, 0.0], gravity(0.0, -70.0 + 0.25 * step as f32), 0.002));
        }
        assert!(tilt.angle_deg.abs() < 0.01);
        for step in 1..=100 {
            assert!(tilt.update_pose([0.0, 0.0, -125.0], gravity(0.25 * step as f32, -45.0), 0.002));
        }
        let (sin, cos) = 25.0_f32.to_radians().sin_cos();
        for step in 1..=560 {
            assert!(tilt.update_pose([125.0 * cos, 125.0 * sin, 0.0], gravity(25.0, -45.0 + 0.25 * step as f32), 0.002));
        }
        assert!((tilt.angle_deg - 25.0).abs() < 0.1);
        tilt.recenter();
        assert_eq!(tilt.angle_deg, 0.0);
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
