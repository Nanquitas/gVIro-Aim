// SPDX-License-Identifier: GPL-3.0-or-later
//! Replays the decimated HID and Native stick streams from a local capture.

use super::{Settings, Tilt};
use crate::config::{SteeringMode, SteeringProfile};
use crate::hook::vehicle::{car_axis, car_softening, low_speed_weight, LowSpeedGyro};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::time::{Duration, Instant};

fn rows(path: &Path) -> impl Iterator<Item = Vec<String>> + use<> {
    BufReader::new(File::open(path).unwrap())
        .lines()
        .skip(1)
        .map(|line| line.unwrap().split(',').map(str::to_owned).collect())
}

fn value(row: &[String], index: usize) -> f32 {
    row[index].parse().unwrap()
}

struct PoseSample {
    time: u64,
    recorded: f32,
    angle: f32,
    wheel_weight: f32,
}

fn replay_pose(path: &Path, mode: SteeringMode) -> Vec<PoseSample> {
    let settings = Settings {
        steering: true, steering_mode: mode, steering_profile: SteeringProfile::Balanced, ..Settings::default()
    };
    let mut tilt = Tilt::from_settings(settings);
    let mut previous = None::<(u64, u32, u32)>;
    let mut trace = Vec::new();
    for row in rows(&path.join("sensors.csv")).filter(|row| row[20] == "1") {
        let time: u64 = row[0].parse().unwrap();
        let tick: u32 = row[3].parse().unwrap();
        let recenter: u32 = row[29].parse().unwrap();
        let up = [value(&row, 21), value(&row, 22), value(&row, 23)];
        let gyro = [value(&row, 8), value(&row, 9), value(&row, 10)];
        let accel = [value(&row, 11), value(&row, 12), value(&row, 13)];
        let angle = value(&row, 24);
        if let Some((last_time, last_tick, last_recenter)) = previous
            && time - last_time < 100_000 && last_recenter == recenter
        {
            // The recorder decimates the 1 kHz HID reports. Integrate the elapsed
            // sensor time between the retained reports, including elapsed pitch.
            let dt = tick.wrapping_sub(last_tick) as f32 / 3_000_000.0;
            assert!(tilt.update_pose(gyro, accel, dt));
        } else {
            tilt.up = Some(super::unit(up));
            tilt.recenter();
            if previous.is_none() {
                tilt.wheel.angle_deg = angle;
            }
        }
        previous = Some((time, tick, recenter));
        trace.push(PoseSample {
            time, recorded: angle, angle: tilt.wheel.angle_deg, wheel_weight: tilt.observation().wheel_weight,
        });
    }
    trace
}

#[test]
#[ignore = "set GVIRO_REPLAY to the DualSense capture with the reported grip change"]
fn replay_native_steering() {
    let path = std::env::var_os("GVIRO_REPLAY").expect("GVIRO_REPLAY");
    let path = Path::new(&path);
    let trace = replay_pose(path, SteeringMode::Wheel);
    let result_at = |time| {
        let sample = sample_at(&trace, time);
        (sample.recorded, sample.angle)
    };
    for time in [4.25, 471.0, 472.14, 472.75, 473.5, 474.74, 475.0, 476.0, 556.25] {
        let (recorded, replayed) = result_at(time);
        println!("{time:.2}s | captured {recorded:+.2} degrees | replayed {replayed:+.2} degrees");
    }
    assert!(result_at(472.75).1.abs() < 7.0);
    let (held, replayed) = result_at(556.25);
    assert!((held - replayed).abs() < 1.0, "intentional low-speed turn changed");
    for (from, to) in [(327.325, 327.941), (385.167, 385.783)] {
        let (old_start, new_start) = result_at(from);
        let (old_end, new_end) = result_at(to);
        let before = old_end - old_start;
        let after = new_end - new_start;
        println!("{from:.3}s – {to:.3}s | flat side tilt {before:+.2} -> {after:+.2} degrees");
        assert!(after.abs() < before.abs() * 0.55);
    }

    let mut vehicle = rows(&path.join("vehicle.csv")).filter(|row| !row[1].is_empty()).peekable();
    let mut speed = 0.0;
    let mut low_speed = LowSpeedGyro::new();
    let origin = Instant::now();
    let mut prior = (0.0, 0.0);
    let mut checked = [false; 2];
    for row in rows(&path.join("steering.csv")).filter(|row| !row[5].is_empty()) {
        let time: u64 = row[0].parse().unwrap();
        while vehicle.peek().is_some_and(|row| row[0].parse::<u64>().unwrap() <= time) {
            speed = value(&vehicle.next().unwrap(), 1);
        }
        let low = low_speed_weight(speed);
        let gyro = low_speed.update(origin + Duration::from_micros(time), Some((0, 0)), value(&row, 5), low);
        let output = car_axis(value(&row, 2), gyro, car_softening(low, value(&row, 6)));
        let captured = value(&row, 7);
        if let Some(case) = [(10_310_000..10_355_000), (496_825_000..496_843_000)]
            .iter().position(|window| window.contains(&time))
        {
            let before = captured - prior.0;
            let after = output - prior.1;
            println!("{:.3}s | {speed:.1} km/h | stick {:+.3} | captured {captured:+.3} | replayed {output:+.3} | step {before:+.3} -> {after:+.3}",
                time as f64 / 1e6, value(&row, 2));
            assert!(after.abs() < before.abs() * 0.80);
            checked[case] = true;
        }
        prior = (captured, output);
    }
    assert!(checked.into_iter().all(|case| case));
}

fn sample_at(trace: &[PoseSample], seconds: f64) -> &PoseSample {
    &trace[trace.partition_point(|r| r.time < (seconds * 1_000_000.0) as u64)]
}

#[test]
#[ignore = "set GVIRO_REPLAY to the DualSense capture with the reported grip change"]
fn replay_auto_grip_change() {
    let path = std::env::var_os("GVIRO_REPLAY").expect("GVIRO_REPLAY");
    let path = Path::new(&path);
    let auto = replay_pose(path, SteeringMode::Auto);
    let side = replay_pose(path, SteeringMode::SideTilt);
    let start = sample_at(&auto, 470.84);
    let upright = sample_at(&auto, 472.75);
    let peak_step = auto.windows(2)
        .filter(|pair| pair[0].time >= start.time && pair[1].time <= upright.time)
        .map(|pair| (pair[1].angle - pair[0].angle).abs())
        .fold(0.0, f32::max);
    for seconds in [454.0, 470.84, 471.25, 471.50, 471.75, 472.14, 472.75] {
        let sample = sample_at(&auto, seconds);
        println!("{seconds:.2}s | A {:.1}% | B {:.1}% | angle {:+.2} degrees",
            100.0 * sample.wheel_weight, 100.0 * (1.0 - sample.wheel_weight), sample.angle);
    }
    println!("Largest Auto steering step during the grip change: {peak_step:.2} degrees per retained HID sample");
    assert!(start.wheel_weight < 0.02);
    assert!(upright.wheel_weight > 0.98);
    assert!(auto.iter().any(|r| r.time >= start.time && r.time <= upright.time && (0.25..0.75).contains(&r.wheel_weight)));
    assert!(peak_step < 2.0);
    let early = 454.0;
    assert!((sample_at(&auto, early).angle - sample_at(&side, early).angle).abs() < 0.15);
}
