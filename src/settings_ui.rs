// SPDX-License-Identifier: GPL-3.0-or-later
//! Settings rows shared by the pause page, Windows overlay and PengVIn overlay.

use std::ffi::CStr;

mod help;
pub(crate) use help::help_text;

use crate::config::{ActivationMode, AimProfile, DrivingMode, FreezeMode, GyroSpace, RecenterGesture, ResponseTogglePad, Settings, SteeringMode, SteeringProfile, TouchGate};
use crate::steering::VehicleMode;

#[derive(Clone, Copy)]
pub(crate) enum Value {
    Bool(fn(Settings) -> bool, fn(&mut Settings, bool)),
    Float(fn(Settings) -> f32, fn(&mut Settings, f32), f32, f32, f32),
    List(fn(Settings) -> i32, fn(&mut Settings, i32), &'static [&'static CStr]),
    RestoreProfile(fn(&mut Settings)),
    #[cfg_attr(not(all(not(pengvin), feature = "vise")), allow(dead_code))]
    RecordInputs(VehicleMode),
    #[cfg_attr(not(all(not(pengvin), feature = "vise")), allow(dead_code))]
    SaveCapture(VehicleMode),
    OpenRemapping,
}

impl Value {
    pub(crate) fn edit_float(self, settings: &mut Settings, input: f32) -> Option<f32> {
        let Self::Float(get, set, min, max, _) = self else { return None };
        if !input.is_finite() { return None; }
        set(settings, input.clamp(min, max));
        Some(get(*settings))
    }
}

pub(crate) type Row = (&'static CStr, Value);
type Section = (&'static CStr, &'static [Row]);
type Tab = (&'static CStr, &'static [Section]);

pub(crate) const OFF_ON: [&CStr; 2] = [c"Off", c"On"];

macro_rules! switch {
    ($($field:ident).+) => { Value::Bool(|s| s.$($field).+, |s, value| s.$($field).+ = value) };
}
macro_rules! slider {
    ($($field:ident).+, $min:literal, $max:literal, $step:literal) => {
        Value::Float(|s| s.$($field).+, |s, value| s.$($field).+ = value, $min, $max, $step)
    };
}
const ZOOM_SECTIONS: [&CStr; 2] = [c"3-9x Variable Zoom", c"4-12x Variable Zoom"];

// Bind each slider directly to its saved point, independently of menu focus.
macro_rules! zoom_rows {
    ($curve:ident, $($index:literal => $label:literal),+ $(,)?) => {
        &[$(($label, Value::Float(
            |s| s.aim_multipliers.$curve[$index],
            |s, value| s.aim_multipliers.$curve[$index] = value,
            0.5, 1.5, 0.05,
        )),)+]
    };
}
macro_rules! aim_slider {
    ($sniper:literal, $field:ident, $min:literal, $max:literal, $step:literal) => {
        Value::Float(|s| s.aim_tuning($sniper).$field, |s, v| s.aim_tuning_mut($sniper).$field = v, $min, $max, $step)
    };
}

macro_rules! aim_rows {
    ($sniper:literal, $field:ident, $title:literal, $horizontal:literal, $vertical:literal) => {&[
        ($title, Value::List(
            |s| s.$field as i32,
            |s, value| s.$field = AimProfile::from_index(value),
            &[c"Custom", c"Precision", c"Balanced", c"Responsive"],
        )),
        ($horizontal, aim_slider!($sniper, x, 0.01, 3.0, 0.05)),
        ($vertical, aim_slider!($sniper, y, 0.01, 3.0, 0.05)),
        (c"Slow Movement Gain", aim_slider!($sniper, fine, 0.1, 1.0, 0.05)),
        (c"Fast Movement Gain", aim_slider!($sniper, fast, 1.0, 4.0, 0.05)),
        (c"Acceleration Start (deg/s)", Value::Float(
            |s| s.aim_tuning($sniper).start, |s, v| s.aim_tuning_mut($sniper).set_start(v), 0.0, 100.0, 1.0,
        )),
        (c"Acceleration End (deg/s)", Value::Float(
            |s| s.aim_tuning($sniper).end, |s, v| s.aim_tuning_mut($sniper).set_end(v), 0.0, 300.0, 1.0,
        )),
        (c"Restore Selected Profile", Value::RestoreProfile(|s| s.restore_aim($sniper))),
    ]};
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
macro_rules! recenter_gesture {
    ($($field:ident).+) => {
        Value::List(
            |s| s.$($field).+ as i32,
            |s, value| s.$($field).+ = RecenterGesture::from_index(value),
            &[c"Off", c"One-Finger Double Tap", c"Two-Finger Tap"],
        )
    };
}
macro_rules! steering_slider {
    ($field:ident, $set:ident, $min:literal, $max:literal, $step:literal) => {
        Value::Float(|s| s.steering_tuning().$field, |s, value| s.steering_tuning_mut().$set(value), $min, $max, $step)
    };
    ($field:ident, $min:literal, $max:literal, $step:literal) => {
        Value::Float(|s| s.steering_tuning().$field, |s, value| s.steering_tuning_mut().$field = value, $min, $max, $step)
    };
}

macro_rules! lateral_slider {
    ($vehicle:ident, $edit:ident, $field:ident, $set:ident, $min:literal, $max:literal, $step:literal) => {
        Value::Float(|s| s.$vehicle().tuning().$field, |s, value| s.$edit().tuning_mut().$set(value), $min, $max, $step)
    };
    ($vehicle:ident, $edit:ident, $field:ident, $min:literal, $max:literal, $step:literal) => {
        Value::Float(|s| s.$vehicle().tuning().$field, |s, value| s.$edit().tuning_mut().$field = value, $min, $max, $step)
    };
}

macro_rules! flight_angle {
    ($vehicle:ident, $field:ident, $set:ident, $min:literal, $max:literal, $step:literal) => {
        Value::Float(|s| s.$vehicle.$field, |s, value| s.$vehicle.$set(value), $min, $max, $step)
    };
}

const fn diagnostics(mode: VehicleMode) -> [Row; 2] {
    [(c"Record Inputs", Value::RecordInputs(mode)), (c"Save Capture", Value::SaveCapture(mode))]
}

macro_rules! diagnostics {
    ($label:literal, $vehicle:ident) => { ($label, &diagnostics(VehicleMode::$vehicle)) };
}

macro_rules! lateral_rows {
    ($vehicle:ident, $edit:ident) => {&[
            (c"Gyro Steering", Value::Bool(|s| s.$vehicle().enabled, |s, enabled| s.$edit().enabled = enabled)),
            (c"Steering Mode", Value::List(
                |s| s.$vehicle().mode as i32,
                |s, value| s.$edit().mode = SteeringMode::from_index(value),
                &[c"Wheel (A)", c"Side Tilt (B)", c"Auto (Grip)"],
            )),
            (c"Steering Touchpad Gate", Value::List(
                |s| s.$vehicle().touch_gate as i32,
                |s, value| s.$edit().touch_gate = TouchGate::Off.cycle(value),
                &[c"Off", c"Enable on Touch", c"Pause on Touch"],
            )),
            (c"Reset Center", Value::List(
                |s| s.$vehicle().recenter_gesture as i32,
                |s, value| s.$edit().recenter_gesture = RecenterGesture::from_index(value),
                &[c"Off", c"One-Finger Double Tap", c"Two-Finger Tap"],
            )),
            (c"Invert Steering", Value::Bool(|s| s.$vehicle().invert, |s, inverted| s.$edit().invert = inverted)),
            (c"Steering Profile", Value::List(
                |s| s.$vehicle().profile as i32,
                |s, value| s.$edit().profile = SteeringProfile::from_index(value),
                &[c"Custom", c"Responsive", c"Balanced", c"Comfort"],
            )),
            (c"Steering Sensitivity", lateral_slider!($vehicle, $edit, sensitivity, 0.2, 5.0, 0.1)),
            (c"Steering Lock (degrees)", lateral_slider!($vehicle, $edit, lock_deg, set_lock, 10.0, 90.0, 1.0)),
            (c"Steering Deadzone (degrees)", lateral_slider!($vehicle, $edit, deadzone_deg, set_deadzone, 0.0, 15.0, 0.5)),
            (c"Steering Response Curve", lateral_slider!($vehicle, $edit, expo, 0.0, 1.0, 0.05)),
            (c"Steering Smoothing (ms)", lateral_slider!($vehicle, $edit, smoothing_ms, 0.0, 100.0, 5.0)),
            (c"High-Speed Center Softening (%)", Value::Float(
                |s| s.$vehicle().tuning().speed_softening * 100.0,
                |s, value| s.$edit().tuning_mut().speed_softening = value / 100.0,
                0.0, 80.0, 5.0,
            )),
            (c"Restore Selected Profile", Value::RestoreProfile(|s| s.$edit().reset_profile())),
    ]};
}

macro_rules! flight_rows {
    ($vehicle:ident, $label:literal) => {&[
            ($label, switch!($vehicle.enabled)),
            (c"Flight Touchpad Gate", touch_gate!($vehicle.touch_gate)),
            (c"Reset Center", recenter_gesture!($vehicle.recenter_gesture)),
            (c"Flight Deadzone (degrees)", flight_angle!($vehicle, deadzone_deg, set_deadzone, 0.0, 15.0, 0.5)),
            (c"Roll Sensitivity", slider!($vehicle.roll_sensitivity, 0.2, 5.0, 0.1)),
            (c"Full Roll Input (degrees)", flight_angle!($vehicle, roll_lock_deg, set_roll_lock, 10.0, 90.0, 1.0)),
            (c"Invert Roll", switch!($vehicle.invert_roll)),
            (c"Pitch Sensitivity", slider!($vehicle.pitch_sensitivity, 0.2, 5.0, 0.1)),
            (c"Full Pitch Input (degrees)", flight_angle!($vehicle, pitch_lock_deg, set_pitch_lock, 10.0, 90.0, 1.0)),
            (c"Invert Pitch", switch!($vehicle.invert_pitch)),
    ]};
}

macro_rules! activation_rows {
    ($mode:ident, $custom:ident, $threshold:ident) => {
        &[
            (c"Activation", Value::List(
                |s| s.$mode.menu_index(), |s, v| s.$mode = ActivationMode::L2Hold.cycle(v),
                &[c"Hold L2", c"Weapon Held", c"L2 or Weapon", c"L2 and Weapon", c"Always On", c"Off"],
            )),
            (c"Custom L2 Threshold", switch!($custom)),
            (c"L2 Start (%)", Value::Float(|s| s.$threshold, |s, v| s.$threshold = v.round(), 0.0, 100.0, 1.0)),
        ]
    };
}

pub(crate) static TABS: &[Tab] = &[
    (c"Aiming", &[
        (c"Camera Gyro", &[
            (c"Gyro Aiming", switch!(enabled)),
            (c"Aiming Touchpad Gate", touch_gate!(touch_gate)),
        ]),
        (c"On Foot", activation_rows!(activation, custom_l2_threshold, l2_threshold)),
        (c"Driver", &[
            (c"Camera Shortcut", Value::List(
                |s| s.driving as i32, |s, v| s.driving = DrivingMode::R3Toggle.cycle(v), &[c"R3 Toggle", c"Off"],
            )),
            (c"Aim When Armed", switch!(driver_aim_priority)),
        ]),
        (c"Passenger", activation_rows!(passenger_activation, passenger_custom_l2_threshold, passenger_l2_threshold)),
        (c"General Aim", aim_rows!(false, aim_profile, c"Aim Profile", c"Horizontal Sensitivity", c"Vertical Sensitivity")),
        (c"Sniper Rifles", aim_rows!(true, sniper_profile, c"Sniper Profile", c"Sniper Horizontal", c"Sniper Vertical")),
        (c"Shared Aim Settings", &[
            (c"Gyro Space", Value::List(|s| s.space as i32, |s, v| s.space = GyroSpace::Player.cycle(v), &[c"Player Space", c"World Space", c"Local Pad"])),
            (c"Invert Horizontal", Value::Bool(|s| s.gain_x.is_sign_negative(), |s, b| s.gain_x = s.gain_x.abs() * if b { -1.0 } else { 1.0 })),
            (c"Invert Vertical", Value::Bool(|s| s.gain_y.is_sign_negative(), |s, b| s.gain_y = s.gain_y.abs() * if b { -1.0 } else { 1.0 })),
            (c"Deadzone (deg/s)", slider!(deadzone_dps, 0.0, 5.0, 0.1)),
            (c"Stabilization (deg/s)", slider!(tightening_dps, 0.0, 20.0, 0.5)),
            (c"Smoothing (ms)", slider!(smoothing_ms, 0.0, 50.0, 2.0)),
        ]),
        (c"Trigger Assist", &[
            (c"R2 Assist", Value::List(
                |s| i32::from(s.sniper_r2_freeze) + 2 * i32::from(s.r2_precision),
                |s, i| {
                    s.sniper_r2_freeze = matches!(i, 1 | 3);
                    s.r2_precision = matches!(i, 2 | 3);
                },
                &[c"Off", c"Freeze", c"Precision", c"Precision + Freeze"],
            )),
            (c"R2 Weapon Filter", Value::List(
                |s| s.r2_freeze_mode as i32, |s, i| s.r2_freeze_mode = FreezeMode::from_index(i as u32),
                &[c"Sniper Rifles", c"Scoped Weapons", c"All Weapons"],
            )),
            (c"Require L2", switch!(r2_require_l2)),
            (c"Freeze Start (%)", slider!(sniper_r2_threshold, 0.0, 100.0, 1.0)),
            (c"Precision Start (%)", slider!(r2_precision_threshold, 0.0, 100.0, 1.0)),
            (c"Precision Speed (%)", slider!(r2_precision_gain, 1.0, 100.0, 1.0)),
            (c"Freeze Trigger", Value::List(
                |s| i32::from(s.r2_use_fallback), |s, i| s.r2_use_fallback = i == 1,
                &[c"Adaptive Stop", c"R2 Fallback"],
            )),
            (c"R2 Fallback (%)", slider!(r2_freeze_fallback, 1.0, 100.0, 1.0)),
        ]),
        (c"Aim Multipliers", &[
            (c"Automatic Zoom Compensation (%)", slider!(scope_matching, 0.0, 100.0, 5.0)),
            (c"Shoulder Aim", slider!(aim_multipliers.shoulder, 0.5, 1.5, 0.05)),
            (c"Zoomed Shoulder Aim", slider!(aim_multipliers.close_shoulder, 0.5, 1.5, 0.05)),
            (c"Red Dot & Holographic", slider!(aim_multipliers.sight, 0.5, 1.5, 0.05)),
            (c"Magnified Scope", slider!(aim_multipliers.scope, 0.5, 1.5, 0.05)),
        ]),
        (ZOOM_SECTIONS[0], zoom_rows!(zoom_3_9,
            0 => c"Multiplier at 3x (Min)", 1 => c"Multiplier at 4x", 2 => c"Multiplier at 5x",
            3 => c"Multiplier at 6x", 4 => c"Multiplier at 7x", 5 => c"Multiplier at 8x",
            6 => c"Multiplier at 9x (Max)",
        )),
        (ZOOM_SECTIONS[1], zoom_rows!(zoom_4_12,
            0 => c"Multiplier at 4x (Min)", 1 => c"Multiplier at 5x", 2 => c"Multiplier at 6x",
            3 => c"Multiplier at 7x", 4 => c"Multiplier at 8x", 5 => c"Multiplier at 9x",
            6 => c"Multiplier at 10x", 7 => c"Multiplier at 11x", 8 => c"Multiplier at 12x (Max)",
        )),
    ]),
    (c"4 Wheels", &[
        (c"Cars & Trucks", &[
            (c"Gyro Steering", switch!(steering)),
            (c"Steering Mode", Value::List(
                |s| s.steering_mode as i32,
                |s, value| s.steering_mode = SteeringMode::from_index(value),
                &[c"Wheel (A)", c"Side Tilt (B)", c"Auto (Grip)"],
            )),
            (c"Steering Touchpad Gate", touch_gate!(steering_touch_gate)),
            (c"Reset Center", recenter_gesture!(steering_recenter_gesture)),
            (c"Invert Steering", switch!(steering_invert)),
            (c"Steering Profile", Value::List(
                |s| s.steering_profile as i32,
                |s, value| s.steering_profile = SteeringProfile::from_index(value),
                &[c"Custom", c"Responsive", c"Balanced", c"Comfort"],
            )),
            (c"Steering Sensitivity", steering_slider!(sensitivity, 0.2, 5.0, 0.1)),
            (c"Steering Lock (degrees)", steering_slider!(lock_deg, set_lock, 10.0, 90.0, 1.0)),
            (c"Steering Deadzone (degrees)", steering_slider!(deadzone_deg, set_deadzone, 0.0, 15.0, 0.5)),
            (c"Steering Response Curve", steering_slider!(expo, 0.0, 1.0, 0.05)),
            (c"Steering Smoothing (ms)", steering_slider!(smoothing_ms, 0.0, 100.0, 5.0)),
            (c"High-Speed Center Softening (%)", Value::Float(
                |s| s.steering_tuning().speed_softening * 100.0,
                |s, value| s.steering_tuning_mut().speed_softening = value / 100.0,
                0.0, 80.0, 5.0,
            )),
            (c"Restore Selected Profile", Value::RestoreProfile(Settings::reset_steering_profile)),
        ]),
        (c"Quads", lateral_rows!(quad, quad_mut)),
        diagnostics!(c"Car & Truck Diagnostics", Car),
        diagnostics!(c"Quad Diagnostics", Quad),
    ]),
    (c"2 Wheels", &[
        (c"Motorcycles", lateral_rows!(motorcycle, motorcycle_mut)),
        (c"Bicycles", lateral_rows!(bicycle, bicycle_mut)),
        diagnostics!(c"Motorcycle Diagnostics", Motorcycle),
        diagnostics!(c"Bicycle Diagnostics", Bicycle),
    ]),
    (c"Marine", &[
        (c"Boats", lateral_rows!(boat, boat_mut)),
        (c"Jet Skis", lateral_rows!(watercraft, watercraft_mut)),
        diagnostics!(c"Boat Diagnostics", Boat),
        diagnostics!(c"Jet Ski Diagnostics", Watercraft),
    ]),
    (c"Aircraft", &[
        (c"Planes", flight_rows!(plane, c"Gyro Flight")),
        (c"Helicopters", flight_rows!(helicopter, c"Gyro Helicopter")),
        diagnostics!(c"Plane Diagnostics", Plane),
        diagnostics!(c"Helicopter Diagnostics", Helicopter),
    ]),
    (c"Other", &[
        (c"Calibration", &[
            (c"Auto Calibrate", switch!(auto_calibrate)),
            (c"Hold L1 + R1 / LB + RB to Pause Gyro", switch!(shoulder_clutch)),
        ]),
        (c"Vehicle Adaptation", &[
            (c"Automatic Vehicle Response", switch!(adaptive_vehicle_response)),
            (c"Response Toggle Key", Value::List(
                |s| s.response_key_index(), Settings::set_response_key_index,
                &[c"Unbound", c"Home", c"End", c"F1", c"F2", c"F3", c"F4", c"F5", c"F6", c"F7", c"F8", c"F9", c"F10", c"F11", c"F12"],
            )),
            (c"Response Controller Shortcut", Value::List(
                |s| s.response_toggle_pad as i32,
                |s, value| s.response_toggle_pad = ResponseTogglePad::from_index(value),
                &[c"Unbound", c"Hold Right Touchpad Edge", c"R3 + D-pad Left"],
            )),
            (c"Response Strength (%)", Value::Float(
                |s| s.vehicle_response_strength * 100.0,
                |s, value| s.vehicle_response_strength = value / 100.0,
                0.0, 100.0, 5.0,
            )),
        ]),
        (c"Menu Shortcuts", &[
            (c"Keyboard Menu Shortcut", Value::Bool(|s| s.menu_hotkey().is_some(), Settings::set_keyboard_menu)),
            (c"Controller Menu Shortcut", switch!(controller_menu)),
        ]),
        (c"Plugin Settings", &[
            (c"Check for Updates", switch!(check_updates)),
            (c"Button Remapping", Value::OpenRemapping),
        ]),
    ]),
    (c"Remapping", &[(c"Controller to Keyboard", &[
        (c"Choose a Button or Combo", Value::OpenRemapping),
    ])]),
];

pub(crate) fn tab_rows(tab: usize) -> impl Iterator<Item = &'static Row> {
    tab_sections_rows(tab).map(|(_, row)| row)
}

pub(crate) fn tab_sections_rows(tab: usize) -> impl Iterator<Item = (&'static CStr, &'static Row)> {
    TABS[tab].1.iter().flat_map(|&(heading, rows)| rows.iter().map(move |row| (heading, row)))
}

pub(crate) fn tab_lines(tab: usize) -> impl Iterator<Item = (&'static CStr, &'static CStr, Option<Value>)> {
    TABS[tab].1.iter().flat_map(|&(heading, rows)| {
        std::iter::once((heading, heading, None))
            .chain(rows.iter().map(move |&(label, value)| (heading, label, Some(value))))
    })
}

pub(crate) fn requires_vise(tab: &CStr, section: &CStr, label: &str) -> bool {
    [c"2 Wheels", c"Marine", c"Aircraft"].contains(&tab) || section == c"Quads"
        || section == c"Aim Multipliers" || ZOOM_SECTIONS.contains(&section)
        || matches!(label, "High-Speed Center Softening (%)" | "Automatic Vehicle Response" | "Response Strength (%)" | "Response Toggle Key" | "Response Controller Shortcut")
}

pub(crate) fn row_help(section: &CStr, label: &CStr) -> &'static CStr {
    if label == c"Restore Selected Profile" && [c"General Aim", c"Sniper Rifles"].contains(&section) {
        return c"Restore the two axis sensitivities, slow and fast gains and both speed thresholds for this profile alone. Shared settings stay unchanged.";
    }
    if ZOOM_SECTIONS.contains(&section) {
        return c"Use the marked zoom range of this optic. Aim speed blends between neighboring sliders. At 1.00 only Magnified Scope and Automatic Zoom Compensation apply.";
    }
    if label == c"Gyro Steering" {
        if [c"Quads", c"Bicycles"].contains(&section) {
            return c"Starts with your motorcycle settings. Changing any setting in this section creates independent steering settings for this type.";
        }
        if section == c"Jet Skis" {
            return c"Starts with your boat settings. Changing any setting in this section creates independent steering settings for jet skis.";
        }
    }
    match label.to_bytes() {
        b"Gyro Steering" => c"Use motion to steer this vehicle from the driver's seat. If steering pulls to one side, use Steering Touchpad Gate to pause gyro and set a new center.",
        b"Steering Mode" => c"Wheel (A): turn the controller like a wheel. Side Tilt (B): lower one grip and raise the other. Auto (Grip): use B flat or triggers-down, then blend to A as you raise the controller.",
        b"Steering Touchpad Gate" => c"Applies to this vehicle in every profile. With Pause on Touch, touch to pause gyro, hold the controller straight and release to recenter. The left stick still works.",
        b"Steering Profile" => c"Each vehicle saves six tuning sliders per profile. Balanced is a starting point, Responsive turns quicker and Comfort softens small corrections. Every profile can be edited.",
        b"Restore Selected Profile" => c"Reset the six tuning sliders in the selected profile to its original values. Custom returns to factory tuning.",
        b"Steering Sensitivity" => c"Scales how much steering the same tilt gives you. Start at 1.0. Raise it for quicker turns and lower it for finer control.",
        b"Steering Deadzone (degrees)" => c"Controller tilt ignored around center. Try 1.5 to 2 degrees. The deadzone must be at least 5 degrees smaller than the steering lock.",
        b"Steering Lock (degrees)" => c"Controller tilt needed for full steering at sensitivity 1.0. Try 45 degrees. The lock must be at least 5 degrees above the deadzone.",
        b"Invert Steering" => c"Reverse the direction of gyro steering. The left stick keeps its usual direction.",
        b"Steering Response Curve" => c"Higher values soften small movements around center while keeping full steering at the end. Try 0.55 for precise corrections.",
        b"Steering Smoothing (ms)" => c"Higher values reduce jitter and add lag. Try 20 ms. Zero disables profile smoothing. Low-speed assistance and Automatic Vehicle Response can still smooth steering.",
        b"High-Speed Center Softening (%)" => c"Reduces small gyro corrections by up to this percentage. It starts at 25 km/h, reaches the setting at 100 km/h and stays there at any higher speed. Try 25%.",
        b"Automatic Vehicle Response" => c"Fine-tunes small gyro movements for the vehicle and its speed, after your profile is applied. The curves are built into the plugin. Full steering range and stick priority still apply.",
        b"Response Toggle Key" => c"Press this key in-game to turn automatic vehicle response on or off. A notification shows the new state. Choose Unbound to disable the shortcut. Use a different key from your menu shortcut and other game bindings.",
        b"Response Controller Shortcut" => c"With vehicle gyro active, hold R3 then tap Left. This reserves Left on that pad until release. Or hold the right quarter of the touchpad for about half a second, then lift without clicking.",
        b"Response Strength (%)" => c"Scales automatic sensitivity and smoothing. At 50%, the plugin applies half its correction. At 0%, correction stops. Your profile and speed assists stay active.",
        b"Aiming Touchpad Gate" => c"Controls camera gyro activation. Enable on Touch uses gyro with a finger on the touchpad. Pause on Touch pauses it with a finger on the touchpad. Off ignores touch.",
        b"Reset Center" => c"Choose one gesture to set your neutral grip. Double-tap with one finger or tap once with two, without clicking. With Pause on Touch, releasing the pad also recenters, even if Reset Center is Off.",
        b"Flight Touchpad Gate" => c"Controls gyro for this aircraft type. With Pause on Touch, hold the controller in a neutral grip and release the touchpad to recenter roll and pitch. The left stick stays available.",
        b"Record Inputs" => c"Keep up to 10 minutes of active input for this vehicle type. Turn recording off or leave the vehicle to pause its timer. Save the capture before quitting.",
        b"Save Capture" => c"Stop recording for this vehicle type and export its data to a named folder in mods/GyroAim-captures. Save your capture before closing the game.",
        b"Gyro Flight" => c"Tilt the controller to roll and pitch from the pilot seat of a fixed-wing plane. Your grip on entry sets the neutral position.",
        b"Gyro Helicopter" => c"Tilt the controller to roll and pitch from the helicopter pilot seat. Your grip on entry sets the neutral position. The stick stays available.",
        b"Roll Sensitivity" => c"Higher values bank the aircraft more for the same sideways tilt.",
        b"Pitch Sensitivity" => c"Higher values move the nose more when you raise or lower the trigger edge.",
        b"Flight Deadzone (degrees)" => c"Ignore small movements around the neutral grip. The deadzone must be at least 5 degrees below full input on both axes.",
        b"Full Roll Input (degrees)" => c"Sideways tilt needed to reach full roll at sensitivity 1.0. It must be at least 5 degrees above the deadzone.",
        b"Full Pitch Input (degrees)" => c"Forward or backward tilt needed to reach full pitch at sensitivity 1.0. It must be at least 5 degrees above the deadzone.",
        b"Invert Roll" => c"Reverse the gyro direction for banking.",
        b"Invert Pitch" => c"Reverse the gyro direction for raising and lowering the nose.",
        b"Gyro Aiming" => c"Enable camera gyro when your chosen activation condition is met. Each vehicle type has its own switch for motion steering or flight.",
        b"Horizontal Sensitivity" => c"Sets how far the camera turns left or right for the same controller movement.",
        b"Vertical Sensitivity" => c"Sets how far the camera moves up or down for the same controller movement.",
        b"R2 Assist" => c"Slow gyro aim, pause it, or use both in sequence. Stick input and firing stay active.",
        b"R2 Weapon Filter" => c"Apply trigger assist to sniper rifles, magnified sights or all drawn weapons. Binoculars are excluded.",
        b"Require L2" => c"Hold L2 / LT for R2 Assist. Turn off to allow any weapon matching the filter while camera gyro is active.",
        b"Freeze Start (%)" => c"Sets when Freeze alone pauses gyro. In Precision + Freeze, use Freeze Trigger instead.",
        b"Precision Start (%)" => c"Trigger travel that starts precision in both precision modes. Leave room before the adaptive stop.",
        b"Precision Speed (%)" => c"Share of slow movement gain used for fine corrections. Fast movements are limited.",
        b"Freeze Trigger" => c"In Precision + Freeze, pause at trigger resistance or select R2 Fallback to choose a fixed point. Ease back to resume precision.",
        b"R2 Fallback (%)" => c"Choose how far to pull R2 before gyro pauses. Select R2 Fallback in Freeze Trigger to use this even on a DualSense.",
        b"Sniper Horizontal" => c"Left and right sensitivity for sniper aim and binoculars. Both use the general horizontal inversion.",
        b"Sniper Vertical" => c"Up and down sensitivity for sniper aim and binoculars. Both use the general vertical inversion.",
        b"Invert Horizontal" => c"Reverse left and right for general aim, sniper rifles and binoculars. Steering keeps its own inversion.",
        b"Invert Vertical" => c"Reverse up and down for general aim, sniper rifles and binoculars. Flight keeps its own pitch inversion.",
        b"Activation" => c"Choose when gyro aiming starts for this role. L2 and Weapon requires holding L2 / LT with a weapon drawn. L2 or Weapon accepts either.",
        b"Custom L2 Threshold" => c"Use L2 Start for trigger-based gyro activation. Off restores the 15% press and 10% release thresholds.",
        b"L2 Start (%)" => c"With Custom L2 Threshold on, pull L2 / LT this far to start gyro aim. 100% requires a full pull. 0% accepts any movement.",
        b"Camera Shortcut" => c"Toggle camera gyro with R3 in the driver or pilot seat. L2 / LT stays available for braking. Steering takes priority unless Aim When Armed takes over.",
        b"Aim When Armed" => c"Draw a weapon as the driver to aim with gyro without holding L2, even if Camera Shortcut is Off. Steer with the stick. Holster to recenter and resume gyro steering.",
        b"Gyro Space" => c"Choose the reference for aiming motion. Player Space follows your grip, World Space follows gravity, and Local Pad uses fixed controller axes.",
        b"Smoothing (ms)" => c"Smooth general and sniper aim. Increase this for steadier movement or lower it for a faster response.",
        b"Stabilization (deg/s)" => c"Soften small movements above the deadzone for both aim profiles. Raise this for steadier aim.",
        b"Deadzone (deg/s)" => c"Ignore gyro movement up to this speed in both aim profiles. Lower it if fine adjustments feel stuck.",
        b"Slow Movement Gain" => c"Multiplier for small corrections below Acceleration Start. At 0.50 the same movement turns the camera half as far.",
        b"Fast Movement Gain" => c"Multiplier for quick turns above Acceleration End. At 1.50 a fast movement turns the camera 50% farther.",
        b"Acceleration Start (deg/s)" => c"Controller speed where sensitivity starts to increase. Raise this to keep more of your movements at the slow gain.",
        b"Acceleration End (deg/s)" => c"Controller speed where sensitivity reaches the fast gain. Raise this for a longer transition or lower it for quicker turns.",
        b"Aim Profile" => c"Select six saved settings for general aim. Precision favors fine adjustments and Responsive speeds up turns. All four profiles are editable.",
        b"Sniper Profile" => c"Select six saved settings used while aiming a sniper rifle. Other scoped weapons use General Aim. Restore Selected Profile resets this sniper profile only.",
        b"Automatic Zoom Compensation (%)" => c"Zoom makes small hand movements look bigger. Raise this to slow gyro as you zoom in and avoid overshooting. Lower it to follow moving targets faster.",
        b"Shoulder Aim" => c"Normal over-the-shoulder aim. Raise it for quicker turns before zooming. A value of 1.00 keeps the current response.",
        b"Zoomed Shoulder Aim" => c"Closer third-person aim while the camera stays behind your character. Lower it for smaller corrections. Looking through a sight uses a separate setting.",
        b"Red Dot & Holographic" => c"Applies when looking through a micro sight, red dot or holographic sight. A value of 1.00 keeps the current response.",
        b"Magnified Scope" => c"Base multiplier for fixed and variable scopes. Set 0.80 for 20% slower aim. Use the sliders below to fine-tune each zoom range.",
        b"Auto Calibrate" => c"Learn sensor drift while the controller is still and camera gyro is idle. On DualSense and DualShock 4, the correction applies to aiming, steering and flight.",
        b"Hold L1 + R1 / LB + RB to Pause Gyro" => c"Temporarily suspend aiming, steering and flight gyro while you hold both shoulder buttons.",
        b"Keyboard Menu Shortcut" => c"Enable the configured menu key (F4 by default), including its Shift reload shortcut.",
        b"Controller Menu Shortcut" => c"Enable R1 / RB + D-pad Down for the standalone menu. Turn this off to use that combo for gameplay.",
        b"Check for Updates" => c"Check GitHub once per session for a newer gVIro Aim release.",
        b"Button Remapping" | b"Choose a Button or Combo" => c"Detect or browse controller buttons and combos without leaving Pause.",
        _ => c"",
    }
}
