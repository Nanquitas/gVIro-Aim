// SPDX-License-Identifier: GPL-3.0-or-later
//! Match small on-screen movements as optics narrow the camera. The VISE
//! script tick owns native calls. The camera thread only reads the result.

use crate::config::{AFTERMATH_LEVELS, AimMultipliers, CONVERT_LEVELS};
use std::sync::atomic::{AtomicU64, Ordering};

// Typical unzoomed pistol ADS in Native, in the same units as the rendered FOV.
const REFERENCE_FOV: f32 = 43.5;
const MAX_AGE_MS: u32 = 150;
static SAMPLE: AtomicU64 = AtomicU64::new(0);

fn target(fov: f32, percent: f32) -> Option<f32> {
    if !(0.5..REFERENCE_FOV).contains(&fov) || !(0.0..=100.0).contains(&percent) || percent == 0.0 {
        return None;
    }
    // At the center of a perspective projection, screen travel for a small
    // rotation is proportional to angle / tan(FOV / 2).
    let ratio = (0.5 * fov.to_radians()).tan() / (0.5 * REFERENCE_FOV.to_radians()).tan();
    Some(1.0 + (ratio - 1.0) * (percent / 100.0))
}

// Settled minimum zoom, measured in Native. A fixed optic may have the
// same field of view, so VISE identifies the mounted part first.
const AFTERMATH_WIDE: f32 = 18.18055;
const CONVERT_WIDE: f32 = 11.66253;

pub(crate) fn aftermath_gain(gains: &AimMultipliers, fov: f32) -> f32 {
    zoom_gain(&gains.zoom_3_9, &AFTERMATH_LEVELS, AFTERMATH_WIDE, fov)
}

pub(crate) fn convert_gain(gains: &AimMultipliers, fov: f32) -> f32 {
    zoom_gain(&gains.zoom_4_12, &CONVERT_LEVELS, CONVERT_WIDE, fov)
}

/// Match the rendered image to the optic's nominal scale. Further input
/// past the optical limit must leave the gain fixed.
fn zoom_gain<const N: usize>(points: &[f32; N], levels: &[f32; N], wide: f32, fov: f32) -> f32 {
    if !(0.5..180.0).contains(&fov) { return 1.0; }
    let size = (0.5 * wide.to_radians()).tan() / (0.5 * fov.to_radians()).tan();
    crate::config::interpolate_zoom(points, levels, size)
}

#[derive(Default)]
pub(crate) struct Shoulder {
    weapon: u32,
    start_ms: u32,
    previous_ms: u32,
    baseline: Option<f32>,
}

impl Shoulder {
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }

    /// The normal shoulder FOV varies with the weapon and attachments.
    /// Ignore the initial camera move, then use its widest settled angle.
    pub(crate) fn gain(&mut self, weapon: u32, ms: u32, fov: f32, gains: &AimMultipliers) -> f32 {
        if self.weapon != weapon || ms.wrapping_sub(self.previous_ms) > MAX_AGE_MS {
            *self = Self { weapon, start_ms: ms, previous_ms: ms, baseline: None };
        }
        self.previous_ms = ms;
        if ms.wrapping_sub(self.start_ms) < 350 {
            return gains.shoulder;
        }
        let base = self.baseline.unwrap_or(fov).max(fov);
        self.baseline = Some(base);
        // Full shoulder zoom narrowed the camera by 9.8-12.8 degrees in Native.
        // Leave the first degree for camera sway and blend through the transition.
        let weight = ((base - fov - 1.0) / 8.5).clamp(0.0, 1.0);
        gains.shoulder + weight * (gains.close_shoulder - gains.shoulder)
    }
}

// One coherent frame for the camera thread: timestamp, automatic ceiling
// (zero means no ceiling), then a manual multiplier in unsigned Q2.14.
const GAIN_UNIT: f32 = 16384.0;

pub(crate) fn publish(fov: Option<f32>, percent: f32, manual: f32, ms: u32) {
    let Some(fov) = fov.filter(|f| (0.5..180.0).contains(f)) else { return clear() };
    let cap = target(fov, percent).map_or(0, |x| (x * 65535.0).round() as u16);
    let gain = if manual.is_finite() { manual.clamp(0.25, 2.25) } else { 1.0 };
    let sample = (u64::from(ms) << 32) | (u64::from(cap) << 16) | (gain * GAIN_UNIT).round() as u64;
    SAMPLE.store(sample, Ordering::Release);
}

pub(crate) fn clear() {
    SAMPLE.store(0, Ordering::Release);
}

pub(crate) fn matched_zoom(native: [f32; 2], ms: u32) -> [f32; 2] {
    let sample = SAMPLE.load(Ordering::Acquire);
    if sample == 0 || ms.wrapping_sub((sample >> 32) as u32) > MAX_AGE_MS {
        return native;
    }
    let cap = (sample >> 16) as u16;
    let ceiling = if cap == 0 { f32::INFINITY } else { f32::from(cap) / 65535.0 };
    let manual = f32::from(sample as u16) / GAIN_UNIT;
    // Keep any stronger native reduction, then allow an explicit user boost.
    native.map(|axis| axis.min(ceiling) * manual)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn continuous_zoom_hits_every_level_and_blends_both_ways() {
        fn check<const N: usize>(levels: &[f32; N], wide: f32, narrow: f32) {
            let curve = std::array::from_fn(|i| if i % 2 == 0 { 0.5 } else { 1.5 });
            let sample = |fov| zoom_gain(&curve, levels, wide, fov);
            let fov = |size: f32| 2.0 * ((wide.to_radians() * 0.5).tan() / size).atan().to_degrees();
            for (i, &size) in levels.iter().enumerate() {
                assert!((sample(fov(size)) - curve[i]).abs() < 0.00001);
                if i > 0 {
                    let middle = (levels[i - 1] + size) * 0.5;
                    assert!((sample(fov(middle)) - 1.0).abs() < 0.00001);
                }
            }
            assert!((sample(narrow) - curve[N - 1]).abs() < 0.00001);
            assert_eq!(sample(narrow - 0.5), curve[N - 1]);
            assert_eq!(sample(wide + 5.0), curve[0]);
            for invalid in [f32::NAN, f32::INFINITY, 0.0, 180.0] {
                assert_eq!(sample(invalid), 1.0);
            }
        }
        // Halfway through the useful image range is 6x or 8x respectively.
        assert!((AFTERMATH_LEVELS[3] - 1.566666).abs() < 0.00001);
        assert!((CONVERT_LEVELS[4] - 1.669446).abs() < 0.00001);
        check(&AFTERMATH_LEVELS, AFTERMATH_WIDE, 8.57831);
        check(&CONVERT_LEVELS, CONVERT_WIDE, 5.00046);
    }

    #[test]
    fn shoulder_zoom_ignores_draw_animation_and_resets_on_weapon_change_or_gap() {
        let gains = AimMultipliers { shoulder: 1.15, close_shoulder: 0.8, ..Default::default() };
        let mut view = Shoulder::default();
        for (ms, fov) in [(0, 49.0), (100, 42.0), (200, 36.0), (300, 35.05), (400, 35.05), (500, 35.1)] {
            assert_eq!(view.gain(1, ms, fov, &gains), gains.shoulder);
        }
        let partial = view.gain(1, 565, 30.0, &gains);
        assert!(partial > gains.close_shoulder && partial < gains.shoulder);
        assert_eq!(view.gain(1, 625, 22.36, &gains), gains.close_shoulder);
        assert_eq!(view.gain(1, 655, 35.05, &gains), gains.shoulder);
        assert_eq!(view.gain(2, 690, 24.0, &gains), gains.shoulder);
        assert_eq!(view.gain(2, 1500, 22.0, &gains), gains.shoulder);
    }

    #[test]
    fn small_turns_match_at_measured_zoom_levels() {
        let reference = (0.5 * REFERENCE_FOV.to_radians()).tan();
        for fov in [32.44, 23.48, 18.18, 11.66, 4.0] {
            let gain = target(fov, 100.0).unwrap();
            let screen = gain / (0.5 * fov.to_radians()).tan();
            assert!((screen * reference - 1.0).abs() < 1e-5);
            assert!((target(fov, 50.0).unwrap() - (1.0 + gain) / 2.0).abs() < 1e-6);
        }
        for fov in [0.0, f32::NAN, f32::INFINITY, 50.0, REFERENCE_FOV] {
            assert_eq!(target(fov, 100.0), None);
        }
        assert_eq!(target(18.18, 0.0), None);
    }

    #[test]
    fn ignore_missing_or_stale_camera_data_and_keep_existing_reductions() {
        let native = [1.0, 0.2];
        publish(Some(18.18), 100.0, 1.0, u32::MAX - 30);
        let [x, y] = matched_zoom(native, 5);
        assert!((0.39..0.41).contains(&x));
        assert_eq!(y, native[1]);
        assert_eq!(matched_zoom(native, 125), native);
        publish(Some(18.18), 100.0, 1.5, 125);
        let [x, y] = matched_zoom(native, 125);
        assert!((x - 0.6015).abs() < 0.001 && (y - 0.3).abs() < 0.0001);
        publish(Some(44.0), 0.0, 0.75, 125);
        assert_eq!(matched_zoom([1.0, 2.0], 125), [0.75, 1.5]);
        publish(None, 100.0, 1.25, 125);
        assert_eq!(matched_zoom(native, 125), native);
        clear();
    }
}
