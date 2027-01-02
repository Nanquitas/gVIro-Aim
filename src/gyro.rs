// SPDX-License-Identifier: GPL-3.0-or-later
//! Pure-Rust 6-DOF gyro aiming integrated per HID/SDL report, independent of
//! gamepad polls. Supports DualSense, DualSense Edge, DualShock 4 (USB, BT,
//! dongle / virtual DS4), and SDL3 motion controllers with gravity-space
//! projection, automatic rest calibration, configurable smoothing/tightening/
//! deadzone/acceleration, trigger and weapon activation modes on foot
//! & in passenger seats, and R3 toggle / L2 hold / off while driving.
//!
//! Calibration and report layouts reference libsdl-org/SDL release-3.4.20
//! (`SDL_hidapi_ps5.c` and `SDL_hidapi_ps4.c`).

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant};

use crate::config::{ActivationMode, DrivingMode, GyroSpace, Settings};
use crate::remap::GameCtx;

pub const RIGHT_STICK_BUTTON: u32 = 1 << 7;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sony {
    DualShock4,
    DualSense,
}

#[derive(Clone, Copy)]
pub(crate) struct SonyImu {
    #[cfg(all(not(pengvin), feature = "vise"))]
    pub raw_gyro_dps: [f32; 3],
    pub gyro_dps: [f32; 3],
    pub accel_g: [f32; 3],
    pub dt_s: f32,
    #[cfg(all(not(pengvin), feature = "vise"))]
    pub tick: u32,
}

impl Sony {
    pub fn of(vendor: u16, product: u16) -> Option<Self> {
        match (vendor, product) {
            (0x054C, 0x05C4 | 0x09CC | 0x0BA0) => Some(Self::DualShock4),
            (0x054C, 0x0CE6 | 0x0DF2) => Some(Self::DualSense),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::DualShock4 => "DualShock 4",
            Self::DualSense => "DualSense",
        }
    }

    pub fn full_reports_feature(self) -> u8 {
        match self {
            Self::DualShock4 => 0x02,
            Self::DualSense => 0x05,
        }
    }
}

const MAX_AGE: Duration = Duration::from_millis(50);
const START_L2: f32 = 0.15;
const STOP_L2: f32 = 0.10;
const COUNTS_PER_DPS: f32 = 16.0;
const ACCEL_COUNTS_PER_G: f32 = 8192.0;
const PS5_SENSOR_HZ: f32 = 3_000_000.0;
const DS4_SENSOR_HZ: f32 = 187_500.0;
/// Largest interval integrated for one sensor report (also used for tilt fusion).
pub const MAX_STEP: Duration = Duration::from_millis(12);
const STANDARD_GRAVITY: f32 = 9.80665;
const TS_STUCK_WINDOW_S: f32 = 0.06;
const TS_HEALTH_WINDOW_S: f32 = 0.25;
const TS_HEALTH_MIN_SAMPLES: u32 = 12;
/// Ratios close enough to host time to need no calibration.
const TS_HEALTHY_MIN: f32 = 0.85;
const TS_HEALTHY_MAX: f32 = 1.18;
/// Largest hardware-clock rate correction (host/hw) we apply before falling back
/// to the host clock. Covers third-party pads whose IMU clock runs at 0.3-0.55x.
const TS_SCALE_MAX: f32 = 4.0;
const AUTO_CAL_MAX_BIAS_DPS: f32 = 15.0;

static DRIVING_SEAT: AtomicBool = AtomicBool::new(false);
// Publish the weapon type and binocular flag as a single snapshot.
const HELD: u8 = 1;
const RIFLE: u8 = 2;
const BINOCULARS: u8 = 4;
static WEAPON: AtomicU8 = AtomicU8::new(0);
static WEAPON_DETECTION_READY: AtomicBool = AtomicBool::new(false);
static WORLD_PAUSED: AtomicBool = AtomicBool::new(false);
static VEHICLE_AIM: AtomicBool = AtomicBool::new(false);

/// The remap layer's game context, packed so readers never see a half-updated mix.
/// Stays "unknown" until `game.rs` has read the game for the first time.
static GAME_CTX: AtomicU8 = AtomicU8::new(GameCtx::UNKNOWN.to_bits());

pub fn set_driving_seat(driving: bool) {
    DRIVING_SEAT.store(driving, Ordering::Release);
}

pub fn set_weapon(held: bool, sniper: bool, binoculars: bool) {
    let kind = if sniper { RIFLE } else if binoculars { BINOCULARS } else { 0 };
    WEAPON.store(u8::from(held) | kind, Ordering::Release);
}

pub fn sniper_held() -> bool {
    WEAPON.load(Ordering::Acquire) & RIFLE != 0
}

pub fn set_weapon_detection_ready(ready: bool) {
    WEAPON_DETECTION_READY.store(ready, Ordering::Release);
}

pub fn set_world_paused(paused: bool) {
    WORLD_PAUSED.store(paused, Ordering::Release);
}

/// The game itself reports weapon aiming from a vehicle (PengVIn only, through natives).
pub fn set_vehicle_aim(aiming: bool) {
    VEHICLE_AIM.store(aiming, Ordering::Release);
}

/// Publishes everything the remap layer needs to know about the game, in one store.
pub fn set_game_ctx(ctx: GameCtx) {
    GAME_CTX.store(ctx.to_bits(), Ordering::Release);
}

/// What the game is doing right now, for the remap layer.
pub fn game_ctx() -> GameCtx {
    GameCtx::from_bits(GAME_CTX.load(Ordering::Acquire))
}

/// Whether the local player is in a driver / pilot seat (as last refreshed).
pub fn driving_seat() -> bool {
    DRIVING_SEAT.load(Ordering::Acquire)
}

/// Whether a pause / frontend / modal / radial-wheel overlay is up.
pub fn world_paused() -> bool {
    WORLD_PAUSED.load(Ordering::Acquire)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SampleContext {
    pub in_driving_seat: bool,
    pub weapon_held: bool,
    pub sniper_held: bool,
    pub binoculars: bool,
    pub weapon_detection_ready: bool,
    pub paused: bool,
    pub touched: bool,
    pub steering_live: bool,
    pub driver_aim_priority: bool,
    /// The player is aiming a weapon from a vehicle, in any seat.
    pub vehicle_aim: bool,
}

impl SampleContext {
    pub(crate) fn from_globals(touched: bool) -> Self {
        let weapon = WEAPON.load(Ordering::Acquire);
        Self {
            in_driving_seat: DRIVING_SEAT.load(Ordering::Acquire),
            weapon_held: weapon & HELD != 0,
            sniper_held: weapon & RIFLE != 0,
            binoculars: weapon & BINOCULARS != 0,
            weapon_detection_ready: WEAPON_DETECTION_READY.load(Ordering::Acquire),
            paused: WORLD_PAUSED.load(Ordering::Acquire),
            touched,
            steering_live: crate::steering::has_control_sample(),
            driver_aim_priority: crate::steering::aim_priority(),
            vehicle_aim: VEHICLE_AIM.load(Ordering::Acquire),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Axis {
    bias: f32,
    scale: f32,
}

#[inline]
fn signed(bytes: &[u8], at: usize) -> f32 {
    f32::from(i16::from_le_bytes([bytes[at], bytes[at + 1]]))
}

impl Axis {
    fn gyro_default() -> Self {
        Self { bias: 0.0, scale: 1.0 / COUNTS_PER_DPS }
    }

    fn accel_default() -> Self {
        Self { bias: 0.0, scale: 1.0 / ACCEL_COUNTS_PER_G }
    }

    fn parse_gyro(bias: f32, plus: f32, minus: f32, speed: f32) -> Self {
        let span = (plus - bias).abs() + (minus - bias).abs();
        if span > 0.0 && bias.abs() <= 1024.0 {
            let scale = speed / span;
            if (0.5 / COUNTS_PER_DPS..=1.5 / COUNTS_PER_DPS).contains(&scale) {
                return Self { bias, scale };
            }
        }
        Self::gyro_default()
    }

    fn parse_accel(plus: f32, minus: f32) -> Self {
        let range_2g = plus - minus;
        if range_2g > 0.0 {
            let bias = plus - range_2g * 0.5;
            let scale = 2.0 / range_2g;
            if bias.abs() <= 2048.0
                && (0.5 / ACCEL_COUNTS_PER_G..=1.5 / ACCEL_COUNTS_PER_G).contains(&scale)
            {
                return Self { bias, scale };
            }
        }
        Self::accel_default()
    }

    fn rate(self, raw: f32) -> f32 {
        (raw - self.bias) * self.scale
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ImuCalibration {
    gyro: [Axis; 3],
    accel: [Axis; 3],
}

impl Default for ImuCalibration {
    fn default() -> Self {
        Self {
            gyro: [Axis::gyro_default(); 3],
            accel: [Axis::accel_default(); 3],
        }
    }
}

impl ImuCalibration {
    pub fn from_feature(pad: Sony, data: &[u8], bluetooth: bool, dongle: bool) -> Self {
        let valid_header = match pad {
            Sony::DualSense => data.len() >= 35 && data[0] == 0x05,
            Sony::DualShock4 => data.len() >= 35 && matches!(data[0], 0x02 | 0x05),
        };
        if !valid_header {
            return Self::default();
        }
        let pitch_bias = signed(data, 1);
        let yaw_bias = signed(data, 3);
        let roll_bias = signed(data, 5);
        let (p_plus, p_minus, y_plus, y_minus, r_plus, r_minus) =
            if pad == Sony::DualShock4 && (bluetooth || dongle) {
                (
                    signed(data, 7),
                    signed(data, 13),
                    signed(data, 9),
                    signed(data, 15),
                    signed(data, 11),
                    signed(data, 17),
                )
            } else {
                (
                    signed(data, 7),
                    signed(data, 9),
                    signed(data, 11),
                    signed(data, 13),
                    signed(data, 15),
                    signed(data, 17),
                )
            };
        let speed = signed(data, 19) + signed(data, 21);
        Self {
            gyro: [
                Axis::parse_gyro(pitch_bias, p_plus, p_minus, speed),
                Axis::parse_gyro(yaw_bias, y_plus, y_minus, speed),
                Axis::parse_gyro(roll_bias, r_plus, r_minus, speed),
            ],
            accel: [
                Axis::parse_accel(signed(data, 23), signed(data, 25)),
                Axis::parse_accel(signed(data, 27), signed(data, 29)),
                Axis::parse_accel(signed(data, 31), signed(data, 33)),
            ],
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct GravityFusion {
    grav: [f32; 3],
    ready: bool,
}

impl GravityFusion {
    fn update(&mut self, gyro_dps: [f32; 3], accel_g: [f32; 3], dt_s: f32) {
        let a_mag = (accel_g[0] * accel_g[0] + accel_g[1] * accel_g[1] + accel_g[2] * accel_g[2]).sqrt();
        if !a_mag.is_finite() || a_mag < 0.05 {
            self.ready = false;
            return;
        }
        let target = [-accel_g[0] / a_mag, -accel_g[1] / a_mag, -accel_g[2] / a_mag];
        if !self.ready || dt_s <= 0.0 || dt_s > 0.1 {
            self.grav = target;
            self.ready = true;
            return;
        }
        let to_rad = std::f32::consts::PI / 180.0 * dt_s;
        let wx = gyro_dps[0] * to_rad;
        let wy = gyro_dps[1] * to_rad;
        let wz = gyro_dps[2] * to_rad;
        let [gx, gy, gz] = self.grav;
        let rx = gx - (wy * gz - wz * gy);
        let ry = gy - (wz * gx - wx * gz);
        let rz = gz - (wx * gy - wy * gx);
        let accel_dev = (a_mag - 1.0).abs();
        let gain = if accel_dev < 0.15 { 1.0 - (-dt_s * 4.0).exp() } else { 1.0 - (-dt_s * 0.5).exp() };
        let bx = rx + gain * (target[0] - rx);
        let by = ry + gain * (target[1] - ry);
        let bz = rz + gain * (target[2] - rz);
        let len = (bx * bx + by * by + bz * bz).sqrt();
        if len > 1e-5 {
            self.grav = [bx / len, by / len, bz / len];
            self.ready = true;
        } else {
            self.grav = target;
        }
    }

    fn project(&self, space: GyroSpace, gyro_dps: [f32; 3]) -> (f32, f32) {
        let [gx, gy, gz] = gyro_dps;
        if !self.ready || space == GyroSpace::Local {
            return (-gy, gx);
        }
        let [vx, vy, vz] = self.grav;
        match space {
            GyroSpace::Local => (-gy, gx),
            GyroSpace::Player => {
                let world_yaw = -(vy * gy + vz * gz);
                let yz = gy.hypot(gz);
                let yaw = (world_yaw.abs() * 1.41).min(yz).copysign(world_yaw);
                (-yaw, gx)
            }
            GyroSpace::World => {
                let world_yaw = -(vx * gx + vy * gy + vz * gz);
                let px = 1.0 - vx * vx;
                let py = -vy * vx;
                let pz = -vz * vx;
                let p_len2 = px * px + py * py + pz * pz;
                let pitch = if p_len2 > 1e-6 {
                    let inv = p_len2.sqrt().recip();
                    let dot = (px * gx + py * gy + pz * gz) * inv;
                    let side_reduce = ((vy.abs().max(vz.abs()) - 0.125) / 0.125).clamp(0.0, 1.0);
                    side_reduce * dot
                } else {
                    0.0
                };
                (-world_yaw, pitch)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct StillnessBias {
    bias: [f32; 3],
    elapsed: f32,
    samples: u32,
    mean_g: [f32; 3],
    var_g: [f32; 3],
    mean_a: [f32; 3],
    var_a: [f32; 3],
    has_accel: bool,
}

impl StillnessBias {
    fn reset_window(&mut self) {
        self.elapsed = 0.0;
        self.samples = 0;
        self.mean_g = [0.0; 3];
        self.var_g = [0.0; 3];
        self.mean_a = [0.0; 3];
        self.var_a = [0.0; 3];
        self.has_accel = false;
    }

    fn update(&mut self, gyro_dps: [f32; 3], accel_g: Option<[f32; 3]>, dt_s: f32) {
        if dt_s <= 0.0 || dt_s > 0.1 {
            self.reset_window();
            return;
        }
        let res = (gyro_dps[0] - self.bias[0])
            .hypot(gyro_dps[1] - self.bias[1])
            .hypot(gyro_dps[2] - self.bias[2]);
        let accel_bad = accel_g.is_some_and(|a| {
            let mag = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
            !mag.is_finite() || (mag - 1.0).abs() > 0.20
        });
        if res > 6.0 || accel_bad {
            self.reset_window();
            return;
        }
        self.elapsed += dt_s;
        self.samples += 1;
        for i in 0..3 {
            let dg = gyro_dps[i] - self.mean_g[i];
            self.mean_g[i] += dg * dt_s / self.elapsed;
            self.var_g[i] += dt_s * dg * (gyro_dps[i] - self.mean_g[i]);
        }
        if let Some(a) = accel_g {
            self.has_accel = true;
            for i in 0..3 {
                let da = a[i] - self.mean_a[i];
                self.mean_a[i] += da * dt_s / self.elapsed;
                self.var_a[i] += dt_s * da * (a[i] - self.mean_a[i]);
            }
        }
        if self.elapsed < 0.25 {
            return;
        }
        let g_var = (self.var_g[0] + self.var_g[1] + self.var_g[2]) / self.elapsed;
        let a_var = (self.var_a[0] + self.var_a[1] + self.var_a[2]) / self.elapsed;
        let a_norm = (self.mean_a[0] * self.mean_a[0]
            + self.mean_a[1] * self.mean_a[1]
            + self.mean_a[2] * self.mean_a[2])
            .sqrt();
        let mean_res = (self.mean_g[0] - self.bias[0])
            .hypot(self.mean_g[1] - self.bias[1])
            .hypot(self.mean_g[2] - self.bias[2]);
        let accel_steady = !self.has_accel || ((a_norm - 1.0).abs() < 0.08 && a_var < 0.025 * 0.025);
        if self.samples >= 10 && g_var < 0.9 && mean_res < 3.0 && accel_steady {
            let alpha = 1.0 - (-self.elapsed / 1.5).exp();
            for i in 0..3 {
                let next = self.bias[i] + alpha * (self.mean_g[i] - self.bias[i]);
                self.bias[i] = next.clamp(-AUTO_CAL_MAX_BIAS_DPS, AUTO_CAL_MAX_BIAS_DPS);
            }
        }
        self.reset_window();
    }
}

#[derive(Clone, Copy)]
pub struct Motion {
    at: Instant,
    radians: [f32; 2],
}

impl Motion {
    pub fn record(slot: &mut Option<Self>, next: Option<Self>) {
        *slot = next.map(|mut current| {
            if let Some(previous) = slot.as_ref()
                && current.at.saturating_duration_since(previous.at) < MAX_AGE
            {
                current.radians[0] += previous.radians[0];
                current.radians[1] += previous.radians[1];
            }
            current
        });
    }

    pub fn drain(&mut self, now: Instant) -> [f32; 2] {
        let angle = std::mem::take(&mut self.radians);
        if now.saturating_duration_since(self.at) < MAX_AGE {
            angle
        } else {
            [0.0; 2]
        }
    }
}

#[derive(Clone, Copy)]
enum TimestampKind {
    DualSense3Mhz,
    Ds4Tick,
}

#[derive(Clone, Debug, Default)]
struct TimestampHealth {
    host_sum_s: f32,
    hw_sum_s: f32,
    zero_host_sum_s: f32,
    samples: u32,
    bad_range: u32,
    bad_windows: u8,
    /// Multiplier applied to consistent but wrong-rate hardware deltas (0 = 1.0).
    scale: f32,
    /// Consecutive windows agreeing on a candidate scale.
    scale_windows: u8,
    candidate_scale: f32,
    /// Consecutive windows whose candidate rate disagrees with the previous one.
    erratic_windows: u8,
    /// Last calibration reported in the log, to avoid repeating it every window.
    reported_scale: Option<f32>,
    untrusted: bool,
    warning: Option<String>,
}

impl TimestampHealth {
    fn reset(&mut self) {
        *self = Self::default();
    }

    fn take_warning(&mut self) -> Option<String> {
        self.warning.take()
    }

    fn effective_scale(&self) -> f32 {
        if self.scale == 0.0 { 1.0 } else { self.scale }
    }

    /// Scales a trusted hardware delta to host time.
    fn scale(&self, raw: Duration) -> Duration {
        let scale = self.effective_scale();
        if (scale - 1.0).abs() < 1e-4 {
            return raw;
        }
        Duration::from_secs_f32(raw.as_secs_f32() * scale)
    }

    /// Compares hardware and host deltas over rolling windows. A stuck timestamp
    /// or an erratic / wildly wrong rate falls back to the host clock; a
    /// consistent moderate mismatch is calibrated instead (third-party pads).
    fn observe(&mut self, host_dt: Option<Duration>, hw_dt: Option<Duration>, out_of_range: bool) {
        if self.untrusted {
            return;
        }
        let host_s = host_dt.unwrap_or_default().as_secs_f32();

        // Zero host time means several IMU samples arrived in one read: their
        // hardware time still belongs in this window, or a 3-sample evdev burst
        // would look like a 0.33x clock. Only positive host time can show a stuck
        // timestamp.
        if !out_of_range && hw_dt == Some(Duration::ZERO) && host_s > 0.0 {
            self.zero_host_sum_s += host_s;
            if self.zero_host_sum_s >= TS_STUCK_WINDOW_S {
                self.untrusted = true;
                self.warning = Some(format!(
                    "hardware IMU timestamp stuck for {:.0} ms; falling back to host clock",
                    self.zero_host_sum_s * 1000.0
                ));
                return;
            }
        } else if host_s > 0.0 {
            self.zero_host_sum_s = 0.0;
        }

        self.host_sum_s += host_s;
        self.samples += 1;
        if out_of_range {
            self.bad_range += 1;
        } else if let Some(d) = hw_dt {
            self.hw_sum_s += d.as_secs_f32();
        }

        if self.host_sum_s >= TS_HEALTH_WINDOW_S && self.samples >= TS_HEALTH_MIN_SAMPLES {
            let current = self.effective_scale();
            let scaled_hw_s = self.hw_sum_s * current;
            let ratio = if self.host_sum_s > 0.0 { scaled_hw_s / self.host_sum_s } else { 1.0 };
            let raw_ratio = if self.host_sum_s > 0.0 { self.hw_sum_s / self.host_sum_s } else { 1.0 };
            let range_bad = self.bad_range.saturating_mul(2) > self.samples;
            // Extra correction needed on top of the scale already applied.
            let correction = if scaled_hw_s > 0.0 { self.host_sum_s / scaled_hw_s } else { f32::INFINITY };
            let candidate = current * correction;
            let out_of_bounds = !correction.is_finite()
                || !candidate.is_finite()
                || correction < 1.0 / TS_SCALE_MAX
                || correction > TS_SCALE_MAX
                || candidate < 1.0 / TS_SCALE_MAX
                || candidate > TS_SCALE_MAX;
            if range_bad || out_of_bounds {
                self.bad_windows = self.bad_windows.saturating_add(1);
                self.scale_windows = 0;
                self.erratic_windows = 0;
                if self.bad_windows >= 2 {
                    self.untrusted = true;
                    self.warning = Some(format!(
                        "hardware IMU timestamp inconsistent (hw={:.1} ms vs host={:.1} ms, ratio={ratio:.2}x, out_of_range={}/{}); falling back to host clock",
                        self.hw_sum_s * 1000.0,
                        self.host_sum_s * 1000.0,
                        self.bad_range,
                        self.samples
                    ));
                }
            } else if (TS_HEALTHY_MIN..=TS_HEALTHY_MAX).contains(&ratio)
                || (current > 1.05 && (0.85..=1.18).contains(&correction))
            {
                // Healthy, or already calibrated within normal arrival jitter.
                self.bad_windows = 0;
                self.erratic_windows = 0;
                self.scale_windows = 0;
                self.candidate_scale = 0.0;
            } else if self.scale_windows > 0
                && (candidate - self.candidate_scale).abs() > 0.15 * self.candidate_scale
            {
                self.bad_windows = 0;
                self.scale_windows = 1;
                self.candidate_scale = candidate;
                self.erratic_windows = self.erratic_windows.saturating_add(1);
                if self.erratic_windows >= 3 {
                    self.untrusted = true;
                    self.warning = Some(format!(
                        "hardware IMU timestamp rate is erratic (ratio={ratio:.2}x); falling back to host clock"
                    ));
                }
            } else {
                // Consistent moderate mismatch: require agreeing windows with
                // hysteresis before changing scale, so 0.54x pads do not
                // oscillate between 1.0x and ~1.85x near the ratio boundary.
                self.bad_windows = 0;
                self.erratic_windows = 0;
                if self.scale_windows > 0
                    && (candidate - self.candidate_scale).abs() > 0.15 * self.candidate_scale
                {
                    self.scale_windows = 1;
                } else {
                    self.scale_windows = self.scale_windows.saturating_add(1);
                }
                self.candidate_scale = candidate;
                if self.scale_windows >= 3 && (candidate - current).abs() > 0.08 * current {
                    self.scale = candidate;
                    self.scale_windows = 0;
                    self.candidate_scale = 0.0;
                    if self.reported_scale.is_none_or(|s| (candidate - s).abs() > 0.20 * s) {
                        self.reported_scale = Some(candidate);
                        tracing::info!(
                            raw_ratio,
                            ratio,
                            scale = candidate,
                            "GyroAim calibrated a steady hardware IMU timestamp rate"
                        );
                    }
                }
            }
            self.host_sum_s = 0.0;
            self.hw_sum_s = 0.0;
            self.samples = 0;
            self.bad_range = 0;
        }
    }
}

pub struct Tracker {
    cal: ImuCalibration,
    settings: Settings,
    last_sample: Option<Instant>,
    last_active: Option<Instant>,
    sensor_tick: u32,
    tick_initialized: bool,
    last_sdl_ns: u64,
    sdl_ts_initialized: bool,
    ts_health: TimestampHealth,
    filtered: (f32, f32),
    fusion: GravityFusion,
    stillness: StillnessBias,
    driving_toggle_on: bool,
    prev_r3_down: bool,
}

impl Tracker {
    pub fn new(cal: ImuCalibration, settings: Settings) -> Self {
        Self {
            cal,
            settings,
            last_sample: None,
            last_active: None,
            sensor_tick: 0,
            tick_initialized: false,
            last_sdl_ns: 0,
            sdl_ts_initialized: false,
            ts_health: TimestampHealth::default(),
            filtered: (0.0, 0.0),
            fusion: GravityFusion::default(),
            stillness: StillnessBias::default(),
            driving_toggle_on: false,
            prev_r3_down: false,
        }
    }

    pub fn set_settings(&mut self, settings: Settings) {
        self.settings = settings;
    }

    /// Forgets sensor timing after the device switches report formats.
    pub fn reset_timing(&mut self) {
        self.reset_active();
        self.last_sample = None;
        self.sensor_tick = 0;
        self.tick_initialized = false;
        self.last_sdl_ns = 0;
        self.sdl_ts_initialized = false;
        self.ts_health.reset();
    }

    pub fn take_ts_fallback_warning(&mut self) -> Option<String> {
        self.ts_health.take_warning()
    }

    #[cfg(test)]
    pub fn is_ts_untrusted(&self) -> bool {
        self.ts_health.untrusted
    }

    #[cfg(test)]
    pub fn timing_initialized(&self) -> bool {
        self.last_sample.is_some()
    }

    /// `gyro_dps` without the resting drift measured so far (for tilt steering).
    pub fn without_drift(&self, gyro_dps: [f32; 3]) -> [f32; 3] {
        [0, 1, 2].map(|i| gyro_dps[i] - self.stillness.bias[i])
    }

    pub fn sample_sony(
        &mut self,
        pad: Sony,
        data: &[u8],
        bluetooth: bool,
        l2: f32,
        r3_down: bool,
        now: Instant,
    ) -> Option<Motion> {
        self.sample_sony_touched(pad, data, bluetooth, l2, r3_down, false, now)
    }

    /// Samples a Sony HID report with capacitive touchpad state (for touch-gated ratcheting)
    /// and returns `(motion, cal_gyro_dps, accel_g, dt_s)` so gyro steering can reuse the
    /// exact calibrated sensor reading without double-parsing.
    #[allow(clippy::too_many_arguments)]
    pub fn sample_sony_full(
        &mut self,
        pad: Sony,
        data: &[u8],
        bluetooth: bool,
        l2: f32,
        r3_down: bool,
        touched: bool,
        now: Instant,
    ) -> (Option<Motion>, Option<([f32; 3], [f32; 3], f32)>) {
        let (motion, imu) = self.sample_sony_report(pad, data, bluetooth, l2, r3_down, touched, now);
        (motion, imu.map(|sample| (sample.gyro_dps, sample.accel_g, sample.dt_s)))
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn sample_sony_report(
        &mut self,
        pad: Sony,
        data: &[u8],
        bluetooth: bool,
        l2: f32,
        r3_down: bool,
        touched: bool,
        now: Instant,
    ) -> (Option<Motion>, Option<SonyImu>) {
        let Some((gyro_off, accel_off, tick, ts_kind)) = sony_sensor_layout(pad, data, bluetooth) else {
            self.reset_timing();
            return (None, None);
        };
        let dt_step = self.compute_tick_dt(tick, ts_kind, now);
        let raw_gyro = [
            self.cal.gyro[0].rate(signed(data, gyro_off)),
            self.cal.gyro[1].rate(signed(data, gyro_off + 2)),
            self.cal.gyro[2].rate(signed(data, gyro_off + 4)),
        ];
        let raw_accel = [
            self.cal.accel[0].rate(signed(data, accel_off)),
            self.cal.accel[1].rate(signed(data, accel_off + 2)),
            self.cal.accel[2].rate(signed(data, accel_off + 4)),
        ];
        let ctx = SampleContext::from_globals(touched);
        let dt_s = dt_step.unwrap_or_default().as_secs_f32();
        let motion = self.process_sample(raw_gyro, Some(raw_accel), dt_step, l2, r3_down, ctx, now);
        let cal_gyro = [
            raw_gyro[0] - self.stillness.bias[0],
            raw_gyro[1] - self.stillness.bias[1],
            raw_gyro[2] - self.stillness.bias[2],
        ];
        (motion, Some(SonyImu {
            #[cfg(all(not(pengvin), feature = "vise"))]
            raw_gyro_dps: raw_gyro,
            gyro_dps: cal_gyro,
            accel_g: raw_accel,
            dt_s,
            #[cfg(all(not(pengvin), feature = "vise"))]
            tick,
        }))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn sample_sony_touched(
        &mut self,
        pad: Sony,
        data: &[u8],
        bluetooth: bool,
        l2: f32,
        r3_down: bool,
        touched: bool,
        now: Instant,
    ) -> Option<Motion> {
        self.sample_sony_with_context(pad, data, bluetooth, l2, r3_down, SampleContext::from_globals(touched), now)
    }

    pub fn sample_sony_with_context(
        &mut self,
        pad: Sony,
        data: &[u8],
        bluetooth: bool,
        l2: f32,
        r3_down: bool,
        ctx: SampleContext,
        now: Instant,
    ) -> Option<Motion> {
        let Some((gyro_off, accel_off, tick, ts_kind)) = sony_sensor_layout(pad, data, bluetooth) else {
            self.reset_active();
            self.tick_initialized = false;
            self.last_sample = None;
            return None;
        };
        let dt_step = self.compute_tick_dt(tick, ts_kind, now);
        let raw_gyro = [
            self.cal.gyro[0].rate(signed(data, gyro_off)),
            self.cal.gyro[1].rate(signed(data, gyro_off + 2)),
            self.cal.gyro[2].rate(signed(data, gyro_off + 4)),
        ];
        let raw_accel = [
            self.cal.accel[0].rate(signed(data, accel_off)),
            self.cal.accel[1].rate(signed(data, accel_off + 2)),
            self.cal.accel[2].rate(signed(data, accel_off + 4)),
        ];
        self.process_sample(raw_gyro, Some(raw_accel), dt_step, l2, r3_down, ctx, now)
    }

    pub fn sample_sdl_ts(
        &mut self,
        gyro_rad_s: [f32; 3],
        accel_mps2: Option<[f32; 3]>,
        sensor_ns: u64,
        l2: f32,
        r3_down: bool,
        now: Instant,
    ) -> Option<Motion> {
        self.sample_sdl_with_context(
            gyro_rad_s,
            accel_mps2,
            sensor_ns,
            l2,
            r3_down,
            SampleContext::from_globals(true),
            now,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn sample_sdl_with_context(
        &mut self,
        gyro_rad_s: [f32; 3],
        accel_mps2: Option<[f32; 3]>,
        sensor_ns: u64,
        l2: f32,
        r3_down: bool,
        ctx: SampleContext,
        now: Instant,
    ) -> Option<Motion> {
        let raw_host_dt = self
            .last_sample
            .map(|t| now.saturating_duration_since(t))
            .filter(|dt| *dt < MAX_AGE);
        let host_dt = raw_host_dt.map(|dt| dt.min(MAX_STEP));
        self.last_sample = Some(now);
        let dt_step = if sensor_ns != 0 && !self.ts_health.untrusted {
            let prev = self.last_sdl_ns;
            let was_init = self.sdl_ts_initialized;
            self.last_sdl_ns = sensor_ns;
            self.sdl_ts_initialized = true;
            if was_init {
                let (raw_hw_dt, out_of_range) = if sensor_ns <= prev {
                    (Some(Duration::ZERO), false)
                } else {
                    let delta = Duration::from_nanos(sensor_ns - prev);
                    if delta < MAX_AGE { (Some(delta), false) } else { (None, true) }
                };
                self.ts_health.observe(raw_host_dt, raw_hw_dt, out_of_range);
                if self.ts_health.untrusted || out_of_range {
                    host_dt
                } else {
                    raw_hw_dt.map(|d| self.ts_health.scale(d).min(MAX_STEP))
                }
            } else {
                host_dt
            }
        } else {
            host_dt
        };
        let rad_to_deg = 180.0 / std::f32::consts::PI;
        let gyro_dps = [
            gyro_rad_s[0] * rad_to_deg,
            gyro_rad_s[1] * rad_to_deg,
            gyro_rad_s[2] * rad_to_deg,
        ];
        let accel_g = accel_mps2.map(|a| {
            [
                a[0] / STANDARD_GRAVITY,
                a[1] / STANDARD_GRAVITY,
                a[2] / STANDARD_GRAVITY,
            ]
        });
        self.process_sample(gyro_dps, accel_g, dt_step, l2, r3_down, ctx, now)
    }

    fn reset_active(&mut self) {
        self.last_active = None;
        self.filtered = (0.0, 0.0);
    }

    fn compute_tick_dt(&mut self, tick: u32, kind: TimestampKind, now: Instant) -> Option<Duration> {
        let raw_host_dt = self
            .last_sample
            .map(|t| now.saturating_duration_since(t))
            .filter(|dt| *dt < MAX_AGE);
        let host_dt = raw_host_dt.map(|d| d.min(MAX_STEP));
        self.last_sample = Some(now);

        let dt = if self.tick_initialized && !self.ts_health.untrusted {
            let (raw_hw_dt, out_of_range) = match kind {
                TimestampKind::DualSense3Mhz => {
                    let ticks = tick.wrapping_sub(self.sensor_tick);
                    if ticks == 0 && tick != 0 {
                        (Some(Duration::ZERO), false)
                    } else if (1..=150_000).contains(&ticks) {
                        (Some(Duration::from_secs_f32(ticks as f32 / PS5_SENSOR_HZ)), false)
                    } else {
                        (None, tick != 0 || self.sensor_tick != 0)
                    }
                }
                TimestampKind::Ds4Tick => {
                    let ticks = (tick as u16).wrapping_sub(self.sensor_tick as u16);
                    if ticks == 0 && tick != 0 {
                        (Some(Duration::ZERO), false)
                    } else if (1..=9_375).contains(&ticks) {
                        (Some(Duration::from_secs_f32(ticks as f32 / DS4_SENSOR_HZ)), false)
                    } else {
                        (None, tick != 0 || self.sensor_tick != 0)
                    }
                }
            };
            if tick != 0 || self.sensor_tick != 0 {
                self.ts_health.observe(raw_host_dt, raw_hw_dt, out_of_range);
            }
            if self.ts_health.untrusted || raw_hw_dt.is_none() {
                host_dt
            } else {
                raw_hw_dt.map(|d| self.ts_health.scale(d).min(MAX_STEP))
            }
        } else {
            host_dt
        };
        self.sensor_tick = tick;
        self.tick_initialized = true;
        dt
    }

    fn l2_held(&self, l2: f32, now: Instant) -> bool {
        let was_active = self
            .last_active
            .is_some_and(|t| now.saturating_duration_since(t) < MAX_AGE);
        let threshold = if was_active { STOP_L2 } else { START_L2 };
        l2 >= threshold
    }

    fn update_activation(&mut self, l2: f32, r3_down: bool, ctx: SampleContext, now: Instant) -> bool {
        let r3_rising = r3_down && !self.prev_r3_down;
        self.prev_r3_down = r3_down;

        if !ctx.in_driving_seat {
            self.driving_toggle_on = false;
        }
        if ctx.paused || !self.settings.enabled || !self.settings.touch_gate.allows(ctx.touched)
            || (self.settings.shoulder_clutch && crate::input::shoulder_clutch_held())
        {
            return false;
        }
        if ctx.in_driving_seat && ctx.driver_aim_priority {
            self.driving_toggle_on = false;
            return ctx.weapon_held;
        }
        if ctx.in_driving_seat && ctx.steering_live {
            self.driving_toggle_on = false;
            return false;
        }
        if ctx.vehicle_aim && ctx.in_driving_seat && self.settings.driving != DrivingMode::Off {
            return true;
        }

        if matches!(self.settings.activation, ActivationMode::WeaponHeld | ActivationMode::L2OrWeapon)
            && ctx.weapon_detection_ready
            && ctx.weapon_held
        {
            return true;
        }

        if !ctx.in_driving_seat {
            return match self.settings.activation {
                // A passenger's vehicle aim signal alone cannot satisfy both conditions.
                ActivationMode::L2AndWeapon => ctx.weapon_detection_ready && ctx.weapon_held && self.l2_held(l2, now),
                _ if ctx.vehicle_aim => true,
                ActivationMode::L2Hold => self.l2_held(l2, now),
                ActivationMode::WeaponHeld => {
                    if ctx.weapon_detection_ready {
                        ctx.weapon_held
                    } else {
                        self.l2_held(l2, now)
                    }
                }
                ActivationMode::L2OrWeapon => {
                    (ctx.weapon_detection_ready && ctx.weapon_held) || self.l2_held(l2, now)
                }
                ActivationMode::AlwaysOn => true,
            };
        }

        match self.settings.driving {
            DrivingMode::Off => {
                self.driving_toggle_on = false;
                false
            }
            DrivingMode::L2Hold => {
                self.driving_toggle_on = false;
                self.l2_held(l2, now)
            }
            DrivingMode::R3Toggle => {
                if r3_rising {
                    self.driving_toggle_on = !self.driving_toggle_on;
                }
                self.driving_toggle_on
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn process_sample(
        &mut self,
        raw_gyro_dps: [f32; 3],
        accel_g: Option<[f32; 3]>,
        step_dt: Option<Duration>,
        l2: f32,
        r3_down: bool,
        ctx: SampleContext,
        now: Instant,
    ) -> Option<Motion> {
        let sensor_dt_s = step_dt.unwrap_or_default().as_secs_f32();
        let active = self.update_activation(l2, r3_down, ctx, now);
        if self.settings.auto_calibrate && !active && sensor_dt_s > 0.0 {
            self.stillness.update(raw_gyro_dps, accel_g, sensor_dt_s);
        } else {
            self.stillness.reset_window();
        }
        let cal_gyro = [
            raw_gyro_dps[0] - self.stillness.bias[0],
            raw_gyro_dps[1] - self.stillness.bias[1],
            raw_gyro_dps[2] - self.stillness.bias[2],
        ];
        if let Some(accel) = accel_g {
            self.fusion.update(cal_gyro, accel, sensor_dt_s);
        }

        if !active {
            self.reset_active();
            return None;
        }

        // Only while aiming: with `weapon` or `always` activation, walking around
        // with a sniper rifle keeps the normal sensitivity.
        let l2_down = self.l2_held(l2, now);
        let aiming = ctx.vehicle_aim || l2_down;
        let sniper = (ctx.sniper_held || ctx.binoculars) && aiming;
        let active_dt = self
            .last_active
            .map(|t| now.saturating_duration_since(t))
            .filter(|dt| *dt < MAX_AGE)
            .and(step_dt);
        self.last_active = Some(now);

        let (mut x, mut y) = self.fusion.project(self.settings.space, cal_gyro);
        let fraction = ((x.hypot(y) * COUNTS_PER_DPS - 1.125) / 0.875).clamp(0.0, 1.0);
        let weight = fraction * fraction * (3.0 - 2.0 * fraction);
        x *= weight;
        y *= weight;

        if active_dt.is_none() {
            self.filtered = (0.0, 0.0);
        } else if let Some(dt) = active_dt.filter(|_| self.settings.smoothing_ms > 0.0) {
            let alpha = 1.0 - (-dt.as_secs_f32() * 1000.0 / self.settings.smoothing_ms).exp();
            self.filtered.0 += alpha * (x - self.filtered.0);
            self.filtered.1 += alpha * (y - self.filtered.1);
            if x == 0.0 && y == 0.0 && self.filtered.0.abs().max(self.filtered.1.abs()) < 1e-6 {
                self.filtered = (0.0, 0.0);
            }
        } else {
            self.filtered = (x, y);
        }

        let (mut x, mut y) = self.filtered;
        let speed = x.hypot(y);
        if self.settings.deadzone_dps > 0.0 && speed <= self.settings.deadzone_dps {
            return Some(Motion { at: now, radians: [0.0; 2] });
        }
        if self.settings.tightening_dps > 0.0 && speed < self.settings.tightening_dps {
            let s = speed / self.settings.tightening_dps;
            x *= s;
            y *= s;
        }
        // Binoculars use the sniper axes but retain the general response curve.
        let [gain_x, gain_y] = self.settings.gains(sniper);
        let accel = self.settings.aim_scale(x.hypot(y), ctx.sniper_held && aiming);
        let scale = active_dt.unwrap_or_default().as_secs_f32()
            * (std::f32::consts::PI / 180.0)
            * accel;
        Some(Motion {
            at: now,
            radians: [x * gain_x * scale, y * gain_y * scale],
        })
    }
}

/// Whether `data` carries a full Sony IMU report (not a short button report).
#[cfg(pengvin)]
pub(crate) fn has_sony_sensor_layout(pad: Sony, data: &[u8], bluetooth: bool) -> bool {
    sony_sensor_layout(pad, data, bluetooth).is_some()
}

fn sony_sensor_layout(
    pad: Sony,
    data: &[u8],
    bluetooth: bool,
) -> Option<(usize, usize, u32, TimestampKind)> {
    let report_id = *data.first()?;
    match (pad, bluetooth, report_id, data.len()) {
        (Sony::DualSense, false, 0x01, 64..) => {
            let tick = u32::from_le_bytes([data[28], data[29], data[30], data[31]]);
            Some((16, 22, tick, TimestampKind::DualSense3Mhz))
        }
        (Sony::DualSense, true, 0x31, 78..) => {
            let tick = u32::from_le_bytes([data[29], data[30], data[31], data[32]]);
            Some((17, 23, tick, TimestampKind::DualSense3Mhz))
        }
        (Sony::DualShock4, false, 0x01, 25..) => {
            let tick = u32::from(u16::from_le_bytes([data[10], data[11]]));
            Some((13, 19, tick, TimestampKind::Ds4Tick))
        }
        (Sony::DualShock4, true, 0x11, 27..) => {
            let tick = u32::from(u16::from_le_bytes([data[12], data[13]]));
            Some((15, 21, tick, TimestampKind::Ds4Tick))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dualsense_usb(pitch: i16, yaw: i16) -> [u8; 64] {
        let mut data = [0; 64];
        data[0] = 1;
        data[16..18].copy_from_slice(&pitch.to_le_bytes());
        data[18..20].copy_from_slice(&yaw.to_le_bytes());
        data[24..26].copy_from_slice(&8192_i16.to_le_bytes());
        data
    }

    fn ds4_usb(pitch: i16, yaw: i16, roll: i16, tick: u16) -> [u8; 64] {
        let mut data = [0; 64];
        data[0] = 0x01;
        data[10..12].copy_from_slice(&tick.to_le_bytes());
        data[13..15].copy_from_slice(&pitch.to_le_bytes());
        data[15..17].copy_from_slice(&yaw.to_le_bytes());
        data[17..19].copy_from_slice(&roll.to_le_bytes());
        data[21..23].copy_from_slice(&8192_i16.to_le_bytes());
        data
    }

    fn raw_settings() -> Settings {
        Settings {
            aim_profile: crate::config::AimProfile::Custom,
            sniper_profile: crate::config::AimProfile::Custom,
            smoothing_ms: 0.0,
            tightening_dps: 0.0,
            deadzone_dps: 0.0,
            space: GyroSpace::Local,
            driving: DrivingMode::R3Toggle,
            auto_calibrate: false,
            ..Settings::default()
        }
    }

    #[test]
    fn angle_is_independent_of_report_rate() {
        for step in [1_u32, 4, 8] {
            let mut pad = Tracker::new(
                ImuCalibration::default(),
                Settings { gain_x: 2.5, gain_y: 1.0, ..raw_settings() },
            );
            let mut pending = None;
            let start = Instant::now();
            let mut degrees = 0.0_f32;
            for ms in (0_u32..=320).step_by(step as usize) {
                let mut data = dualsense_usb(0, -160);
                let tick = (u32::MAX - 6000).wrapping_add(ms * 3000);
                data[28..32].copy_from_slice(&tick.to_le_bytes());
                let now = start + Duration::from_millis(u64::from(ms));
                Motion::record(&mut pending, pad.sample_sony(Sony::DualSense, &data, false, 1.0, false, now));
                if ms % 16 == 0 {
                    degrees += pending.as_mut().unwrap().drain(now)[0].to_degrees();
                }
            }
            assert!((degrees - 8.0).abs() < 0.0001);
        }
    }

    #[test]
    fn drawing_a_weapon_can_override_driving_but_never_the_pause_or_touch_gate() {
        let mut pad = Tracker::new(ImuCalibration::default(), Settings {
            driving: DrivingMode::Off, ..raw_settings()
        });
        let mut ctx = SampleContext { in_driving_seat: true, steering_live: true, ..Default::default() };
        let now = Instant::now();
        assert!(!pad.update_activation(0.0, false, ctx, now));
        ctx.driver_aim_priority = true;
        assert!(!pad.update_activation(0.0, false, ctx, now));
        ctx.weapon_held = true;
        assert!(pad.update_activation(0.0, false, ctx, now));
        assert!(!pad.update_activation(0.0, false, SampleContext { paused: true, ..ctx }, now));
        pad.settings.touch_gate = crate::config::TouchGate::Off.cycle(2);
        ctx.touched = true;
        assert!(!pad.update_activation(0.0, false, ctx, now));
    }

    #[test]
    fn sniper_curve_applies_only_for_a_rifle_in_ads() {
        let start = Instant::now();
        let settings = Settings {
            aim_profile: crate::config::AimProfile::Responsive,
            sniper_profile: crate::config::AimProfile::Precision,
            activation: ActivationMode::AlwaysOn, ..raw_settings()
        };
        let turn = |settings, sniper_held, binoculars, l2| {
            let mut pad = Tracker::new(ImuCalibration::default(), settings);
            let ctx = SampleContext { sniper_held, binoculars, ..Default::default() };
            let now = start + Duration::from_millis(4);
            let first = ds4_usb(0, -32, 0, 0);
            let second = ds4_usb(0, -32, 0, 750);
            pad.sample_sony_with_context(Sony::DualShock4, &first, false, l2, false, ctx, start);
            pad.sample_sony_with_context(Sony::DualShock4, &second, false, l2, false, ctx, now)
                .unwrap().drain(now)[0].abs()
        };
        let regular = turn(settings, false, false, 1.0);
        assert!(regular > 0.0);
        assert_eq!(turn(settings, true, false, 0.0), regular);
        assert_eq!(turn(settings, false, true, 1.0), regular);
        assert!((turn(settings, true, false, 1.0) / regular - 0.55).abs() < 1e-5);
        let mut edited = settings;
        edited.aim_tuning_mut(true).x = 0.8;
        edited.aim_tuning_mut(true).fine = 0.25;
        assert!((turn(edited, true, false, 1.0) / regular - 0.20).abs() < 1e-5);
        assert_eq!(turn(edited, true, false, 0.0), regular);
        assert!((turn(edited, false, true, 1.0) / regular - 0.8).abs() < 1e-5);
        edited.restore_aim(true);
        assert_eq!(turn(edited, true, false, 1.0), turn(settings, true, false, 1.0));
    }

    #[test]
    fn sniper_sensitivity_applies_only_while_aiming_a_sniper() {
        let settings = Settings {
            gain_x: 2.0,
            sniper_gain_x: 0.5,
            activation: ActivationMode::AlwaysOn,
            ..raw_settings()
        };
        let turn = |sniper_held: bool, l2: f32| {
            let mut pad = Tracker::new(ImuCalibration::default(), settings);
            let ctx = SampleContext { weapon_held: true, sniper_held, ..Default::default() };
            let t0 = Instant::now();
            let t1 = t0 + Duration::from_millis(4);
            pad.sample_sony_with_context(Sony::DualShock4, &ds4_usb(0, -160, 0, 0), false, l2, false, ctx, t0);
            let mut m = pad
                .sample_sony_with_context(Sony::DualShock4, &ds4_usb(0, -160, 0, 750), false, l2, false, ctx, t1)
                .unwrap();
            m.drain(t1)[0].to_degrees()
        };
        assert!((turn(true, 1.0) - 0.02).abs() < 1e-5);
        assert!((turn(false, 1.0) - 0.08).abs() < 1e-5);
        assert!((turn(true, 0.0) - 0.08).abs() < 1e-5);
    }

    #[test]
    fn ds4_usb_and_bt_report_layouts_match() {
        let mut pad = Tracker::new(ImuCalibration::default(), raw_settings());
        let t0 = Instant::now();
        assert!(pad.sample_sony(Sony::DualShock4, &ds4_usb(0, -160, 0, 0), false, 1.0, false, t0).is_some());
        let t1 = t0 + Duration::from_millis(4);
        let mut m = pad.sample_sony(Sony::DualShock4, &ds4_usb(0, -160, 0, 750), false, 1.0, false, t1).unwrap();
        assert!((m.drain(t1)[0].to_degrees() - 0.04).abs() < 1e-5);

        let usb = ds4_usb(0, -160, 0, 1500);
        let mut bt = vec![0x11, 0xC0, 0x00];
        bt.extend(&usb[1..]);
        let t2 = t1 + Duration::from_millis(4);
        let mut m_bt = pad.sample_sony(Sony::DualShock4, &bt, true, 1.0, false, t2).unwrap();
        assert!((m_bt.drain(t2)[0].to_degrees() - 0.04).abs() < 1e-5);
    }

    #[test]
    fn driving_r3_toggle_and_passenger_l2_hold() {
        let mut pad = Tracker::new(ImuCalibration::default(), raw_settings());
        let t0 = Instant::now();
        let r = dualsense_usb(0, -160);
        let drive = SampleContext { in_driving_seat: true, ..Default::default() };
        assert!(pad.sample_sony_with_context(Sony::DualSense, &r, false, 1.0, false, drive, t0).is_none());
        assert!(pad.sample_sony_with_context(Sony::DualSense, &r, false, 0.0, true, drive, t0 + Duration::from_millis(4)).is_some());
        assert!(pad.sample_sony_with_context(Sony::DualSense, &r, false, 0.0, false, drive, t0 + Duration::from_millis(8)).is_some());
        assert!(pad.sample_sony_with_context(Sony::DualSense, &r, false, 0.0, true, drive, t0 + Duration::from_millis(12)).is_none());
        assert!(pad.sample_sony_with_context(Sony::DualSense, &r, false, 0.0, false, SampleContext::default(), t0 + Duration::from_millis(16)).is_none());
        assert!(pad.sample_sony_with_context(Sony::DualSense, &r, false, 1.0, false, SampleContext::default(), t0 + Duration::from_millis(20)).is_some());
    }

    #[test]
    fn player_space_auto_cal_and_accel() {
        let mut pad = Tracker::new(
            ImuCalibration::default(),
            Settings {
                smoothing_ms: 0.0,
                tightening_dps: 0.0,
                deadzone_dps: 0.0,
                aim_profile: crate::config::AimProfile::Custom,
                accel_max: 3.0,
                accel_min_dps: 10.0,
                accel_max_dps: 50.0,
                space: GyroSpace::Player,
                auto_calibrate: true,
                ..Settings::default()
            },
        );
        let t0 = Instant::now();
        for step in 0..320 {
            let now = t0 + Duration::from_millis(step * 4);
            assert!(pad.sample_sdl_ts([0.0, 2.0_f32.to_radians(), 0.0], Some([0.0, STANDARD_GRAVITY, 0.0]), (step + 1) * 4_000_000, 0.0, false, now).is_none());
        }
        assert!(pad.stillness.bias[1] > 0.8);
    }

    #[test]
    fn l2_and_weapon_requires_both_even_when_the_game_reports_vehicle_aim() {
        let mut pad = Tracker::new(ImuCalibration::default(), Settings {
            activation: ActivationMode::L2AndWeapon, ..raw_settings()
        });
        let now = Instant::now();
        for vehicle_aim in [false, true] {
            for weapon_detection_ready in [false, true] {
                for weapon_held in [false, true] {
                    let ctx = SampleContext { vehicle_aim, weapon_detection_ready, weapon_held, ..Default::default() };
                    assert!(!pad.update_activation(0.0, false, ctx, now), "{ctx:?}");
                    assert_eq!(pad.update_activation(1.0, false, ctx, now), weapon_detection_ready && weapon_held, "{ctx:?}");
                }
            }
        }

        let driver = SampleContext { in_driving_seat: true, ..Default::default() };
        assert!(pad.update_activation(0.0, true, driver, now));
        assert!(pad.update_activation(0.0, false, driver, now));
    }

    #[test]
    fn l2_or_weapon_still_accepts_either_input_and_passenger_aim() {
        let mut pad = Tracker::new(ImuCalibration::default(), Settings {
            activation: ActivationMode::L2OrWeapon, ..raw_settings()
        });
        let now = Instant::now();
        let ctx = SampleContext { weapon_detection_ready: true, ..Default::default() };
        assert!(!pad.update_activation(0.0, false, ctx, now));
        assert!(pad.update_activation(1.0, false, ctx, now));
        assert!(pad.update_activation(0.0, false, SampleContext { weapon_held: true, ..ctx }, now));
        assert!(pad.update_activation(0.0, false, SampleContext { vehicle_aim: true, ..ctx }, now));
    }

    #[test]
    fn l2_and_weapon_stops_on_release_or_holster_and_keeps_trigger_hysteresis() {
        let mut pad = Tracker::new(ImuCalibration::default(), Settings {
            activation: ActivationMode::L2AndWeapon, ..raw_settings()
        });
        let report = dualsense_usb(0, -160);
        let mut now = Instant::now();
        let mut active = |l2, weapon_held| {
            now += Duration::from_millis(4);
            let ctx = SampleContext { weapon_detection_ready: true, weapon_held, ..Default::default() };
            pad.sample_sony_with_context(Sony::DualSense, &report, false, l2, false, ctx, now).is_some()
        };
        let partial = (START_L2 + STOP_L2) / 2.0;
        assert!(!active(partial, true));
        assert!(active(1.0, true));
        assert!(active(partial, true));
        assert!(!active(0.0, true));
        assert!(active(1.0, true));
        assert!(!active(1.0, false));
        assert!(!active(partial, true));
    }

    #[test]
    fn touch_gate_and_steering_suspend_gyro_aiming() {
        let mut pad = Tracker::new(
            ImuCalibration::default(),
            Settings { touch_gate: crate::config::TouchGate::WhileTouched, ..raw_settings() },
        );
        let t0 = Instant::now();
        let r = dualsense_usb(0, -160);
        // Without touch: paused (ratcheting).
        assert!(pad.sample_sony_with_context(Sony::DualSense, &r, false, 1.0, false, SampleContext { touched: false, ..Default::default() }, t0).is_none());
        // With touch: active.
        assert!(pad.sample_sony_with_context(Sony::DualSense, &r, false, 1.0, false, SampleContext { touched: true, ..Default::default() }, t0 + Duration::from_millis(4)).is_some());
        // While driving with gyro steering live: gyro aiming pauses cleanly.
        assert!(pad.sample_sony_with_context(Sony::DualSense, &r, false, 1.0, true, SampleContext { in_driving_seat: true, touched: true, steering_live: true, ..Default::default() }, t0 + Duration::from_millis(8)).is_none());
    }

    #[test]
    fn ds4_stuck_or_mismatched_timestamp_falls_back_to_host_clock() {
        // Stuck non-zero DS4 timestamp must not freeze motion forever.
        let mut stuck = Tracker::new(ImuCalibration::default(), raw_settings());
        let t0 = Instant::now();
        let mut total_deg = 0.0_f32;
        for step in 0..80_u64 {
            let now = t0 + Duration::from_millis(step * 4);
            if let Some(mut m) = stuck.sample_sony(Sony::DualShock4, &ds4_usb(0, -160, 0, 1234), false, 1.0, false, now) {
                total_deg += m.drain(now)[0].to_degrees();
            }
        }
        assert!(stuck.take_ts_fallback_warning().is_some());
        assert!(stuck.is_ts_untrusted());
        assert!(total_deg > 2.0, "expected host-clock motion, got {total_deg}");

        // Wildly wrong-rate DS4 timestamp (1 kHz instead of 187.5 kHz) must fall back cleanly.
        let mut wrong_rate = Tracker::new(ImuCalibration::default(), raw_settings());
        let mut late_deg = 0.0_f32;
        for step in 0..200_u64 {
            let now = t0 + Duration::from_millis(step * 4);
            let bogus_tick = (step * 4) as u16;
            if let Some(mut m) =
                wrong_rate.sample_sony(Sony::DualShock4, &ds4_usb(0, -160, 0, bogus_tick), false, 1.0, false, now)
                && step >= 150
            {
                late_deg += m.drain(now)[0].to_degrees();
            }
        }
        assert!(wrong_rate.take_ts_fallback_warning().is_some());
        // 50 steps * 4 ms * 10 deg/s = 2.0 deg
        assert!((late_deg - 2.0).abs() < 0.05, "expected ~2.0 deg, got {late_deg}");
    }

    #[test]
    fn slow_healthy_bt_intervals_stay_trusted() {
        // 40 Hz (25 ms) healthy DualSense BT stream: hw_dt == host_dt == 25 ms (< MAX_AGE),
        // even though integration step clamps to MAX_STEP (12 ms). Must NOT trigger fallback.
        let mut ds = Tracker::new(ImuCalibration::default(), raw_settings());
        let t0 = Instant::now();
        for step in 0..40_u64 {
            let now = t0 + Duration::from_millis(step * 25);
            let mut pkt = dualsense_usb(0, -160);
            let tick = (step as u32).wrapping_mul(75_000); // 25 ms * 3 MHz
            pkt[28..32].copy_from_slice(&tick.to_le_bytes());
            let _ = ds.sample_sony(Sony::DualSense, &pkt, false, 1.0, false, now);
        }
        assert!(!ds.is_ts_untrusted());
        assert!(ds.take_ts_fallback_warning().is_none());

        // 40 Hz (25 ms) healthy DS4 stream (25 ms * 187.5 kHz = 4687.5 ticks).
        let mut ds4 = Tracker::new(ImuCalibration::default(), raw_settings());
        for step in 0..40_u64 {
            let now = t0 + Duration::from_millis(step * 25);
            let tick = ((step * 4688) & 0xffff) as u16;
            let _ = ds4.sample_sony(Sony::DualShock4, &ds4_usb(0, -160, 0, tick), false, 1.0, false, now);
        }
        assert!(!ds4.is_ts_untrusted());
        assert!(ds4.take_ts_fallback_warning().is_none());
    }

    #[test]
    fn consistent_slow_hardware_clock_is_calibrated_without_host_fallback() {
        // Third-party DS4-mode pads (~0.54x) and Bluetooth Switch Pro evdev IMU
        // (~0.30x) run a consistent but slow hardware clock. Scaling the hardware
        // delta avoids the jitter of host-clock fallback while keeping true rate.
        for (rate, name) in [(0.54_f32, "ds4-clone"), (0.30_f32, "switch-pro-bt")] {
            let mut tracker = Tracker::new(ImuCalibration::default(), raw_settings());
            let t0 = Instant::now();
            for step in 0..200_u64 {
                let now = t0 + Duration::from_millis(step * 4);
                let sensor_ns = ((step as f32 * 4_000_000.0 * rate) as u64).max(1);
                let _ = tracker.sample_sdl_ts(
                    [0.0, 10.0_f32.to_radians(), 0.0],
                    Some([0.0, STANDARD_GRAVITY, 0.0]),
                    sensor_ns,
                    1.0,
                    false,
                    now,
                );
            }
            assert!(!tracker.is_ts_untrusted(), "{name} should be calibrated, not untrusted");
            assert!(tracker.take_ts_fallback_warning().is_none(), "{name} should not warn about host-clock fallback");
            let mut total_deg = 0.0_f32;
            for step in 200..300_u64 {
                let now = t0 + Duration::from_millis(step * 4);
                let sensor_ns = ((step as f32 * 4_000_000.0 * rate) as u64).max(1);
                if let Some(mut m) = tracker.sample_sdl_ts(
                    [0.0, 10.0_f32.to_radians(), 0.0],
                    Some([0.0, STANDARD_GRAVITY, 0.0]),
                    sensor_ns,
                    1.0,
                    false,
                    now,
                ) {
                    total_deg += m.drain(now)[0].to_degrees().abs();
                }
            }
            // 100 samples * 4 ms * 10 deg/s = 4.0 deg.
            assert!((total_deg - 4.0).abs() < 0.1, "{name}: got {total_deg}");
        }
    }

    #[test]
    fn three_sample_evdev_bursts_keep_the_hardware_clock_trusted() {
        // hid-nintendo delivers 3 IMU samples per read; even if host_dt is 0 for
        // samples 2 and 3, their hardware time must enter the health window or a
        // healthy 1.0x clock looks like 0.33x and gets scaled ~3x too fast.
        let mut tracker = Tracker::new(ImuCalibration::default(), raw_settings());
        let t0 = Instant::now();
        let mut total_deg = 0.0_f32;
        for read in 0..120_u64 {
            let now = t0 + Duration::from_millis(read * 12);
            for sample in 0..3_u64 {
                let sensor_ns = (read * 3 + sample + 1) * 4_000_000;
                if let Some(mut m) = tracker.sample_sdl_ts(
                    [0.0, 10.0_f32.to_radians(), 0.0],
                    Some([0.0, STANDARD_GRAVITY, 0.0]),
                    sensor_ns,
                    1.0,
                    false,
                    now,
                ) {
                    total_deg += m.drain(now)[0].to_degrees().abs();
                }
            }
        }
        assert!(!tracker.is_ts_untrusted());
        assert_eq!(tracker.ts_health.effective_scale(), 1.0);
        assert!(tracker.take_ts_fallback_warning().is_none());
        // 360 samples * 4 ms * 10 deg/s = 14.4 deg.
        assert!((total_deg - 14.4).abs() < 0.2, "got {total_deg}");
    }

    #[test]
    fn fast_and_erratic_hardware_clocks_fall_back_to_host_clock() {
        let t0 = Instant::now();

        // A 10x-fast clock (correction 0.1) must not be clamped into service.
        let mut fast = Tracker::new(ImuCalibration::default(), raw_settings());
        let mut fast_deg = 0.0_f32;
        for step in 0..200_u64 {
            let now = t0 + Duration::from_millis(step * 4);
            let sensor_ns = (step + 1) * 40_000_000;
            if let Some(mut m) = fast.sample_sdl_ts(
                [0.0, 10.0_f32.to_radians(), 0.0],
                Some([0.0, STANDARD_GRAVITY, 0.0]),
                sensor_ns,
                1.0,
                false,
                now,
            ) && step >= 150
            {
                fast_deg += m.drain(now)[0].to_degrees().abs();
            }
        }
        assert!(fast.is_ts_untrusted(), "fast clock must fall back");
        assert!(fast.take_ts_fallback_warning().is_some());
        // After fallback, 50 steps * 4 ms * 10 deg/s = 2.0 deg.
        assert!((fast_deg - 2.0).abs() < 0.1, "got {fast_deg}");

        // A clock that jumps between 0.5x and 2.0x each window is erratic.
        let mut erratic = Tracker::new(ImuCalibration::default(), raw_settings());
        let mut ns = 0_u64;
        for step in 0..400_u64 {
            let now = t0 + Duration::from_millis(step * 4);
            let rate = if (step / 63) % 2 == 0 { 0.5 } else { 2.0 };
            ns += (4_000_000.0 * rate) as u64;
            let _ = erratic.sample_sdl_ts(
                [0.0, 10.0_f32.to_radians(), 0.0],
                Some([0.0, STANDARD_GRAVITY, 0.0]),
                ns,
                1.0,
                false,
                now,
            );
        }
        assert!(erratic.is_ts_untrusted(), "erratic clock must fall back");
        assert!(erratic.take_ts_fallback_warning().is_some());
    }

    #[test]
    fn calibration_near_the_ratio_boundary_does_not_oscillate() {
        let mut tracker = Tracker::new(ImuCalibration::default(), raw_settings());
        let t0 = Instant::now();
        let mut ns = 0_u64;
        let mut scales = Vec::new();
        for step in 0..750_u64 {
            let now = t0 + Duration::from_millis(step * 4);
            let rate = if (step / 63) % 2 == 0 { 0.52 } else { 0.57 };
            ns += (4_000_000.0 * rate) as u64;
            let _ = tracker.sample_sdl_ts(
                [0.0, 10.0_f32.to_radians(), 0.0],
                Some([0.0, STANDARD_GRAVITY, 0.0]),
                ns,
                1.0,
                false,
                now,
            );
            if step >= 400 && step % 63 == 0 {
                scales.push(tracker.ts_health.effective_scale());
            }
        }
        assert!(!tracker.is_ts_untrusted(), "health: {:?}", tracker.ts_health);
        assert!(tracker.take_ts_fallback_warning().is_none());
        assert!(scales.len() >= 5, "{scales:?}");
        assert!(scales.windows(2).all(|w| (w[0] - w[1]).abs() < 1e-4), "calibration must stay stable: {scales:?}");
        let mut total_deg = 0.0_f32;
        for step in 750..850_u64 {
            let now = t0 + Duration::from_millis(step * 4);
            let rate = if (step / 63) % 2 == 0 { 0.52 } else { 0.57 };
            ns += (4_000_000.0 * rate) as u64;
            if let Some(mut m) = tracker.sample_sdl_ts(
                [0.0, 10.0_f32.to_radians(), 0.0],
                Some([0.0, STANDARD_GRAVITY, 0.0]),
                ns,
                1.0,
                false,
                now,
            ) {
                total_deg += m.drain(now)[0].to_degrees().abs();
            }
        }
        // 100 samples * 4 ms * 10 deg/s = 4.0 deg.
        assert!((total_deg - 4.0).abs() < 0.2, "got {total_deg}");
    }
}
