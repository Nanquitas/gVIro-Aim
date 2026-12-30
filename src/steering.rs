// SPDX-License-Identifier: GPL-3.0-or-later
//! Gravity-based gyro steering wheel (ported from `joisful/vodka-dualsense`).
//! Tilting the controller left/right against gravity produces a drift-free
//! steering value `[-1.0, 1.0]` invariant to pitch/grip angle.
//! Recenters automatically when entering a driving seat and on a two-finger
//! touchpad tap.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::config::Settings;
use crate::touchpad::{TouchPackets, TwoFingerTap};

const SETTLE_S: f32 = 0.4;
const STALE: Duration = Duration::from_millis(250);
const OUT_RESET: Duration = Duration::from_millis(500);

static LIVE: AtomicBool = AtomicBool::new(false);
static RECENTER_GEN: AtomicU32 = AtomicU32::new(0);
static LAST_IN_SEAT: AtomicBool = AtomicBool::new(false);
static LEFT_SEAT_AT: LazyLock<Mutex<Option<Instant>>> = LazyLock::new(Mutex::default);
static PADS: LazyLock<Mutex<Vec<(u64, f32, Instant)>>> = LazyLock::new(Mutex::default);

/// Whether steering is actively controlling a vehicle (gyro aiming should pause).
pub fn is_live() -> bool {
    LIVE.load(Ordering::Acquire)
}

/// Refreshes driver-seat lifecycle for automatic recentering and aim suppression.
pub fn update_context(enabled: bool, in_driving_seat: bool, blocked: bool, now: Instant) {
    if !enabled {
        LIVE.store(false, Ordering::Release);
        LAST_IN_SEAT.store(false, Ordering::Release);
        return;
    }
    let active = in_driving_seat && !blocked;
    LIVE.store(active, Ordering::Release);

    let was_in = LAST_IN_SEAT.swap(in_driving_seat, Ordering::AcqRel);
    if !in_driving_seat {
        if was_in {
            *LEFT_SEAT_AT.lock().unwrap_or_else(PoisonError::into_inner) = Some(now);
        }
        return;
    }
    let left_at = LEFT_SEAT_AT.lock().unwrap_or_else(PoisonError::into_inner).take();
    if !was_in && left_at.is_none_or(|t| now.saturating_duration_since(t) >= OUT_RESET) {
        RECENTER_GEN.fetch_add(1, Ordering::Release);
    }
}

/// Requests that every tilt steering pad treat its current angle as straight ahead.
pub fn request_recenter() {
    RECENTER_GEN.fetch_add(1, Ordering::Release);
}

pub fn forget(id: u64) {
    PADS.lock().unwrap_or_else(PoisonError::into_inner).retain(|p| p.0 != id);
}

pub fn current_value() -> f32 {
    if !is_live() {
        return 0.0;
    }
    let now = Instant::now();
    PADS.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter(|p| now.saturating_duration_since(p.2) < STALE)
        .max_by_key(|p| p.2)
        .map_or(0.0, |p| p.1)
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
    center_deg: Option<f32>,
    seen_gen: u32,
    tap: TwoFingerTap,
    deadzone_deg: f32,
    lock_deg: f32,
    sensitivity: f32,
    enabled: bool,
}

impl Tilt {
    pub fn from_settings(s: Settings) -> Self {
        Self {
            up: None,
            center_deg: None,
            seen_gen: RECENTER_GEN.load(Ordering::Acquire),
            tap: TwoFingerTap::default(),
            deadzone_deg: s.steering_deadzone_deg,
            lock_deg: s.steering_lock_deg,
            sensitivity: s.steering_sensitivity,
            enabled: s.steering,
        }
    }

    pub fn set_settings(&mut self, s: Settings) {
        self.deadzone_deg = s.steering_deadzone_deg;
        self.lock_deg = s.steering_lock_deg;
        self.sensitivity = s.steering_sensitivity;
        self.enabled = s.steering;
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
        if !self.enabled {
            return;
        }
        let tapped = self.tap.update(touch, clicked, now) && is_live();
        let Some(tilt_deg) = self.tilt_deg(gyro_dps, accel_g, dt_s) else {
            return;
        };
        let recenter_gen = RECENTER_GEN.load(Ordering::Acquire);
        if tapped || recenter_gen != self.seen_gen || self.center_deg.is_none() {
            self.seen_gen = recenter_gen;
            self.center_deg = Some(tilt_deg);
            if tapped {
                tracing::info!("GyroAim recentered gyro steering (two-finger touchpad tap)");
            }
        }
        let turned = wheel_curve(
            tilt_deg - self.center_deg.unwrap_or(tilt_deg),
            self.deadzone_deg,
            self.lock_deg,
            self.sensitivity,
        );
        let mut pads = PADS.lock().unwrap_or_else(PoisonError::into_inner);
        match pads.iter_mut().find(|p| p.0 == id) {
            Some(entry) => *entry = (id, turned, now),
            None => pads.push((id, turned, now)),
        }
    }

    fn tilt_deg(&mut self, gyro_dps: [f32; 3], accel_g: [f32; 3], dt_s: f32) -> Option<f32> {
        let force = (accel_g[0] * accel_g[0] + accel_g[1] * accel_g[1] + accel_g[2] * accel_g[2]).sqrt();
        let steady = (0.7..1.3).contains(&force);
        let up = match (self.up, dt_s > 0.0 && dt_s <= 0.1) {
            (Some(up), true) => {
                let to_rad = std::f32::consts::PI / 180.0 * dt_s;
                let w = [gyro_dps[0] * to_rad, gyro_dps[1] * to_rad, gyro_dps[2] * to_rad];
                let turned = [
                    up[0] - (w[1] * up[2] - w[2] * up[1]),
                    up[1] - (w[2] * up[0] - w[0] * up[2]),
                    up[2] - (w[0] * up[1] - w[1] * up[0]),
                ];
                let share = if steady { 1.0 - (-dt_s / SETTLE_S).exp() } else { 0.0 };
                let denom = force.max(0.1);
                [0, 1, 2].map(|i| turned[i] + (accel_g[i] / denom - turned[i]) * share)
            }
            _ if steady => accel_g,
            _ => return None,
        };
        let len = (up[0] * up[0] + up[1] * up[1] + up[2] * up[2]).sqrt();
        if !len.is_finite() || len < 0.1 {
            self.up = None;
            return None;
        }
        let up = [up[0] / len, up[1] / len, up[2] / len];
        self.up = Some(up);
        Some((-up[0]).atan2(up[1].hypot(up[2])).to_degrees())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaning(right_deg: f32, pitch_deg: f32) -> [f32; 3] {
        let (r, p) = (right_deg.to_radians(), pitch_deg.to_radians());
        [-r.sin(), r.cos() * p.cos(), r.cos() * p.sin()]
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
    fn tilt_is_pitch_invariant_and_recenters() {
        let s = Settings { steering: true, ..Settings::default() };
        let mut tilt = Tilt::from_settings(s);
        let t0 = Instant::now();
        update_context(true, true, false, t0);
        // Upright grip at 0 deg roll, 35 deg pitch
        tilt.update(1, [0.0; 3], leaning(0.0, 35.0), 0.004, &TouchPackets::default(), false, t0);
        // Lean 23.25 deg right at same grip
        for i in 1..400 {
            tilt.update(1, [0.0; 3], leaning(23.25, 35.0), 0.004, &TouchPackets::default(), false, t0 + Duration::from_millis(i * 4));
        }
        assert!((current_value() - 0.5).abs() < 0.02);
        forget(1);
    }
}
