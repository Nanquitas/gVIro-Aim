// SPDX-License-Identifier: GPL-3.0-or-later
//! Settings rows shared by the pause page, Windows overlay and PengVIn overlay.

use std::ffi::CStr;

use crate::config::{ActivationMode, DrivingMode, GyroSpace, Settings, SteeringMode, SteeringProfile, TouchGate};

#[derive(Clone, Copy)]
pub(crate) enum Value {
    Bool(fn(Settings) -> bool, fn(&mut Settings, bool)),
    Float(fn(Settings) -> f32, fn(&mut Settings, f32), f32, f32, f32),
    List(fn(Settings) -> i32, fn(&mut Settings, i32), &'static [&'static CStr]),
    RestoreSteeringProfile(fn(&mut Settings)),
    RecordSteering,
    SaveSteeringCapture,
    OpenRemapping,
}

pub(crate) type Row = (&'static CStr, Value);
pub(crate) type Tab = (&'static CStr, &'static CStr, &'static [Row]);

macro_rules! switch {
    ($($field:ident).+) => { Value::Bool(|s| s.$($field).+, |s, value| s.$($field).+ = value) };
}
macro_rules! slider {
    ($($field:ident).+, $min:literal, $max:literal, $step:literal) => {
        Value::Float(|s| s.$($field).+, |s, value| s.$($field).+ = value, $min, $max, $step)
    };
}
macro_rules! touch_gate {
    ($($field:ident).+) => {
        Value::List(
            |s| s.$($field).+ as i32,
            |s, value| s.$($field).+ = TouchGate::Off.cycle(value),
            &[c"Off", c"Enable on Touch", c"Pause on Touch"],
        )
    };
}
macro_rules! steering_slider {
    ($field:ident, $min:literal, $max:literal, $step:literal) => {
        Value::Float(|s| s.steering_tuning().$field, |s, value| s.steering_tuning_mut().$field = value, $min, $max, $step)
    };
}

macro_rules! lateral_slider {
    ($vehicle:ident, $field:ident, $min:literal, $max:literal, $step:literal) => {
        Value::Float(|s| s.$vehicle.tuning().$field, |s, value| s.$vehicle.tuning_mut().$field = value, $min, $max, $step)
    };
}

macro_rules! lateral_rows {
    ($vehicle:ident) => {&[
        (c"Gyro Steering", switch!($vehicle.enabled)),
        (c"Steering Mode", Value::List(
            |s| s.$vehicle.mode as i32,
            |s, value| s.$vehicle.mode = SteeringMode::from_index(value),
            &[c"Wheel (A)", c"Side Tilt (B)", c"Auto (Grip)"],
        )),
        (c"Steering Profile", Value::List(
            |s| s.$vehicle.profile as i32,
            |s, value| s.$vehicle.profile = SteeringProfile::from_index(value),
            &[c"Custom", c"Responsive", c"Balanced", c"Comfort"],
        )),
        (c"Restore Selected Profile", Value::RestoreSteeringProfile(|s| s.$vehicle.reset_profile())),
        (c"Steering Sensitivity", lateral_slider!($vehicle, sensitivity, 0.2, 5.0, 0.1)),
        (c"Steering Deadzone (degrees)", lateral_slider!($vehicle, deadzone_deg, 0.0, 15.0, 0.5)),
        (c"Steering Lock (degrees)", lateral_slider!($vehicle, lock_deg, 10.0, 90.0, 1.0)),
        (c"Invert Steering", switch!($vehicle.invert)),
        (c"Steering Response Curve", lateral_slider!($vehicle, expo, 0.0, 1.0, 0.05)),
        (c"Steering Smoothing (ms)", lateral_slider!($vehicle, smoothing_ms, 0.0, 100.0, 5.0)),
        (c"High-Speed Center Softening (%)", Value::Float(
            |s| s.$vehicle.tuning().speed_softening * 100.0,
            |s, value| s.$vehicle.tuning_mut().speed_softening = value / 100.0,
            0.0, 80.0, 5.0,
        )),
        (c"Steering Touchpad Gate", touch_gate!($vehicle.touch_gate)),
    ]};
}

macro_rules! flight_rows {
    ($vehicle:ident, $label:literal) => {&[
        ($label, switch!($vehicle.enabled)),
        (c"Roll Sensitivity", slider!($vehicle.roll_sensitivity, 0.2, 5.0, 0.1)),
        (c"Pitch Sensitivity", slider!($vehicle.pitch_sensitivity, 0.2, 5.0, 0.1)),
        (c"Flight Deadzone (degrees)", slider!($vehicle.deadzone_deg, 0.0, 15.0, 0.5)),
        (c"Full Roll Input (degrees)", slider!($vehicle.roll_lock_deg, 10.0, 90.0, 1.0)),
        (c"Full Pitch Input (degrees)", slider!($vehicle.pitch_lock_deg, 10.0, 90.0, 1.0)),
        (c"Invert Roll", switch!($vehicle.invert_roll)),
        (c"Invert Pitch", switch!($vehicle.invert_pitch)),
        (c"Touchpad Gate", touch_gate!($vehicle.touch_gate)),
    ]};
}

pub(crate) static TABS: &[Tab] = &[
    (c"Aiming", c"Camera", &[
        (c"Gyro Aiming", switch!(enabled)),
        (c"Horizontal Sensitivity", Value::Float(|s| s.gain_x.abs(), |s, v| s.gain_x = v.copysign(s.gain_x), 0.01, 3.0, 0.05)),
        (c"Vertical Sensitivity", Value::Float(|s| s.gain_y.abs(), |s, v| s.gain_y = v.copysign(s.gain_y), 0.01, 3.0, 0.05)),
        (c"Sniper Horizontal", slider!(sniper_gain_x, 0.01, 3.0, 0.05)),
        (c"Sniper Vertical", slider!(sniper_gain_y, 0.01, 3.0, 0.05)),
        (c"Invert Horizontal", Value::Bool(|s| s.gain_x.is_sign_negative(), |s, b| s.gain_x = s.gain_x.abs() * if b { -1.0 } else { 1.0 })),
        (c"Invert Vertical", Value::Bool(|s| s.gain_y.is_sign_negative(), |s, b| s.gain_y = s.gain_y.abs() * if b { -1.0 } else { 1.0 })),
        (c"Activation", Value::List(|s| s.activation as i32, |s, v| s.activation = ActivationMode::L2Hold.cycle(v), &[c"Hold L2", c"Weapon Held", c"L2 or Weapon", c"Always On"])),
        (c"Camera Gyro in Vehicles", Value::List(|s| s.driving as i32, |s, v| s.driving = DrivingMode::R3Toggle.cycle(v), &[c"R3 Toggle", c"L2 Hold", c"Off"])),
        (c"Gyro Space", Value::List(|s| s.space as i32, |s, v| s.space = GyroSpace::Player.cycle(v), &[c"Player Space", c"World Space", c"Local Pad"])),
        (c"Smoothing (ms)", slider!(smoothing_ms, 0.0, 50.0, 2.0)),
        (c"Stabilization (deg/s)", slider!(tightening_dps, 0.0, 20.0, 0.5)),
        (c"Deadzone (deg/s)", slider!(deadzone_dps, 0.0, 5.0, 0.1)),
        (c"Acceleration", slider!(accel_max, 1.0, 4.0, 0.1)),
        (c"Auto Calibrate", switch!(auto_calibrate)),
        (c"Touchpad Gate", touch_gate!(touch_gate)),
    ]),
    (c"Steering", c"Car Steering", &[
        (c"Gyro Steering", switch!(steering)),
        (c"Steering Mode", Value::List(
            |s| s.steering_mode as i32,
            |s, value| s.steering_mode = SteeringMode::from_index(value),
            &[c"Wheel (A)", c"Side Tilt (B)", c"Auto (Grip)"],
        )),
        (c"Steering Profile", Value::List(
            |s| s.steering_profile as i32,
            |s, value| s.steering_profile = SteeringProfile::from_index(value),
            &[c"Custom", c"Responsive", c"Balanced", c"Comfort"],
        )),
        (c"Restore Selected Profile", Value::RestoreSteeringProfile(Settings::reset_steering_profile)),
        (c"Steering Sensitivity", steering_slider!(sensitivity, 0.2, 5.0, 0.1)),
        (c"Steering Deadzone (degrees)", steering_slider!(deadzone_deg, 0.0, 15.0, 0.5)),
        (c"Steering Lock (degrees)", steering_slider!(lock_deg, 10.0, 90.0, 1.0)),
        (c"Invert Steering", switch!(steering_invert)),
        (c"Steering Response Curve", steering_slider!(expo, 0.0, 1.0, 0.05)),
        (c"Steering Smoothing (ms)", steering_slider!(smoothing_ms, 0.0, 100.0, 5.0)),
        (c"High-Speed Center Softening (%)", Value::Float(
            |s| s.steering_tuning().speed_softening * 100.0,
            |s, value| s.steering_tuning_mut().speed_softening = value / 100.0,
            0.0, 80.0, 5.0,
        )),
        (c"Steering Touchpad Gate", touch_gate!(steering_touch_gate)),
        (c"Record Steering Inputs", Value::RecordSteering),
        (c"Save Steering Capture", Value::SaveSteeringCapture),
    ]),
    (c"Plane", c"Gyro Flight Controls", flight_rows!(plane, c"Gyro Flight")),
    (c"Other", c"Tools", &[
        (c"Hold L1 + R1 / LB + RB to Pause Gyro", switch!(shoulder_clutch)),
        (c"Button Remapping", Value::OpenRemapping),
        (c"Keyboard Menu Shortcut", Value::Bool(|s| s.menu_hotkey().is_some(), Settings::set_keyboard_menu)),
        (c"Controller Menu Shortcut", switch!(controller_menu)),
        (c"Check for Updates", switch!(check_updates)),
    ]),
    (c"Remapping", c"Controller to Keyboard", &[
        (c"Choose a Button or Combo", Value::OpenRemapping),
    ]),
    (c"Motorcycle", c"Motorcycle Steering", lateral_rows!(motorcycle)),
    (c"Boat", c"Boat Steering", lateral_rows!(boat)),
    (c"Heli", c"Helicopter Flight Controls", flight_rows!(helicopter, c"Gyro Helicopter")),
];

pub(crate) fn requires_vise(tab: &CStr, label: &str) -> bool {
    [c"Plane", c"Motorcycle", c"Boat", c"Heli"].contains(&tab) || label == "High-Speed Center Softening (%)"
}

pub(crate) fn row_help(label: &CStr) -> &'static CStr {
    match label.to_bytes() {
        b"Gyro Steering" => c"Use motion to steer this vehicle from the driver's seat. If steering pulls to one side, use Steering Touchpad Gate to pause gyro and set a new center.",
        b"Steering Mode" => c"Wheel (A): turn the controller like a wheel. Side Tilt (B): lower one grip and raise the other. Auto (Grip): use B flat or triggers-down, then blend to A as you raise the controller.",
        b"Steering Touchpad Gate" => c"Off leaves steering active while you touch the pad. Enable Pause on Touch to pause gyro, hold the controller straight and release to recenter. The left stick still works. A quick two-finger tap resets center in any gate mode.",
        b"Steering Profile" => c"Balanced is a starting point. Responsive turns quicker. Comfort softens small corrections. Custom starts with your existing settings. Each profile saves its own tuning.",
        b"Restore Selected Profile" => c"Restore the selected preset's sliders. Custom goes back to factory values. Other profiles and shared controls keep their settings.",
        b"Steering Sensitivity" => c"Scales how much steering the same tilt gives you. Start at 1.0. Raise it for quicker turns and lower it for finer control.",
        b"Steering Deadzone (degrees)" => c"Controller tilt ignored around center. Raise it if the vehicle wanders with steady hands. Lower it if fine corrections are hard to make. Try 1.5 to 2 degrees.",
        b"Steering Lock (degrees)" => c"Controller tilt needed for full steering at sensitivity 1.0. A larger angle makes steering less abrupt. Try 45 degrees.",
        b"Invert Steering" => c"Reverse the direction of gyro steering. The left stick keeps its usual direction.",
        b"Steering Response Curve" => c"Higher values soften small movements around center while keeping full steering at the end. Try 0.55 for precise corrections.",
        b"Steering Smoothing (ms)" => c"Time in milliseconds used to smooth gyro steering. Higher values reduce jitters and add lag. Zero disables smoothing. Try 20 ms.",
        b"High-Speed Center Softening (%)" => c"Reduces small gyro corrections by up to this percentage. It starts at 25 km/h, reaches the setting at 100 km/h and stays there at any higher speed. Try 25%.",
        b"Touchpad Gate" => c"Off ignores touch. Enable on Touch uses gyro while your finger rests on the pad. Pause on Touch temporarily releases gyro while you touch it.",
        b"Record Steering Inputs" => c"Keep up to the last 10 minutes of controller motion and steering data while driving a car. Turn this off to pause and keep the data in memory.",
        b"Save Steering Capture" => c"Stop recording and export the buffer as CSV in mods/GyroAim-captures. Use this after a steering issue and before closing the game.",
        b"Gyro Flight" => c"Tilt the controller to roll and pitch from the pilot seat of a fixed-wing plane. Your grip on entry sets the neutral position.",
        b"Gyro Helicopter" => c"Tilt the controller to roll and pitch from the helicopter pilot seat. Your grip on entry sets the neutral position. The stick stays available.",
        b"Roll Sensitivity" => c"Higher values bank the aircraft more for the same sideways tilt.",
        b"Pitch Sensitivity" => c"Higher values move the nose more when you raise or lower the trigger edge.",
        b"Flight Deadzone (degrees)" => c"Ignore small movements around the neutral grip on both flight axes. Increase it if the aircraft responds to hand tremor.",
        b"Full Roll Input (degrees)" => c"Sideways tilt needed to reach full roll at sensitivity 1.0.",
        b"Full Pitch Input (degrees)" => c"Forward or backward tilt needed to reach full pitch at sensitivity 1.0.",
        b"Invert Roll" => c"Reverse the gyro direction for banking.",
        b"Invert Pitch" => c"Reverse the gyro direction for raising and lowering the nose.",
        b"Gyro Aiming" => c"Allow gyro to move the camera when your chosen activation condition is met.",
        b"Horizontal Sensitivity" => c"Sets how far the camera turns left or right for the same controller movement.",
        b"Vertical Sensitivity" => c"Sets how far the camera moves up or down for the same controller movement.",
        b"Sniper Horizontal" => c"Horizontal gyro sensitivity while using a sniper rifle.",
        b"Sniper Vertical" => c"Vertical gyro sensitivity while using a sniper rifle.",
        b"Invert Horizontal" => c"Reverse horizontal gyro aiming.",
        b"Invert Vertical" => c"Reverse vertical gyro aiming.",
        b"Activation" => c"Choose when gyro aiming is active, such as while holding L2 or whenever a weapon is held.",
        b"Camera Gyro in Vehicles" => c"Choose how to activate camera gyro as a driver. Gyro Steering and Gyro Flight use their own settings.",
        b"Gyro Space" => c"Choose the reference for aiming motion. Player Space follows your grip, World Space follows gravity, and Local Pad uses fixed controller axes.",
        b"Smoothing (ms)" => c"Filter camera movements over this time. Increase it for steadier aim or lower it for a faster response.",
        b"Stabilization (deg/s)" => c"Reduces the effect of very slow camera movement to steady fine aim.",
        b"Deadzone (deg/s)" => c"Ignore gyro rotation slower than this rate when aiming.",
        b"Acceleration" => c"Controls how much faster controller motions increase camera sensitivity.",
        b"Auto Calibrate" => c"Learn the gyro's resting sensor drift when the controller is still.",
        b"Hold L1 + R1 / LB + RB to Pause Gyro" => c"Temporarily suspend aiming, steering and flight gyro while you hold both shoulder buttons.",
        b"Keyboard Menu Shortcut" => c"Enable the configured menu key (F4 by default), including its Shift reload shortcut.",
        b"Controller Menu Shortcut" => c"Enable R1 / RB + D-pad Down for the standalone menu. Turn this off to use that combo for gameplay.",
        b"Check for Updates" => c"Check GitHub once per session for a newer gVIro Aim release.",
        b"Button Remapping" | b"Choose a Button or Combo" => c"Detect or browse controller buttons and combos without leaving Pause.",
        _ => c"",
    }
}
