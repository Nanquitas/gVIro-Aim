// SPDX-License-Identifier: GPL-3.0-or-later
//! Speed-dependent gyro response from immutable, offline measurements.

use std::time::{Duration, Instant};

use crate::steering::VehicleMode;

mod fleet;
use fleet::{CURVES, speeds};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Vehicle {
    pub entity: [u64; 2],
    pub mode: VehicleMode,
    pub model: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Family {
    Car = 0,
    Motorcycle = 1,
    Bicycle = 2,
    Quad = 3,
    Boat = 4,
    Watercraft = 5,
    Plane = 6,
    Helicopter = 7,
}

impl Family {
    pub(crate) fn for_mode(mode: VehicleMode) -> Self {
        match mode {
            VehicleMode::Car => Self::Car,
            VehicleMode::Motorcycle => Self::Motorcycle,
            VehicleMode::Quad => Self::Quad,
            VehicleMode::Bicycle => Self::Bicycle,
            VehicleMode::Boat => Self::Boat,
            VehicleMode::Watercraft => Self::Watercraft,
            VehicleMode::Plane => Self::Plane,
            VehicleMode::Helicopter => Self::Helicopter,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Tuning {
    pub gain_delta: f32,
    pub smoothing_s: f32,
}

#[derive(Default)]
pub(crate) struct Adaptation {
    seat: Option<Seat>,
}

struct Seat {
    vehicle: Vehicle,
    road_geometry: Option<RoadGeometry>,
    control_speed: Option<(Instant, f32)>,
    curves: [Option<&'static Curve>; 2],
}

struct RoadGeometry {
    wheelbase_log: f32,
    mass_log: f32,
}

// A curve exists only for a measured model and axis. A missing point falls
// back to the geometry estimate for cars or the unmodified profile elsewhere.
struct Curve {
    model: u64,
    family: Family,
    axis: usize,
    points: &'static [Option<Tuning>],
}

const fn point(gain_delta: f32, smoothing_ms: u8) -> Option<Tuning> {
    Some(Tuning { gain_delta, smoothing_s: smoothing_ms as f32 / 1000.0 })
}

fn curve(model: u64, family: Family, axis: usize) -> Option<&'static Curve> {
    let i = CURVES.binary_search_by_key(&(model, axis), |row| (row.model, row.axis)).ok()?;
    (CURVES[i].family == family).then_some(&CURVES[i])
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ResponseSource {
    #[default]
    Disabled,
    MissingSpeed,
    Profile,
    Geometry,
    Measured,
    Blended,
}

#[derive(Clone, Copy)]
struct SpeedBlend {
    lower: usize,
    upper: usize,
    share: f32,
    edge: f32,
}

impl SpeedBlend {
    fn new(family: Family, speed: f32) -> Self {
        let centres = speeds(family);
        let range = centres.partition_point(|centre| *centre < speed);
        let lower = range.saturating_sub(1);
        let upper = range.min(centres.len() - 1);
        let (share, edge) = if lower == upper {
            let neighbor = if lower == 0 { 1 } else { lower - 1 };
            let width = (centres[lower] - centres[neighbor]).abs();
            (0.0, 1.0 - smoothstep((speed - centres[lower]).abs() / width))
        } else {
            (smoothstep((speed - centres[lower]) / (centres[upper] - centres[lower])), 1.0)
        };
        Self { lower, upper, share, edge }
    }

    fn weights(self) -> [(usize, f32); 2] {
        [(self.lower, (1.0 - self.share) * self.edge), (self.upper, self.share * self.edge)]
    }
}

pub(crate) fn smoothstep(value: f32) -> f32 {
    let value = value.clamp(0.0, 1.0);
    value * value * (3.0 - 2.0 * value)
}

fn road_prior(geometry: &RoadGeometry, speed: f32) -> f32 {
    // Each row gives km/h, the exponents on wheelbase / 3.1 m and mass /
    // 1700 kg, and the weight of the gain prior. The geometry comes from
    // Native wheel bones and entity mass. Use wheelbases from 1.4 to 6.8 m
    // and bound the mass multiplier to 0.90–1.12.
    // The Native fleet runs used paired stable forward turns and discarded
    // collisions and obstructions. Response was yaw radians per metre per
    // unit of stick input. The holdout compared a family-only reference
    // against wheelbase and wheelbase-plus-mass fits on unseen road models.
    // Wheelbase improved errors through 145 km/h. At 210 km/h it improved
    // the median slightly and worsened the 90th percentile.
    // Taper the prior to zero by 190 km/h.
    const ROAD_GEOMETRY: [(f32, [f32; 3]); 7] = [
        (8.0, [0.80, 0.13, 0.0]),
        (16.0, [0.80, 0.13, 1.0]),
        (36.0, [0.66, 0.22, 1.0]),
        (60.0, [1.15, 0.0, 0.80]),
        (95.0, [0.93, 0.0, 0.55]),
        (145.0, [0.76, 0.0, 0.25]),
        (190.0, [0.76, 0.0, 0.0]),
    ];
    let Some([lower, upper]) =
        ROAD_GEOMETRY.windows(2).find(|bands| (bands[0].0..bands[1].0).contains(&speed))
    else {
        return 0.0;
    };
    let blend = smoothstep((speed - lower.0) / (upper.0 - lower.0));
    let [wheelbase, mass, weight] = std::array::from_fn(|i| lower.1[i] + (upper.1[i] - lower.1[i]) * blend);
    let mass = (mass * geometry.mass_log).clamp(0.90_f32.ln(), 1.12_f32.ln());
    weight * (wheelbase * geometry.wheelbase_log + mass).exp_m1().clamp(-0.25, 0.30)
}

impl Adaptation {
    pub(crate) fn select(&mut self, vehicle: Vehicle) -> bool {
        if self.seat.as_ref().is_some_and(|seat| seat.vehicle == vehicle) {
            return false;
        }
        let family = Family::for_mode(vehicle.mode);
        self.seat = Some(Seat {
            vehicle, road_geometry: None, control_speed: None,
            curves: std::array::from_fn(|axis| curve(vehicle.model, family, axis)),
        });
        true
    }

    pub(crate) fn set_road_geometry(&mut self, metres: Option<f32>, mass_kg: Option<f32>) {
        if let Some(seat) = self.seat.as_mut() {
            let mass_log = mass_kg.filter(|kg| *kg > 0.0 && kg.is_finite())
                .map_or(0.0, |kg| kg.ln() - 1700.0_f32.ln());
            seat.road_geometry = metres.filter(|value| (1.4..=6.8).contains(value))
                .map(|wheelbase| RoadGeometry { wheelbase_log: (wheelbase / 3.1).ln(), mass_log });
        }
    }

    pub(crate) fn pause(&mut self) {
        if let Some(seat) = self.seat.as_mut() {
            seat.control_speed = None;
        }
    }

    pub(crate) fn leave(&mut self) {
        self.seat = None;
    }

    pub(crate) fn control_speed(&mut self, now: Instant, speed: Option<f32>) -> Option<f32> {
        let seat = self.seat.as_mut()?;
        let last = seat.control_speed.take();
        let current = speed.filter(|value| value.is_finite() && *value >= 0.0)?;
        let filtered = last.map_or(current, |(at, previous)| {
            let gap = now.saturating_duration_since(at);
            if gap > Duration::from_millis(250) || (current - previous).abs() >= 35.0 {
                current
            } else {
                let blend = 1.0 - (-gap.as_secs_f32() / 0.16).exp();
                previous + blend * (current - previous)
            }
        });
        seat.control_speed = Some((now, filtered));
        Some(filtered)
    }

    pub(crate) fn response(&self, speed: f32, strength: f32) -> ([Tuning; 2], [ResponseSource; 2]) {
        let mut tuning = [Tuning::default(); 2];
        let mut sources = [ResponseSource::Disabled; 2];
        let Some(seat) = &self.seat else { return (tuning, sources) };
        if !strength.is_finite() || strength <= 0.0 {
            return (tuning, sources);
        }
        if !speed.is_finite() || speed < 0.0 {
            return (tuning, [ResponseSource::MissingSpeed; 2]);
        }

        let strength = strength.min(1.0);
        let family = Family::for_mode(seat.vehicle.mode);
        let blend = SpeedBlend::new(family, speed);
        let prior = seat.road_geometry.as_ref().map_or(0.0, |base| road_prior(base, speed));
        let axes = if seat.vehicle.mode.is_flight() { 2 } else { 1 };
        for axis in 0..axes {
            let mut gain = prior;
            let mut smoothing = 0.0;
            let mut coverage = 0.0;
            if let Some(curve) = seat.curves[axis] {
                for (band, weight) in blend.weights() {
                    if let Some(sample) = curve.points[band] {
                        // Fade from the fallback to 75% measured gain at a full band.
                        // Smoothing uses only the measured delay, with no geometry term.
                        gain += 0.75 * weight * (sample.gain_delta - prior);
                        smoothing += weight * sample.smoothing_s;
                        coverage += weight;
                    }
                }
            }
            sources[axis] = if coverage >= 1.0 - f32::EPSILON {
                ResponseSource::Measured
            } else if coverage > 0.0 {
                ResponseSource::Blended
            } else if prior != 0.0 {
                ResponseSource::Geometry
            } else {
                ResponseSource::Profile
            };
            tuning[axis] = Tuning { gain_delta: strength * gain, smoothing_s: strength * smoothing };
        }
        (tuning, sources)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vehicle(mode: VehicleMode, id: u64) -> Vehicle {
        Vehicle { entity: [id, 1], mode, model: id }
    }

    #[test]
    fn the_geometry_prior_only_applies_in_the_calibrated_speed_range() {
        let mut response = Adaptation::default();
        response.select(vehicle(VehicleMode::Car, 1));
        response.set_road_geometry(Some(2.63), Some(1565.0));
        let city = response.response(20.0, 1.0).0[0].gain_delta;
        let highway = response.response(95.0, 1.0).0[0].gain_delta;
        assert!(city < -0.11);
        assert!(highway < -0.06 && highway > city);
        let fast_road = response.response(145.0, 1.0).0[0].gain_delta;
        assert!(fast_road < 0.0 && fast_road > highway);
        assert_eq!(response.response(190.0, 1.0).0, [Tuning::default(); 2]);
        response.set_road_geometry(Some(2.63), Some(3000.0));
        assert!(response.response(20.0, 1.0).0[0].gain_delta > city);
        assert_eq!(response.response(95.0, 1.0).0[0].gain_delta, highway);
        assert_eq!(response.response(20.0, 0.0).0, [Tuning::default(); 2]);

        response.select(vehicle(VehicleMode::Car, 2));
        assert_eq!(response.response(20.0, 1.0).0, [Tuning::default(); 2]);
        response.set_road_geometry(Some(3.85), Some(5050.0));
        assert!(response.response(20.0, 1.0).0[0].gain_delta > 0.20);
        response.select(vehicle(VehicleMode::Boat, 3));
        assert_eq!(response.response(20.0, 1.0).0, [Tuning::default(); 2]);
    }

    #[test]
    fn speed_jitter_can_be_filtered_without_carrying_old_vehicle_speed() {
        let mut response = Adaptation::default();
        response.select(vehicle(VehicleMode::Car, 1));
        let now = Instant::now();
        assert_eq!(response.control_speed(now, Some(30.0)), Some(30.0));
        let changed = response.control_speed(now + Duration::from_millis(40), Some(42.0)).unwrap();
        assert!((31.0..34.0).contains(&changed));
        assert_eq!(response.control_speed(now + Duration::from_millis(60), Some(90.0)), Some(90.0));
        response.select(vehicle(VehicleMode::Car, 2));
        assert_eq!(response.control_speed(now + Duration::from_millis(80), Some(15.0)), Some(15.0));
    }

    #[test]
    fn embedded_curves_are_sorted_bounded_and_match_their_family() {
        assert!(!CURVES.is_empty());
        let mut previous = None;
        for row in CURVES {
            let key = (row.model, row.axis);
            assert!(previous.is_none_or(|last| last < key));
            previous = Some(key);
            assert_ne!(row.model, 0);
            assert!(row.axis == 0 || (row.axis == 1 && matches!(row.family, Family::Plane | Family::Helicopter)));
            let bands = speeds(row.family);
            assert!(bands.len() >= 2 && bands.windows(2).all(|pair| pair[0] < pair[1]));
            assert_eq!(row.points.len(), bands.len());
            assert!(row.points.iter().any(Option::is_some));
            for value in row.points.iter().flatten() {
                assert!((-0.32..=0.35).contains(&value.gain_delta));
                assert!((0.0..=0.04).contains(&value.smoothing_s));
            }
        }
    }

    #[test]
    fn changing_vehicles_cannot_change_a_curve_or_leak_it_to_an_unknown_model() {
        let car = CURVES.iter().find(|row| row.family == Family::Car).unwrap();
        let mut response = Adaptation::default();
        let first = vehicle(VehicleMode::Car, car.model);
        response.select(first);
        let original = response.response(36.0, 0.5);
        for mode in [VehicleMode::Boat, VehicleMode::Plane, VehicleMode::Car] {
            response.select(vehicle(mode, 0));
            assert_eq!(response.response(36.0, 0.5).0, [Tuning::default(); 2]);
        }
        response.select(first);
        assert_eq!(response.response(36.0, 0.5), original);
        assert_eq!(response.response(36.0, 0.0).0, [Tuning::default(); 2]);
        assert_eq!(response.response(f32::NAN, 1.0).0, [Tuning::default(); 2]);
        assert!(curve(car.model, Family::Boat, 0).is_none());
    }

    #[test]
    fn every_measured_point_matches_its_axis_and_scales_with_strength() {
        let mut response = Adaptation::default();
        for row in CURVES {
            let mode = match row.family {
                Family::Car => VehicleMode::Car,
                Family::Motorcycle => VehicleMode::Motorcycle,
                Family::Bicycle => VehicleMode::Bicycle,
                Family::Quad => VehicleMode::Quad,
                Family::Boat => VehicleMode::Boat,
                Family::Watercraft => VehicleMode::Watercraft,
                Family::Plane => VehicleMode::Plane,
                Family::Helicopter => VehicleMode::Helicopter,
            };
            response.select(vehicle(mode, row.model));
            for (&speed, &value) in speeds(row.family).iter().zip(row.points) {
                let (tuning, source) = response.response(speed, 1.0);
                let half = response.response(speed, 0.5).0[row.axis];
                let axis = tuning[row.axis];
                if let Some(point) = value {
                    assert_eq!(source[row.axis], ResponseSource::Measured);
                    assert_eq!(axis.gain_delta, 0.75 * point.gain_delta);
                    assert_eq!(axis.smoothing_s, point.smoothing_s);
                } else {
                    assert_eq!(source[row.axis], ResponseSource::Profile);
                    assert_eq!(axis, Tuning::default());
                }
                assert_eq!(half.gain_delta, axis.gain_delta * 0.5);
                assert_eq!(half.smoothing_s, axis.smoothing_s * 0.5);
            }
        }
    }

    #[test]
    fn speed_jitter_near_a_band_boundary_cannot_trigger_a_step() {
        let mut response = Adaptation::default();
        for row in CURVES.iter().filter(|row| row.family == Family::Car) {
            response.select(vehicle(VehicleMode::Car, row.model));
            for speed in [16.0, 19.9, 36.0, 60.0, 95.0, 145.0, 210.0, 250.0] {
                let a = response.response(speed, 1.0).0[0];
                let b = response.response(speed + 0.04, 1.0).0[0];
                assert!((a.gain_delta - b.gain_delta).abs() < 0.002);
                assert!((a.smoothing_s - b.smoothing_s).abs() < 0.0002);
            }
            assert_eq!(response.response(290.0, 1.0).0, [Tuning::default(); 2]);
        }
    }

    #[test]
    fn missing_bands_fade_to_the_profile_without_affecting_the_other_axis() {
        static PITCH: Curve = Curve {
            model: 42, family: Family::Plane, axis: 1,
            points: &[None, point(0.20, 20), None, None, None, None],
        };
        let mut response = Adaptation::default();
        response.select(vehicle(VehicleMode::Plane, 42));
        response.seat.as_mut().unwrap().curves = [None, Some(&PITCH)];
        let (values, src) = response.response(120.0, 0.5);
        assert_eq!(values[0], Tuning::default());
        assert_eq!(src, [ResponseSource::Profile, ResponseSource::Measured]);
        assert!((values[1].gain_delta - 0.075).abs() < 1e-6);
        assert_eq!(values[1].smoothing_s, 0.010);
        let (half, src) = response.response(140.0, 0.5);
        assert_eq!(src[1], ResponseSource::Blended);
        assert_eq!(half[1].gain_delta, values[1].gain_delta / 2.0);
        assert_eq!(half[1].smoothing_s, 0.005);
        assert_eq!(response.response(160.0, 1.0).0, [Tuning::default(); 2]);
    }
}
