// SPDX-License-Identifier: GPL-3.0-or-later
//! Opt-in, local input diagnostics for each Native vehicle mode.

use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::config::{self, Settings};
use crate::gyro::SonyImu;
use crate::steering::{self, Correction, FlightObservation, Sample, SteeringObservation, VehicleMode};
use crate::vehicle_response::{ResponseSource, Tuning};

const WINDOW: Duration = Duration::from_secs(10 * 60);
const MAX_ROWS: usize = 320_000;

static DIRECTORY: OnceLock<PathBuf> = OnceLock::new();
static ACTIVE_MODE: AtomicU8 = AtomicU8::new(0);
static RECORDERS: [Recorder; VehicleMode::Watercraft as usize] = [const { Recorder::new() }; VehicleMode::Watercraft as usize];

struct Recorder {
    recording: AtomicBool,
    missed: AtomicU64,
    state: Mutex<State>,
}

impl Recorder {
    const fn new() -> Self {
        Self {
            recording: AtomicBool::new(false),
            missed: AtomicU64::new(0),
            state: Mutex::new(State { trace: None, saving: false }),
        }
    }
}

fn recorder(mode: VehicleMode) -> &'static Recorder {
    &RECORDERS[mode as usize - 1]
}

fn mode_name(mode: VehicleMode) -> &'static str {
    match mode {
        VehicleMode::Car => "car",
        VehicleMode::Motorcycle => "motorcycle",
        VehicleMode::Plane => "plane",
        VehicleMode::Helicopter => "helicopter",
        VehicleMode::Boat => "boat",
        VehicleMode::Quad => "quad",
        VehicleMode::Bicycle => "bicycle",
        VehicleMode::Watercraft => "watercraft",
    }
}

struct State {
    trace: Option<Trace>,
    saving: bool,
}

struct Trace {
    phase_start: Option<Instant>,
    completed_time: Duration,
    latest_active_time: Duration,
    segment: u64,
    settings: Settings,
    last_by_stream: [Option<Instant>; 3],
    last_vehicle_state: Option<VehicleState>,
    rows: VecDeque<Row>,
}

struct Row {
    at: Instant,
    active_time: Duration,
    segment: u64,
    event: Event,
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
    pub flight: Option<FlightObservation>,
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
        low_speed_gyro: f32,
        low_speed_weight: f32,
        tuning: Option<[Tuning; 2]>,
    },
    FlightAxes {
        raw: [f32; 2],
        gyro: Option<Sample>,
        output: [f32; 2],
        adapted: [f32; 2],
        tuning: Option<[Tuning; 2]>,
    },
    Vehicle(VehicleFrame),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TelemetryIssue {
    MissingTelemetry,
    Collision,
    UnsupportedMotion,
    ExtremeAttitude,
    ReverseOrSlide,
}

type VehicleState = (u64, bool, bool, f32);

#[derive(Clone, Copy, Default)]
pub(crate) struct VehicleFrame {
    pub model: u64,
    pub speed_mps: Option<f32>,
    pub steering_deg: Option<f32>,
    pub gyro_active: bool,
    pub game_ms: Option<u32>,
    pub angles_rad: Option<[f32; 2]>,
    pub adaptive_response: bool,
    pub response_strength: f32,
    pub response_speed_kmh: Option<f32>,
    pub control_speed_kmh: Option<f32>,
    pub command: Option<[f32; 2]>,
    pub source: [ResponseSource; 2],
    pub telemetry_rejection: Option<TelemetryIssue>,
    pub tuning: [Tuning; 2],
}

impl VehicleFrame {
    fn state(self) -> VehicleState {
        (self.model, self.gyro_active, self.adaptive_response, self.response_strength)
    }
}

impl Event {
    fn stream(self) -> (usize, Duration) {
        match self {
            Self::Sensor(_) => (0, Duration::from_micros(3600)),
            Self::Axis { .. } | Self::FlightAxes { .. } => (1, Duration::from_millis(7)),
            Self::Vehicle(frame) if frame.adaptive_response && frame.response_strength > 0.0 => (2, Duration::ZERO),
            Self::Vehicle(_) => (2, Duration::from_millis(12)),
        }
    }
}

impl Trace {
    fn new(now: Instant, capacity: usize) -> Self {
        Self {
            phase_start: Some(now),
            completed_time: Duration::ZERO,
            latest_active_time: Duration::ZERO,
            segment: 0,
            settings: config::current(),
            last_by_stream: [None; 3],
            last_vehicle_state: None,
            rows: VecDeque::with_capacity(capacity),
        }
    }

    fn set_active(&mut self, active: bool, now: Instant) {
        match (active, self.phase_start) {
            (false, Some(start)) => {
                self.completed_time = self.latest_active_time.max(self.completed_time + now.saturating_duration_since(start));
                self.phase_start = None;
            }
            (true, None) => {
                self.phase_start = Some(now);
                self.segment += 1;
                self.last_by_stream = [None; 3];
            }
            _ => {}
        }
    }

    fn record(&mut self, now: Instant, event: Event) {
        let Some(start) = self.phase_start else { return };
        let (stream, interval) = event.stream();
        let vehicle_state = match event { Event::Vehicle(frame) => Some(frame.state()), _ => None };
        let transition = vehicle_state.is_some() && self.last_vehicle_state != vehicle_state;
        if now < start || self.last_by_stream[stream].is_some_and(|last| now < last || (!transition && now < last + interval)) {
            return;
        }
        if vehicle_state.is_some() {
            self.last_vehicle_state = vehicle_state;
        }
        self.last_by_stream[stream] = Some(now);
        let active_time = self.completed_time + now.duration_since(start);
        self.latest_active_time = self.latest_active_time.max(active_time);
        while self.rows.front().is_some_and(|row| self.latest_active_time.saturating_sub(row.active_time) >= WINDOW)
            || self.rows.len() >= MAX_ROWS
        {
            self.rows.pop_front();
        }
        self.rows.push_back(Row { at: now, active_time, segment: self.segment, event });
    }
}

pub(crate) fn set_directory(dir: PathBuf) {
    let _ = DIRECTORY.set(dir);
}

pub(crate) fn recording(mode: VehicleMode) -> bool {
    recorder(mode).recording.load(Ordering::Acquire)
}

pub(crate) fn set_active_mode(mode: Option<VehicleMode>, now: Instant) {
    let next = mode.map_or(0, |mode| mode as u8);
    let previous = ACTIVE_MODE.swap(next, Ordering::AcqRel);
    if previous != next {
        for raw in [previous, next] {
            if let Some(mode) = VehicleMode::from_raw(raw) {
                let recorder = recorder(mode);
                let mut state = recorder.state.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(trace) = state.trace.as_mut() {
                    trace.set_active(raw == next && recording(mode), now);
                }
            }
        }
    }
}

pub(crate) fn stop_all() {
    for raw in 1..=VehicleMode::Watercraft as u8 {
        if let Some(mode) = VehicleMode::from_raw(raw) {
            set_recording(mode, false);
        }
    }
}

pub(crate) fn set_recording(mode: VehicleMode, enabled: bool) -> bool {
    let recorder = recorder(mode);
    let mut state = recorder.state.lock().unwrap_or_else(|e| e.into_inner());
    if state.saving {
        return false;
    }
    let now = Instant::now();
    if enabled && state.trace.is_none() {
        recorder.missed.store(0, Ordering::Relaxed);
        state.trace = Some(Trace::new(now, 4096));
    }
    if let Some(trace) = state.trace.as_mut() {
        trace.set_active(enabled && ACTIVE_MODE.load(Ordering::Acquire) == mode as u8, now);
    }
    recorder.recording.store(enabled, Ordering::Release);
    true
}

/// Never wait for the other input thread or for the menu to take a snapshot.
pub(crate) fn record(mode: VehicleMode, now: Instant, event: Event) {
    if !steering::is_active(mode) || !recording(mode) {
        return;
    }
    let recorder = recorder(mode);
    let Ok(mut state) = recorder.state.try_lock() else {
        recorder.missed.fetch_add(1, Ordering::Relaxed);
        return;
    };
    if steering::is_active(mode) && recording(mode) && let Some(trace) = state.trace.as_mut() {
        trace.record(now, event);
    }
}

pub(crate) fn save(mode: VehicleMode) -> Result<(), &'static str> {
    let dir = DIRECTORY.get().ok_or("Capture folder unavailable")?;
    let recorder = recorder(mode);
    let mut state = recorder.state.lock().unwrap_or_else(|e| e.into_inner());
    if state.saving {
        return Err("A capture for this vehicle type is already being saved");
    }
    if state.trace.as_ref().is_none_or(|trace| trace.rows.is_empty()) {
        return Err("No data for this vehicle type yet. Enable recording and take its controls");
    }
    let was_recording = recorder.recording.swap(false, Ordering::AcqRel);
    if let Some(trace) = state.trace.as_mut() {
        trace.set_active(false, Instant::now());
    }
    state.saving = true;
    if std::thread::Builder::new().name(format!("gyro-capture-{}", mode_name(mode))).spawn(move || {
        let trace = recorder.state.lock().unwrap_or_else(|e| e.into_inner()).trace.take();
        let mut trace = trace.expect("save owns a verified trace");
        let missed = recorder.missed.load(Ordering::Relaxed);
        let result = write_capture(dir, mode, &mut trace, missed);
        let mut state = recorder.state.lock().unwrap_or_else(|e| e.into_inner());
        state.saving = false;
        if let Err(error) = &result {
            tracing::warn!(?mode, %error, "GyroAim could not save vehicle capture");
            state.trace = Some(trace);
        }
        drop(state);
        if let Ok(path) = result {
            tracing::info!(?mode, path = %path.display(), "GyroAim saved vehicle capture");
            crate::menu::hint("Capture saved in mods/GyroAim-captures");
        } else {
            crate::menu::hint("Save failed. The capture is still in memory");
        }
    }).is_err() {
        state.saving = false;
        if let Some(trace) = state.trace.as_mut() {
            trace.set_active(was_recording && ACTIVE_MODE.load(Ordering::Acquire) == mode as u8, Instant::now());
        }
        recorder.recording.store(was_recording, Ordering::Release);
        return Err("Could not start the capture writer");
    }
    Ok(())
}

fn write_capture(root: &Path, mode: VehicleMode, trace: &mut Trace, missed: u64) -> io::Result<PathBuf> {
    // Samples arrive on three threads. Keep wall time for alignment and use
    // active recording time only for the size of the rolling window.
    trace.rows.retain(|row| trace.latest_active_time.saturating_sub(row.active_time) < WINDOW);
    trace.rows.make_contiguous().sort_unstable_by_key(|row| row.at);
    let origin = trace.rows.front().expect("only nonempty captures are saved");
    let last = trace.rows.back().unwrap();
    let elapsed = last.at.duration_since(origin.at);
    let active_elapsed = last.active_time.saturating_sub(origin.active_time);
    fs::create_dir_all(root)?;
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
    let path = root.join(format!("{}-{stamp}", mode_name(mode)));
    fs::create_dir(&path)?;

    let mut sensor = BufWriter::new(File::create(path.join("sensors.csv"))?);
    let axis_name = if mode.is_flight() { "flight.csv" } else { "steering.csv" };
    let mut axis = BufWriter::new(File::create(path.join(axis_name))?);
    let mut vehicle = BufWriter::new(File::create(path.join("vehicle.csv"))?);
    let mut transitions = BufWriter::new(File::create(path.join("transitions.csv"))?);
    write!(sensor, "time_us,pad,report,sensor_tick,sensor_dt_us,raw_gx_dps,raw_gy_dps,raw_gz_dps,gx_dps,gy_dps,gz_dps,ax_g,ay_g,az_g,left_x_u8,left_y_u8,l2_u8,r2_u8,touched,touchpad_clicked,pose_valid,up_x,up_y,up_z,wheel_deg,steady_s,correction,gravity_target_deg,correction_step_deg,recenter_count,clutched,unfiltered,smoothed,wheel_weight")?;
    if mode.is_flight() {
        writeln!(sensor, ",roll_deg,pitch_deg,unclutched_roll,unclutched_pitch,gyro_roll,gyro_pitch")?;
        writeln!(axis, "time_us,raw_stick_x,raw_stick_y,gyro_pad,gyro_sample_age_us,gyro_roll,gyro_pitch,game_input_x,game_input_y,adapted_roll,adapted_pitch,adaptive_response,gain_delta_roll,smoothing_s_roll,gain_delta_pitch,smoothing_s_pitch")?;
    } else {
        writeln!(sensor)?;
        writeln!(axis, "time_us,raw_stick_x,manual_x,gyro_pad,gyro_sample_age_us,gyro_x,speed_softening,game_input_x,filtered_gyro_x,low_speed_weight,low_speed_gyro_x,adaptive_response,gain_delta_x,smoothing_s_x")?;
    }
    writeln!(vehicle, "time_us,speed_kmh,vehicle_steering_deg,gyro_active,vehicle_model,game_ms,heading_rad,roll_rad,pitch_rad,adaptive_response,response_strength,response_speed_kmh,control_speed_kmh,command_x,command_y,response_source_x,response_source_y,gain_delta_x,smoothing_s_x,gain_delta_y,smoothing_s_y,telemetry_rejection,segment")?;
    writeln!(transitions, "time_us,segment,vehicle_model,gyro_active,adaptive_response,response_strength")?;
    let mut last_state = None;
    for row in &trace.rows {
        let at = row.at;
        let time = at.duration_since(origin.at).as_micros();
        match row.event {
            Event::Sensor(row) => write_sensor(&mut sensor, time, row, mode.is_flight())?,
            Event::Axis { raw_stick_x, manual, gyro, softening, output, filtered_gyro, low_speed_gyro, low_speed_weight, tuning } => {
                write!(axis, "{time},{raw_stick_x:.6},{manual:.6},")?;
                if let Some(sample) = gyro {
                    write!(axis, "{},{},{:.6}", sample.id, at.saturating_duration_since(sample.at).as_micros(), sample.car)?;
                } else {
                    write!(axis, ",,")?;
                }
                write!(axis, ",{softening:.6},{output:.6},{filtered_gyro:.6},{low_speed_weight:.6},{low_speed_gyro:.6},{}", u8::from(tuning.is_some()))?;
                write_tuning(&mut axis, tuning.map(|axes| axes[0]))?;
                writeln!(axis)?;
            }
            Event::FlightAxes { raw: [x, y], gyro, output: [output_x, output_y], adapted: [roll, pitch], tuning } => {
                write!(axis, "{time},{x:.6},{y:.6},")?;
                if let Some(sample) = gyro {
                    let [roll, pitch] = sample.plane;
                    write!(axis, "{},{},{roll:.6},{pitch:.6}", sample.id, at.saturating_duration_since(sample.at).as_micros())?;
                } else {
                    write!(axis, ",,,")?;
                }
                write!(axis, ",{output_x:.6},{output_y:.6},{roll:.6},{pitch:.6},{}", u8::from(tuning.is_some()))?;
                for index in 0..2 {
                    write_tuning(&mut axis, tuning.map(|axes| axes[index]))?;
                }
                writeln!(axis)?;
            }
            Event::Vehicle(frame) => {
                write_vehicle(&mut vehicle, time, row.segment, mode, frame)?;
                let state = (row.segment, frame.state());
                if last_state != Some(state) {
                    let (segment, (model, active, adaptation, strength)) = state;
                    writeln!(transitions, "{time},{segment},{model:016x},{},{},{strength:.6}", u8::from(active), u8::from(adaptation))?;
                    last_state = Some(state);
                }
            }
        }
    }
    sensor.flush()?;
    axis.flush()?;
    vehicle.flush()?;
    transitions.flush()?;
    let mut info = BufWriter::new(File::create(path.join("capture.txt"))?);
    let settings = trace.settings;
    writeln!(info, "gVIro Aim vehicle capture v3")?;
    writeln!(info, "Vehicle type: {}", mode_name(mode))?;
    writeln!(info, "Duration: {:.3} s", elapsed.as_secs_f32())?;
    writeln!(info, "Active recording time: {:.3} s", active_elapsed.as_secs_f32())?;
    writeln!(info, "gyro_active marks a fresh vehicle gyro sample with the clutch released.")?;
    writeln!(info, "Rows: {}", trace.rows.len())?;
    writeln!(info, "Samples dropped due to contention (session): {missed}")?;
    writeln!(info, "Initial automatic vehicle response: {}; strength: {:.2}",
        settings.adaptive_vehicle_response, settings.vehicle_response_strength)?;
    match mode {
        VehicleMode::Car => {
            writeln!(info, "Initial profile: {:?}", settings.steering_profile)?;
            writeln!(info, "Initial steering mode: {:?}", settings.steering_mode)?;
            writeln!(info, "Initial tuning: {:?}", settings.steering_tuning())?;
            writeln!(info, "Initial invert: {}; touchpad gate: {:?}", settings.steering_invert, settings.steering_touch_gate)?;
        }
        VehicleMode::Motorcycle | VehicleMode::Quad | VehicleMode::Bicycle | VehicleMode::Boat | VehicleMode::Watercraft => {
            if let Some(controls) = mode.lateral_settings(&settings) {
                writeln!(info, "Initial controls: {controls:?}")?;
            }
        }
        VehicleMode::Plane => writeln!(info, "Initial controls: {:?}", settings.plane)?,
        VehicleMode::Helicopter => writeln!(info, "Initial controls: {:?}", settings.helicopter)?,
    }
    info.flush()?;
    Ok(path)
}

fn write_tuning(file: &mut impl Write, tuning: Option<Tuning>) -> io::Result<()> {
    write_float(file, tuning.map(|tuning| tuning.gain_delta))?;
    write_float(file, tuning.map(|tuning| tuning.smoothing_s))
}

fn write_vehicle(file: &mut impl Write, time: u128, segment: u64, mode: VehicleMode, frame: VehicleFrame) -> io::Result<()> {
    write!(file, "{time}")?;
    write_float(file, frame.speed_mps.map(|speed| speed * 3.6))?;
    write_float(file, frame.steering_deg)?;
    write!(file, ",{},{:016x},", u8::from(frame.gyro_active), frame.model)?;
    if let Some(ms) = frame.game_ms {
        write!(file, "{ms}")?;
    }
    let primary_angle = frame.angles_rad.map(|angles| angles[0]);
    write_float(file, primary_angle.filter(|_| !mode.is_flight()))?;
    write_float(file, primary_angle.filter(|_| mode.is_flight()))?;
    write_float(file, frame.angles_rad.filter(|_| mode.is_flight()).map(|angles| angles[1]))?;
    write!(file, ",{},{:.6}", u8::from(frame.adaptive_response), frame.response_strength)?;
    write_float(file, frame.response_speed_kmh)?;
    write_float(file, frame.control_speed_kmh)?;
    write_float(file, frame.command.map(|axes| axes[0]))?;
    write_float(file, frame.command.filter(|_| mode.is_flight()).map(|axes| axes[1]))?;
    write!(file, ",{:?},", frame.source[0])?;
    if mode.is_flight() {
        write!(file, "{:?}", frame.source[1])?;
    }
    write_tuning(file, frame.adaptive_response.then_some(frame.tuning[0]))?;
    write_tuning(file, (frame.adaptive_response && mode.is_flight()).then_some(frame.tuning[1]))?;
    write!(file, ",")?;
    if let Some(reason) = frame.telemetry_rejection {
        write!(file, "{reason:?}")?;
    }
    writeln!(file, ",{segment}")
}

fn write_float(file: &mut impl Write, value: Option<f32>) -> io::Result<()> {
    match value {
        Some(value) => write!(file, ",{value:.6}"),
        None => write!(file, ","),
    }
}

fn write_sensor(file: &mut impl Write, time: u128, row: Sensor, flight: bool) -> io::Result<()> {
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
    write!(file, ",{},{}", state.recenter_count, u8::from(state.clutched))?;
    for value in [state.input_before_smoothing, state.smoothed_input, state.wheel_weight] {
        write_float(file, (!flight).then_some(value))?;
    }
    if flight {
        let observation = row.flight.filter(|_| row.imu.is_some());
        for command in [observation.map(|o| o.angles_deg), observation.map(|o| o.input), observation.map(|o| o.output)] {
            for axis in 0..2 {
                write_float(file, command.map(|axes| axes[axis]))?;
            }
        }
    }
    writeln!(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lateral_event() -> Event {
        Event::Axis {
            raw_stick_x: 0.1, manual: 0.0, gyro: None, softening: 0.0, output: 0.0,
            filtered_gyro: 0.0, low_speed_weight: 1.0, low_speed_gyro: 0.0, tuning: None,
        }
    }

    #[test]
    fn capture_keeps_ten_minutes_and_throttles_each_stream_independently() {
        let start = Instant::now();
        let mut trace = Trace::new(start, 8);
        let event = Event::Vehicle(VehicleFrame { model: 42, speed_mps: Some(5.0), ..VehicleFrame::default() });
        let axis = lateral_event();
        trace.record(start, event);
        trace.record(start + Duration::from_millis(1), event);
        trace.record(start + Duration::from_millis(1), axis);
        assert_eq!(trace.rows.len(), 2);
        trace.record(start + WINDOW, event);
        assert_eq!(trace.rows.len(), 2);
        assert_eq!(trace.rows[0].at, start + Duration::from_millis(1));
        trace.record(start + WINDOW + Duration::from_secs(1), event);
        assert_eq!(trace.rows[0].at, start + WINDOW);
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
            flight: None,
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
        write_sensor(&mut missing, 0, row, false).unwrap();
        row.imu = Some(SonyImu {
            raw_gyro_dps: [1.0; 3],
            gyro_dps: [0.0; 3],
            accel_g: [0.0, 1.0, 0.0],
            dt_s: 0.004,
            tick: 42,
        });
        let mut complete = Vec::new();
        write_sensor(&mut complete, 1, row, false).unwrap();
        let missing = std::str::from_utf8(&missing).unwrap().trim_end().split(',').collect::<Vec<_>>();
        let complete = std::str::from_utf8(&complete).unwrap().trim_end().split(',').collect::<Vec<_>>();
        assert_eq!(missing.len(), 34);
        assert_eq!(missing.len(), complete.len());
        assert!(missing[3..14].iter().all(|field| field.is_empty()));
        assert_eq!(&missing[14..21], &["127", "128", "1", "200", "1", "0", "0"]);
        assert_eq!(complete[20], "1");

        row.flight = Some(FlightObservation {
            angles_deg: [8.0, -4.0], input: [0.2, -0.3], output: [0.0; 2],
        });
        let mut flight = Vec::new();
        write_sensor(&mut flight, 1, row, true).unwrap();
        let fields = std::str::from_utf8(&flight).unwrap().trim_end().split(',').collect::<Vec<_>>();
        assert_eq!(fields.len(), 40);
        assert_eq!(&fields[31..34], &["", "", ""]);
        assert_eq!(&fields[34..], &["8.000000", "-4.000000", "0.200000", "-0.300000", "0.000000", "0.000000"]);
    }

    #[test]
    fn different_seats_record_and_export_to_independent_vehicle_captures() -> io::Result<()> {
        let context = steering::VEHICLE_CONTEXT_TEST_LOCK.lock().unwrap();
        let car = VehicleMode::Car;
        let plane = VehicleMode::Plane;
        assert!(set_recording(car, true));
        assert!(set_recording(plane, true));
        let now = Instant::now();
        let car_event = Event::Vehicle(VehicleFrame {
            model: 42, speed_mps: Some(5.0), steering_deg: Some(3.0), ..VehicleFrame::default()
        });
        let flight_event = Event::FlightAxes {
            raw: [0.1, -0.3], gyro: None, output: [0.15, -0.3], adapted: [0.15, 0.0], tuning: None,
        };
        steering::update_vehicle(Some(car), false, now);
        set_active_mode(Some(car), now);
        record(car, now, car_event);
        record(plane, now, flight_event);
        let changed_at = now + Duration::from_millis(1);
        steering::update_vehicle(Some(plane), false, changed_at);
        set_active_mode(Some(plane), changed_at);
        record(car, changed_at, car_event);
        record(plane, changed_at, flight_event);
        assert!(set_recording(plane, false));
        assert!(recording(car));
        record(plane, now + Duration::from_secs(2), flight_event);
        steering::update_vehicle(Some(plane), true, now);
        steering::update_vehicle(None, false, now);
        set_active_mode(None, now);
        drop(context);
        assert!(set_recording(car, false));
        let root = std::env::temp_dir().join(format!(
            "gviro-vehicle-test-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos(),
        ));
        for mode in [car, plane] {
            let mut trace = recorder(mode).state.lock().unwrap().trace.take().unwrap();
            assert_eq!(trace.rows.len(), 1);
            let path = write_capture(&root, mode, &mut trace, 0)?;
            assert!(path.file_name().unwrap().to_string_lossy().starts_with(mode_name(mode)));
            let axis = if mode.is_flight() { "flight.csv" } else { "steering.csv" };
            let info = fs::read_to_string(path.join("capture.txt"))?;
            assert!(info.contains(&format!("Vehicle type: {}", mode_name(mode))));
            if mode.is_flight() {
                let csv = fs::read_to_string(path.join(axis))?;
                let fields = csv.lines().nth(1).unwrap().split(',').collect::<Vec<_>>();
                assert_eq!(&fields[7..11], &["0.150000", "-0.300000", "0.150000", "0.000000"]);
            }
            for name in ["sensors.csv", axis, "vehicle.csv", "transitions.csv", "capture.txt"] {
                fs::remove_file(path.join(name))?;
            }
            fs::remove_dir(path)?;
        }
        fs::remove_dir(root)?;
        Ok(())
    }

    #[test]
    fn paused_capture_preserves_rows_and_marks_resume_and_adaptation_toggle() -> io::Result<()> {
        let start = Instant::now();
        let mut trace = Trace::new(start, 8);
        let frame = VehicleFrame {
            model: 42,
            speed_mps: Some(10.0),
            response_speed_kmh: Some(9.0),
            control_speed_kmh: Some(8.0),
            game_ms: Some(1100),
            angles_rad: Some([0.3, -0.2]),
            command: Some([0.15, 0.0]),
            adaptive_response: true,
            response_strength: 0.5,
            source: [ResponseSource::Measured, ResponseSource::Profile],
            telemetry_rejection: Some(TelemetryIssue::Collision),
            tuning: [Tuning { gain_delta: 0.10, smoothing_s: 0.03 }, Tuning::default()],
            ..VehicleFrame::default()
        };
        trace.record(start, Event::Vehicle(frame));
        trace.record(start + Duration::from_secs(60), Event::Vehicle(frame));
        trace.set_active(false, start + Duration::from_secs(60));
        let resumes = start + Duration::from_secs(666);
        trace.record(resumes - Duration::from_secs(1), Event::Vehicle(frame));
        trace.set_active(true, resumes);
        trace.record(resumes, Event::Vehicle(frame));
        let off = VehicleFrame { adaptive_response: false, gyro_active: true, ..frame };
        // A transition must survive the normal vehicle-stream throttling.
        trace.record(resumes + Duration::from_millis(1), Event::Vehicle(off));
        assert_eq!(trace.rows.len(), 4);
        let root = std::env::temp_dir().join(format!(
            "gviro-paused-capture-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos(),
        ));
        let path = write_capture(&root, VehicleMode::Helicopter, &mut trace, 0)?;
        let vehicle_csv = fs::read_to_string(path.join("vehicle.csv"))?;
        let mut lines = vehicle_csv.lines();
        let header = lines.next().unwrap().split(',').collect::<Vec<_>>();
        let first = lines.next().unwrap().split(',').collect::<Vec<_>>();
        assert!(lines.all(|row| row.split(',').count() == header.len()));
        let field = |key| first[header.iter().position(|name| *name == key).unwrap()];
        for (key, value) in [
            ("gyro_active", "0"), ("speed_kmh", "36.000000"), ("game_ms", "1100"),
            ("roll_rad", "0.300000"), ("pitch_rad", "-0.200000"),
            ("response_speed_kmh", "9.000000"), ("control_speed_kmh", "8.000000"),
            ("response_source_x", "Measured"), ("response_source_y", "Profile"),
            ("gain_delta_x", "0.100000"), ("smoothing_s_x", "0.030000"), ("telemetry_rejection", "Collision"),
        ] {
            assert_eq!(field(key), value, "{key}");
        }
        let transitions = fs::read_to_string(path.join("transitions.csv"))?;
        let rows = transitions.lines().collect::<Vec<_>>();
        assert_eq!(rows.len(), 4);
        assert!(rows[2].starts_with("666000000,1,"));
        assert!(rows[3].ends_with(",1,0,0.500000"));
        let metadata = fs::read_to_string(path.join("capture.txt"))?;
        assert!(metadata.contains("Active recording time: 60.001 s"));
        for name in ["sensors.csv", "flight.csv", "vehicle.csv", "transitions.csv", "capture.txt"] {
            fs::remove_file(path.join(name))?;
        }
        fs::remove_dir(path)?;
        fs::remove_dir(root)?;
        Ok(())
    }

    #[test]
    fn export_aligns_the_streams_after_the_buffer_rolls_over() -> io::Result<()> {
        let start = Instant::now();
        let mut trace = Trace::new(start, 1024);
        let vehicle = Event::Vehicle(VehicleFrame {
            model: 42, speed_mps: Some(5.0), steering_deg: Some(-3.0), gyro_active: true,
            ..VehicleFrame::default()
        });
        let axis = lateral_event();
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
        let path = write_capture(&root, VehicleMode::Car, &mut trace, 0)?;
        let steering = fs::read_to_string(path.join("steering.csv"))?;
        let vehicle = fs::read_to_string(path.join("vehicle.csv"))?;
        let metadata = fs::read_to_string(path.join("capture.txt"))?;
        for name in ["sensors.csv", "steering.csv", "vehicle.csv", "transitions.csv", "capture.txt"] {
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
