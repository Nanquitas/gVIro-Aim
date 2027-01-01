// SPDX-License-Identifier: GPL-3.0-or-later
//! Opt-in, local diagnostics for Native car steering.

use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::config::{self, Settings};
use crate::gyro::SonyImu;
use crate::steering::{Correction, Sample, SteeringObservation};

const WINDOW: Duration = Duration::from_secs(10 * 60);
const MAX_ROWS: usize = 320_000;

static DIRECTORY: OnceLock<PathBuf> = OnceLock::new();
static RECORDING: AtomicBool = AtomicBool::new(false);
static MISSED: AtomicU64 = AtomicU64::new(0);
static STATE: Mutex<State> = Mutex::new(State { trace: None, saving: false });

struct State {
    trace: Option<Trace>,
    saving: bool,
}

struct Trace {
    start: Instant,
    latest: Instant,
    settings: Settings,
    last_by_stream: [Option<Instant>; 3],
    rows: VecDeque<(Instant, Event)>,
}

#[derive(Clone, Copy)]
pub(crate) struct Sensor {
    pub pad: u64,
    pub report: u64,
    pub imu: Option<SonyImu>,
    pub left_stick: [u8; 2],
    pub triggers: [u8; 2],
    pub touched: bool,
    pub touchpad_clicked: bool,
    pub steering: SteeringObservation,
}

#[derive(Clone, Copy)]
pub(crate) enum Event {
    Sensor(Sensor),
    Axis {
        raw_stick_x: f32,
        manual: f32,
        gyro: Option<Sample>,
        softening: f32,
        output: f32,
        filtered_gyro: f32,
        low_speed_weight: f32,
    },
    Vehicle { speed_mps: Option<f32>, steering_deg: Option<f32>, active: bool },
}

impl Event {
    fn stream(self) -> (usize, Duration) {
        match self {
            Self::Sensor(_) => (0, Duration::from_micros(3600)),
            Self::Axis { .. } => (1, Duration::from_millis(7)),
            Self::Vehicle { .. } => (2, Duration::from_millis(12)),
        }
    }
}

impl Trace {
    fn new(now: Instant, capacity: usize) -> Self {
        Self {
            start: now,
            latest: now,
            settings: config::current(),
            last_by_stream: [None; 3],
            rows: VecDeque::with_capacity(capacity),
        }
    }

    fn record(&mut self, now: Instant, event: Event) {
        let (stream, interval) = event.stream();
        if now < self.start || self.last_by_stream[stream].is_some_and(|last| now < last + interval) {
            return;
        }
        self.last_by_stream[stream] = Some(now);
        self.latest = self.latest.max(now);
        while self.rows.front().is_some_and(|(at, _)| self.latest.duration_since(*at) >= WINDOW)
            || self.rows.len() >= MAX_ROWS
        {
            self.rows.pop_front();
        }
        self.rows.push_back((now, event));
    }
}

pub(crate) fn set_directory(dir: PathBuf) {
    let _ = DIRECTORY.set(dir);
}

pub(crate) fn recording() -> bool {
    RECORDING.load(Ordering::Acquire)
}

pub(crate) fn set_recording(enabled: bool) -> bool {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if state.saving {
        return false;
    }
    if enabled && state.trace.is_none() {
        MISSED.store(0, Ordering::Relaxed);
        state.trace = Some(Trace::new(Instant::now(), MAX_ROWS));
    }
    RECORDING.store(enabled, Ordering::Release);
    true
}

/// Never wait for the other input thread or for the menu to take a snapshot.
pub(crate) fn record(now: Instant, event: Event) {
    let Ok(mut state) = STATE.try_lock() else {
        MISSED.fetch_add(1, Ordering::Relaxed);
        return;
    };
    if recording() && let Some(trace) = state.trace.as_mut() {
        trace.record(now, event);
    }
}

pub(crate) fn save() -> Result<(), &'static str> {
    let dir = DIRECTORY.get().ok_or("Capture folder unavailable")?;
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if state.saving {
        return Err("A capture is already being saved");
    }
    if state.trace.as_ref().is_none_or(|trace| trace.rows.is_empty()) {
        return Err("No steering data yet. Enable recording and drive first");
    }
    let was_recording = RECORDING.swap(false, Ordering::AcqRel);
    state.saving = true;
    if std::thread::Builder::new().name("gyro-steering-capture".into()).spawn(move || {
        let trace = STATE.lock().unwrap_or_else(|e| e.into_inner()).trace.take();
        let mut trace = trace.expect("save owns a verified trace");
        let result = write_capture(dir, &mut trace);
        let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        state.saving = false;
        if let Err(error) = &result {
            tracing::warn!(%error, "GyroAim could not save steering capture");
            state.trace = Some(trace);
        }
        drop(state);
        if let Ok(path) = result {
            tracing::info!(path = %path.display(), "GyroAim saved steering capture");
            crate::menu::hint("Steering capture saved in mods/GyroAim-captures");
        } else {
            crate::menu::hint("Save failed. The capture is still in memory");
        }
    }).is_err() {
        state.saving = false;
        RECORDING.store(was_recording, Ordering::Release);
        return Err("Could not start the capture writer");
    }
    Ok(())
}

fn write_capture(root: &Path, trace: &mut Trace) -> io::Result<PathBuf> {
    // Samples can arrive on three threads. Sort only on the writer and keep
    // every output on the same monotonic time scale, relative to this window.
    trace.rows.retain(|(at, _)| trace.latest.duration_since(*at) < WINDOW);
    trace.rows.make_contiguous().sort_unstable_by_key(|row| row.0);
    let origin = trace.rows.front().map_or(trace.latest, |row| row.0);
    fs::create_dir_all(root)?;
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
    let path = root.join(format!("steering-{stamp}"));
    fs::create_dir(&path)?;

    let mut sensor = BufWriter::new(File::create(path.join("sensors.csv"))?);
    let mut axis = BufWriter::new(File::create(path.join("steering.csv"))?);
    let mut vehicle = BufWriter::new(File::create(path.join("vehicle.csv"))?);
    writeln!(sensor, "time_us,pad,report,sensor_tick,sensor_dt_us,raw_gx_dps,raw_gy_dps,raw_gz_dps,gx_dps,gy_dps,gz_dps,ax_g,ay_g,az_g,left_x_u8,left_y_u8,l2_u8,r2_u8,touched,touchpad_clicked,pose_valid,up_x,up_y,up_z,wheel_deg,steady_s,correction,gravity_target_deg,correction_step_deg,recenter_count,clutched,unfiltered,smoothed,wheel_weight")?;
    writeln!(axis, "time_us,raw_stick_x,manual_x,gyro_pad,gyro_sample_age_us,gyro_x,speed_softening,game_input_x,filtered_gyro_x,low_speed_weight")?;
    writeln!(vehicle, "time_us,speed_kmh,vehicle_steering_deg,gyro_active")?;
    for (at, row) in &trace.rows {
        let time = at.duration_since(origin).as_micros();
        match row {
            Event::Sensor(row) => write_sensor(&mut sensor, time, *row)?,
            Event::Axis { raw_stick_x, manual, gyro, softening, output, filtered_gyro, low_speed_weight } => {
                write!(axis, "{time},{raw_stick_x:.6},{manual:.6},")?;
                if let Some(sample) = gyro {
                    write!(axis, "{},{},{:.6}", sample.id, at.duration_since(sample.at).as_micros(), sample.car)?;
                } else {
                    write!(axis, ",,")?;
                }
                writeln!(axis, ",{softening:.6},{output:.6},{filtered_gyro:.6},{low_speed_weight:.6}")?;
            }
            Event::Vehicle { speed_mps, steering_deg, active } => {
                write!(vehicle, "{time}")?;
                write_float(&mut vehicle, speed_mps.map(|speed| speed * 3.6))?;
                write_float(&mut vehicle, *steering_deg)?;
                writeln!(vehicle, ",{}", u8::from(*active))?;
            }
        }
    }
    sensor.flush()?;
    axis.flush()?;
    vehicle.flush()?;
    let mut info = BufWriter::new(File::create(path.join("capture.txt"))?);
    let settings = trace.settings;
    writeln!(info, "gVIro Aim steering capture v1")?;
    writeln!(info, "Duration: {:.3} s", trace.latest.duration_since(origin).as_secs_f32())?;
    writeln!(info, "Rows: {}", trace.rows.len())?;
    writeln!(info, "Samples dropped due to contention (session): {}", MISSED.load(Ordering::Relaxed))?;
    writeln!(info, "Initial profile: {:?}", settings.steering_profile)?;
    writeln!(info, "Initial steering mode: {:?}", settings.steering_mode)?;
    writeln!(info, "Initial tuning: {:?}", settings.steering_tuning())?;
    writeln!(info, "Initial invert: {}; touchpad gate: {:?}", settings.steering_invert, settings.steering_touch_gate)?;
    info.flush()?;
    Ok(path)
}

fn write_float(file: &mut impl Write, value: Option<f32>) -> io::Result<()> {
    match value {
        Some(value) => write!(file, ",{value:.6}"),
        None => write!(file, ","),
    }
}

fn write_sensor(file: &mut impl Write, time: u128, row: Sensor) -> io::Result<()> {
    write!(file, "{time},{},{},", row.pad, row.report)?;
    if let Some(imu) = row.imu {
        write!(file, "{},{:.1}", imu.tick, imu.dt_s * 1_000_000.0)?;
        for value in imu.raw_gyro_dps.into_iter().chain(imu.gyro_dps).chain(imu.accel_g) {
            write_float(file, Some(value))?;
        }
    } else {
        write!(file, ",,,,,,,,,,")?;
    }
    let state = row.steering;
    let [x, y] = row.left_stick;
    let [l2, r2] = row.triggers;
    write!(file, ",{x},{y},{l2},{r2},{},{},{}", u8::from(row.touched), u8::from(row.touchpad_clicked),
        u8::from(row.imu.is_some() && state.pose_valid))?;
    for axis in 0..3 {
        write_float(file, state.up.map(|up| up[axis]))?;
    }
    let (reason, target, step) = match state.correction {
        Correction::NoReference => ("no_reference", None, None),
        Correction::DuplicateSample => ("duplicate_sample", None, None),
        Correction::FlatGrip => ("flat_grip", None, None),
        Correction::NoLateralReference => ("no_lateral_reference", None, None),
        Correction::UnreliableGravity => ("unreliable_gravity", None, None),
        Correction::GripMoving => ("grip_moving", None, None),
        Correction::Settling => ("settling", None, None),
        Correction::OutsideNeutralRange => ("outside_neutral_range", None, None),
        Correction::Disagreement(target) => ("angle_disagreement", Some(target), None),
        Correction::Applied { target_deg, step_deg } => ("applied", Some(target_deg), Some(step_deg)),
    };
    write!(file, ",{:.6},{:.6},{reason}", state.angle_deg, state.steady_s)?;
    write_float(file, target)?;
    write_float(file, step)?;
    writeln!(file, ",{},{},{:.6},{:.6},{:.6}", state.recenter_count, u8::from(state.clutched),
        state.input_before_smoothing, state.smoothed_input, state.wheel_weight)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_keeps_ten_minutes_and_throttles_each_stream_independently() {
        let start = Instant::now();
        let mut trace = Trace::new(start, 8);
        let event = Event::Vehicle { speed_mps: Some(5.0), steering_deg: None, active: true };
        let axis = Event::Axis {
            raw_stick_x: 0.1, manual: 0.0, gyro: None, softening: 0.0, output: 0.0,
            filtered_gyro: 0.0, low_speed_weight: 1.0,
        };
        trace.record(start, event);
        trace.record(start + Duration::from_millis(1), event);
        trace.record(start + Duration::from_millis(1), axis);
        assert_eq!(trace.rows.len(), 2);
        trace.record(start + WINDOW, event);
        assert_eq!(trace.rows.len(), 2);
        assert_eq!(trace.rows[0].0, start + Duration::from_millis(1));
        trace.record(start + WINDOW + Duration::from_secs(1), event);
        assert_eq!(trace.rows[0].0, start + WINDOW);
    }

    #[test]
    fn missing_imu_keeps_sensor_columns_aligned() {
        let mut row = Sensor {
            pad: 1,
            report: 42,
            imu: None,
            left_stick: [127, 128],
            triggers: [1, 200],
            touched: true,
            touchpad_clicked: false,
            steering: SteeringObservation {
                pose_valid: true,
                up: Some([0.0, 1.0, 0.0]),
                angle_deg: 4.0,
                steady_s: 0.0,
                correction: Correction::GripMoving,
                recenter_count: 2,
                clutched: true,
                input_before_smoothing: 0.1,
                smoothed_input: 0.0,
                wheel_weight: 1.0,
            },
        };
        let mut missing = Vec::new();
        write_sensor(&mut missing, 0, row).unwrap();
        row.imu = Some(SonyImu {
            raw_gyro_dps: [1.0; 3],
            gyro_dps: [0.0; 3],
            accel_g: [0.0, 1.0, 0.0],
            dt_s: 0.004,
            tick: 42,
        });
        let mut complete = Vec::new();
        write_sensor(&mut complete, 1, row).unwrap();
        let missing = std::str::from_utf8(&missing).unwrap().trim_end().split(',').collect::<Vec<_>>();
        let complete = std::str::from_utf8(&complete).unwrap().trim_end().split(',').collect::<Vec<_>>();
        assert_eq!(missing.len(), 34);
        assert_eq!(missing.len(), complete.len());
        assert!(missing[3..14].iter().all(|field| field.is_empty()));
        assert_eq!(&missing[14..21], &["127", "128", "1", "200", "1", "0", "0"]);
        assert_eq!(complete[20], "1");
    }

    #[test]
    fn export_aligns_the_streams_after_the_buffer_rolls_over() -> io::Result<()> {
        let start = Instant::now();
        let mut trace = Trace::new(start, 1024);
        let vehicle = Event::Vehicle { speed_mps: Some(5.0), steering_deg: Some(-3.0), active: true };
        let axis = Event::Axis {
            raw_stick_x: 0.1, manual: 0.0, gyro: None, softening: 0.0, output: 0.0,
            filtered_gyro: 0.0, low_speed_weight: 1.0,
        };
        for second in 0..=660 {
            let now = start + Duration::from_secs(second);
            trace.record(now + Duration::from_millis(5), axis);
            trace.record(now, vehicle);
        }
        let root = std::env::temp_dir().join(format!(
            "gviro-steering-test-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos(),
        ));
        let path = write_capture(&root, &mut trace)?;
        let steering = fs::read_to_string(path.join("steering.csv"))?;
        let vehicle = fs::read_to_string(path.join("vehicle.csv"))?;
        let metadata = fs::read_to_string(path.join("capture.txt"))?;
        for name in ["sensors.csv", "steering.csv", "vehicle.csv", "capture.txt"] {
            fs::remove_file(path.join(name))?;
        }
        fs::remove_dir(&path)?;
        fs::remove_dir(&root)?;

        assert_eq!(steering.lines().count(), 601);
        assert_eq!(vehicle.lines().count(), 601);
        assert!(vehicle.lines().nth(1).unwrap().starts_with("0,18.000000,-3.000000,1"));
        assert!(steering.lines().nth(1).unwrap().starts_with("5000,0.100000,"));
        assert!(metadata.contains("Duration: 599.005 s"));
        Ok(())
    }
}
