// SPDX-License-Identifier: GPL-3.0-or-later
//! Contextual help shared by the pause page and both overlays.

use std::ffi::CStr;

use super::{Value, ZOOM_SECTIONS, row_help};
use crate::config::{ActivationMode, AimProfile, Settings};

// Entries follow the displayed choices, which can differ from the INI order.
fn choice_help(label: &CStr) -> &'static [&'static str] {
    match label.to_bytes() {
        b"Activation" => &[
            "Hold L2 / LT to aim with gyro. Release to stop. Use Custom L2 Threshold to adjust the required pull.",
            "Drawing a weapon activates gyro. If weapon detection is unavailable, hold L2 / LT instead.",
            "Either holding L2 / LT or drawing a weapon enables gyro. Release the trigger and holster to stop.",
            "Hold L2 / LT with a weapon drawn. Both are required. Weapon detection must be available.",
            "Camera gyro stays active for this role. The touchpad gate and gyro pause still apply.",
            "Disable gyro aim for this role. The other roles keep their own activation settings.",
        ],
        b"Custom L2 Threshold" => &[
            "L2 / LT starts gyro aim at 15% travel and stops below 10%. Turn this on to use L2 Start instead.",
            "L2 Start sets how far to pull L2 / LT for this role. Choose Hold L2 or L2 and Weapon to require a pull.",
        ],
        b"Camera Shortcut" => &[
            "Press R3 to toggle camera gyro as a driver or pilot. Steering takes priority. L2 / LT never starts driver aim.",
            "Disables the driver camera shortcut. Aim When Armed can still switch from steering to aiming.",
        ],
        b"Aim When Armed" => &[
            "Gyro steering keeps priority when you draw a weapon. Turn this on to steer with the stick and aim with gyro.",
            "Draw a weapon to switch gyro from steering to aiming, even with camera gyro set to Off. Holster to resume steering.",
        ],
        b"Gyro Space" => &[
            "Player Space adapts to your grip as you tilt the controller. Try this first if you change posture often.",
            "World Space uses gravity as the vertical reference when you turn the controller.",
            "Local Pad uses the controller's own axes. Tilting the controller changes the direction of your aim.",
        ],
        b"Aiming Touchpad Gate" => &[
            "Touching the pad has no effect on camera gyro. Activation and gyro pause still apply.",
            "Keep a finger on the touchpad to allow camera gyro. The activation condition must also be met.",
            "Touch the pad to pause camera gyro while you adjust your grip. Lift your finger to resume.",
        ],
        b"R2 Assist" => &[
            "The trigger has no effect on gyro speed. Your aim profile and scope settings still apply.",
            "Pause gyro at Freeze Start. Release R2 / RT to resume. The stick and trigger still work.",
            "A light pull slows gyro for small corrections. Fast turns are limited. Keep tracking through the shot.",
            "Pull lightly for fine aim. Pull farther to freeze. Ease back to fine aim, or let go for normal speed. Choose the freeze point under Freeze Trigger.",
        ],
        b"Freeze Trigger" => &[
            "Freeze when you feel the DualSense stop. If the pad reports no stop, the R2 Fallback slider takes over. Ease off to aim again.",
            "Freeze at the R2 Fallback percentage, even on a DualSense. Set it above the resistance point to keep adjusting aim as you press through it.",
        ],
        b"R2 Weapon Filter" => &[
            "Sniper Rifles checks the weapon type, even in shoulder aim. Other rifles with scopes are excluded.",
            "Scoped Weapons requires looking through a magnified scope via VISE or PengVIn. Shoulder aim and red dots stay live.",
            "All Weapons includes any drawn weapon, with or without a sight. Binoculars are excluded.",
        ],
        b"Require L2" => &[
            "R2 Assist can work without L2 / LT while camera gyro is active and the filter matches. Activation and touchpad settings still apply.",
            "Hold L2 / LT and match the weapon filter to use R2 Assist. In the driver seat L2 is the brake, so turn this off to use assist there.",
        ],
        b"Steering Mode" => &[
            "Wheel (A) uses rotation in the controller face. Hold it upright and turn it like a steering wheel.",
            "Side Tilt (B) uses the height difference between the grips. Lower the left grip to turn left before inversion.",
            "Auto uses Side Tilt flat or with triggers down. Raise the controller upright to blend smoothly into Wheel.",
        ],
        b"Steering Profile" => &[
            "Custom keeps six independent sliders for this vehicle type. Restore Selected Profile returns them to factory values.",
            "Responsive starts with shorter travel and less smoothing for quick turns. Your edits stay with this profile.",
            "Balanced starts with moderate smoothing and softer small corrections. Your edits stay with this profile.",
            "Comfort starts with longer travel and more smoothing for steadier turns. Your edits stay with this profile.",
        ],
        b"Steering Touchpad Gate" | b"Flight Touchpad Gate" => &[
            "Touching the pad never pauses motion controls. Reset Center can still use a tap gesture.",
            "Hold a finger on the touchpad to use motion controls. Lift it to use the stick alone.",
            "Touch to pause gyro, hold the controller straight and release to recenter. The stick stays available.",
        ],
        b"Reset Center" => &[
            "Tap gestures are disabled. With Pause on Touch, releasing the pad still resets the center.",
            "Hold the controller in a neutral grip and tap twice with one finger. No click required. Works with the touchpad gate off.",
            "Hold the controller in a neutral grip and tap once with two fingers. No click required. Works with the touchpad gate off.",
        ],
        b"Automatic Vehicle Response" => &[
            "Only your vehicle tuning and speed assists apply. Turn this on to even out small corrections across vehicles.",
            "Adapts small movements to the vehicle and its speed after your profile. The stick keeps priority. Set the amount below.",
        ],
        b"Response Controller Shortcut" => &[
            "The controller shortcut is disabled. You can still toggle Automatic Vehicle Response from this menu or its keyboard shortcut.",
            "With vehicle gyro active, hold the right quarter of the touchpad for about half a second and lift without clicking.",
            "With vehicle gyro active, hold R3 and tap D-pad Left. Left is reserved on that pad until release.",
        ],
        _ => &[],
    }
}

fn profile_help(s: &Settings, sniper: bool) -> String {
    let profile = s.selected_aim(sniper);
    let t = s.aim_tuning(sniper);
    let target = if sniper { "Sniper aim" } else { "General aim" };
    let shape = if profile == AimProfile::Custom { "linear" } else { "smooth" };
    if t.fine == t.fast {
        return format!("{target} uses constant {:.2}x gain. Adjust slow or fast gain to enable a {shape} transition. Each profile saves six sliders.", t.fine);
    }
    let status = if t == profile.factory() { "Factory" } else { "Edited" };
    format!("{target}. {status} {profile:?} uses a {shape} transition from {:.2}x to {:.2}x over {} to {} deg/s. Six sliders saved independently.",
        t.fine, t.fast, t.start, t.end)
}

fn axis_help(s: &Settings, sniper: bool, axis: usize) -> String {
    let profile = s.selected_aim(sniper);
    let t = s.aim_tuning(sniper);
    let gain = s.gains(sniper)[axis];
    let direction = if gain.is_sign_negative() { "Inverted. " } else { "" };
    let extra = if sniper { " Binoculars use this slider with Aim Profile." } else { " Snipers use their own sliders." };
    format!("{direction}With {profile:?}, slow moves use {:.2}x and fast turns {:.2}x before zoom.{extra}",
        gain.abs() * t.fine, gain.abs() * t.fast)
}

fn curve_help(label: &[u8], s: &Settings, sniper: bool) -> Option<String> {
    let t = s.aim_tuning(sniper);
    let profile = s.selected_aim(sniper);
    Some(match label {
        b"Aim Profile" | b"Sniper Profile" => profile_help(s, sniper),
        b"Horizontal Sensitivity" | b"Sniper Horizontal" => axis_help(s, sniper, 0),
        b"Vertical Sensitivity" | b"Sniper Vertical" => axis_help(s, sniper, 1),
        b"Slow Movement Gain" => format!("Up to {} deg/s, small movements use {:.2}x gain on both axes. Lower this for smaller corrections.", t.start, t.fine),
        b"Fast Movement Gain" => format!("At {} deg/s and above, quick turns use {:.2}x gain on both axes. Raise this to track faster.", t.end, t.fast),
        b"Acceleration Start (deg/s)" | b"Acceleration End (deg/s)" if t.fine == t.fast =>
            "Slow and fast gains are equal, so these speeds have no effect. Adjust either gain to enable acceleration.".into(),
        b"Acceleration Start (deg/s)" | b"Acceleration End (deg/s)" if t.end <= t.start =>
            format!("Gain jumps above {} deg/s. Set the end higher than the start for a gradual transition.", t.start),
        b"Acceleration Start (deg/s)" =>
            format!("Gain starts rising above {} deg/s. Raise this to keep more fine control. Fast gain is reached at {} deg/s.", t.start, t.end),
        b"Acceleration End (deg/s)" =>
            format!("Gain rises from {:.2}x to {:.2}x between {} and {} deg/s. Lower the end speed to turn faster with less effort.", t.fine, t.fast, t.start, t.end),
        b"Restore Selected Profile" => {
            let base = profile.factory();
            let target = if sniper { "sniper" } else { "general" };
            format!("Reset {target} {profile:?} only. Both axes return to 1.00x, gains to {:.2}x and {:.2}x, speeds to {} and {} deg/s.",
                base.fine, base.fast, base.start, base.end)
        }
        _ => return None,
    })
}

fn multiplier_help(kind: &str, gain: f32) -> String {
    let delta = ((gain - 1.0) * 100.0).round() as i32;
    let effect = match delta {
        0 => "unchanged".to_owned(),
        1.. => format!("{delta}% faster"),
        _ => format!("{}% slower", -delta),
    };
    format!("{kind} Both axes are {effect} after Automatic Zoom Compensation.")
}

pub(crate) fn help_text(section: &CStr, label: &CStr, entry: Value, s: &Settings) -> String {
    let key = label.to_bytes();
    if key == b"L2 Start (%)" || key == b"Custom L2 Threshold" {
        let (mode, custom, press) = if section == c"Passenger" {
            (s.passenger_activation, s.passenger_custom_l2_threshold, s.passenger_l2_threshold)
        } else {
            (s.activation, s.custom_l2_threshold, s.l2_threshold)
        };
        if matches!(mode, ActivationMode::AlwaysOn | ActivationMode::Off) {
            return format!("{} ignores L2 / LT. Choose Hold L2 or L2 and Weapon to require a pull.", mode.label());
        }
        if key == b"L2 Start (%)" {
            if !custom {
                return "Turn on Custom L2 Threshold to use this slider. The current thresholds are 15% to start and below 10% to stop.".into();
            }
            if press == 0.0 {
                return "Any nonzero L2 / LT input counts as a pull. Release fully to reset. Raise this if resting a finger activates the gyro.".into();
            }
            let release = Settings::trigger_release_pct(press);
            let tip = match mode {
                ActivationMode::L2OrWeapon => " A drawn weapon also activates gyro.",
                ActivationMode::WeaponHeld => " Only used when weapon detection is unavailable.",
                _ if press == 100.0 => " Lower this if a full pull falls short.",
                _ => "",
            };
            return format!("L2 / LT counts as pressed at {press}% and releases below {release}% for gyro activation.{tip}");
        }
    }
    if ZOOM_SECTIONS.contains(&section) && let Value::Float(get, ..) = entry {
        let base = s.aim_multipliers.scope;
        let point = get(*s);
        return format!("{} on the scope dial. Aim speed blends between levels. Magnified Scope {base:.2}x times {point:.2}x gives {:.2}x after zoom compensation.",
            label.to_string_lossy(), base * point);
    }
    let choice = match entry {
        Value::Bool(get, _) => Some(usize::from(get(*s))),
        Value::List(get, ..) => Some(get(*s) as usize),
        _ => None,
    };
    if let Some(text) = choice.and_then(|i| choice_help(label).get(i)) {
        if key == b"Freeze Trigger" && !(s.r2_precision && s.sniper_r2_freeze) {
            return format!("Select Precision + Freeze to use this. {text}");
        }
        if key == b"R2 Weapon Filter" && !s.r2_assist() {
            return format!("R2 Assist is off. {text}");
        }
        if key == b"Require L2" && !s.r2_require_l2
            && matches!(s.activation, ActivationMode::L2Hold | ActivationMode::L2AndWeapon)
        {
            return "R2 Assist follows the weapon filter. Activation still requires L2 on foot. Choose Weapon Held to use it without L2.".into();
        }
        if key == b"Camera Shortcut" && s.driver_aim_priority {
            return "Aim When Armed takes priority with a weapon drawn. Holster to resume steering.".into();
        }
        return (*text).to_owned();
    }
    if [c"General Aim", c"Sniper Rifles"].contains(&section)
        && let Some(help) = curve_help(key, s, section == c"Sniper Rifles")
    {
        return help;
    }
    match key {
        b"Stabilization (deg/s)" if s.tightening_dps <= s.deadzone_dps =>
            "Stabilization has no effect at or below the deadzone. Set it above the deadzone to soften slow movements.".into(),
        b"Deadzone (deg/s)" if s.deadzone_dps > 0.0 && s.tightening_dps > 0.0 && s.deadzone_dps >= s.tightening_dps =>
            "The deadzone covers the entire stabilization range. Lower it to keep fine corrections while filtering drift.".into(),
        b"Smoothing (ms)" if s.smoothing_ms == 0.0 =>
            "Camera smoothing is off for both profiles. Raise this to reduce jitter at the cost of a slower response.".into(),
        b"Freeze Start (%)" if !s.sniper_r2_freeze || s.r2_precision =>
            "Only used by Freeze. In Precision + Freeze, use Freeze Trigger to choose resistance or a fixed R2 position.".into(),
        b"Precision Start (%)" if !s.r2_precision =>
            "Select Precision or Precision + Freeze. Start at 3%. Raise this if resting a finger changes your aim.".into(),
        b"Freeze Start (%)" | b"Precision Start (%)" if s.r2_start_pct() == 0.0 =>
            "The first nonzero input starts assistance. Release fully to reset. Raise this if resting a finger changes aim.".into(),
        b"Precision Start (%)" if s.r2_precision_threshold >= 100.0 && s.sniper_r2_freeze =>
            "At 100% a full pull goes straight to freeze. Lower this threshold to leave room for precision.".into(),
        b"Freeze Start (%)" | b"Precision Start (%)" => {
            let press = s.r2_start_pct();
            let release = Settings::trigger_release_pct(press);
            let stage = if s.r2_precision { "Precision starts" } else { "Gyro pauses" };
            let tip = match (s.r2_precision, s.sniper_r2_freeze, s.r2_use_fallback) {
                (true, true, true) => " Keep this below R2 Fallback.",
                (true, true, false) => " Keep this below the resistance point.",
                _ => "",
            };
            format!("{stage} at {press}% trigger travel. Release below {release}% to return to regular aim.{tip}")
        }
        b"Precision Speed (%)" if !s.r2_precision =>
            "Select Precision or Precision + Freeze to slow gyro while aiming. Try 15% for small corrections.".into(),
        b"Precision Speed (%)" =>
            format!("A light pull slows gyro to {}% of your fine aim speed. Large turns are capped at {:.2} deg/s before zoom. Raise it if fine aim feels stuck.", s.r2_precision_gain, s.r2_precision_gain * 0.12),
        b"R2 Fallback (%)" if !(s.r2_precision && s.sniper_r2_freeze) =>
            "Select Precision + Freeze, then choose R2 Fallback under Freeze Trigger to freeze at a fixed trigger position.".into(),
        b"R2 Fallback (%)" if s.r2_precision_threshold >= 100.0 =>
            "Precision Start is at 100%. Lower it to leave room for fine aim before a full pull freezes gyro.".into(),
        b"R2 Fallback (%)" => {
            let stop = s.r2_second_stage();
            let resume = s.r2_resume_pct(stop);
            let mode = if s.r2_use_fallback { "Fixed R2 travel." } else { "Only used without adaptive feedback." };
            let tip = if s.r2_freeze_fallback < stop { " Raise this above Precision Start." } else { "" };
            format!("{mode} Freeze at {stop}%. Ease below {resume}% to aim precisely again. Release fully for normal speed.{tip}")
        }
        b"Automatic Zoom Compensation (%)" if s.scope_matching == 0.0 =>
            "Off. Zoom can make a tiny hand movement sweep past your target. Raise this to slow gyro as you zoom in. Your manual multipliers still apply.".into(),
        b"Automatic Zoom Compensation (%)" if s.scope_matching == 100.0 =>
            "Full correction. As you zoom in, gyro slows so a small tilt moves the view about as far on screen as with a pistol. Lower it to track faster.".into(),
        b"Automatic Zoom Compensation (%)" =>
            format!("At {}%, zooming in slows gyro partway. Raise it if you overshoot a distant target. Lower it if you cannot keep up with a moving target.", s.scope_matching),
        b"Shoulder Aim" => multiplier_help("Normal third-person aim.", s.aim_multipliers.shoulder),
        b"Zoomed Shoulder Aim" => multiplier_help("Closer third-person aim, before looking through a sight.", s.aim_multipliers.close_shoulder),
        b"Red Dot & Holographic" => multiplier_help("Looking through a micro, red dot or holographic sight.", s.aim_multipliers.sight),
        b"Magnified Scope" => multiplier_help("Base for fixed and variable scopes. Zoom sliders multiply this value.", s.aim_multipliers.scope),
        b"Gyro Steering" if match section.to_bytes() {
            b"Quads" => s.quad.is_some(),
            b"Bicycles" => s.bicycle.is_some(),
            b"Jet Skis" => s.watercraft.is_some(),
            _ => false,
        } => "This vehicle type has independent steering settings. Enable gyro here to steer with motion and correct with the stick.".into(),
        b"Response Toggle Key" if s.response_toggle_key.is_some() && s.response_toggle_key == s.menu_hotkey() =>
            "This key is also assigned to the menu. Choose a different key to avoid a shortcut conflict.".into(),
        b"Response Toggle Key" if s.response_toggle_key.is_none() =>
            "The keyboard shortcut is disabled. Choose a key to toggle Automatic Vehicle Response while driving.".into(),
        b"Response Strength (%)" if !s.adaptive_vehicle_response =>
            "Automatic Vehicle Response is off. Enable it to apply this amount of sensitivity and smoothing correction.".into(),
        b"Response Strength (%)" =>
            format!("Applies {:.0}% of the vehicle correction to sensitivity and smoothing. Your profile and speed assists stay active.", s.vehicle_response_strength * 100.0),
        b"High-Speed Center Softening (%)" if let Value::Float(get, ..) = entry =>
            format!("Reduces small movements by up to {:.0}%. Starts at 25 km/h, reaches the limit at 100 km/h and stays there at higher speeds.", get(*s)),
        _ => row_help(section, label).to_string_lossy().into_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings_ui::{TABS, tab_sections_rows};

    fn aiming(label: &CStr, settings: &Settings) -> String {
        let (section, &(_, entry)) = tab_sections_rows(0).find(|(_, (name, _))| *name == label).unwrap();
        help_text(section, label, entry, settings)
    }

    #[test]
    fn list_descriptions_follow_the_menu_indices() {
        for tab in 0..TABS.len() {
            for (_, &(label, value)) in tab_sections_rows(tab) {
                let descriptions = choice_help(label);
                if descriptions.is_empty() { continue; }
                let count = match value {
                    Value::Bool(..) => 2,
                    Value::List(_, _, options) => options.len(),
                    _ => panic!("expected a choice row for {label:?}"),
                };
                assert_eq!(descriptions.len(), count, "{label:?}");
            }
        }
        let mut s = Settings { activation: crate::config::ActivationMode::L2AndWeapon, ..Settings::default() };
        assert!(aiming(c"Activation", &s).contains("Both are required"));
        s.activation = crate::config::ActivationMode::AlwaysOn;
        assert!(aiming(c"Activation", &s).contains("stays active"));
    }

    #[test]
    fn help_follows_edited_profile_curves_and_axes() {
        for sniper in [false, true] {
            let name = if sniper { c"Sniper Profile" } else { c"Aim Profile" };
            let mut s = Settings::default();
            let &(_, Value::List(_, set, labels)) = crate::settings_ui::tab_rows(0)
                .find(|(key, _)| *key == name).unwrap() else { panic!() };
            for index in 0..labels.len() {
                set(&mut s, index as i32);
                s.aim_tuning_mut(sniper).fast = 1.75;
                let fine = s.aim_scale(0.0, sniper);
                let fast = s.aim_scale(350.0, sniper);
                let help = aiming(name, &s);
                assert!(help.contains(&format!("{fine:.2}x")) && help.contains(&format!("{fast:.2}x")), "{help}");
            }
        }
    }

    #[test]
    fn profile_axis_and_trigger_help_track_dependent_values() {
        let mut s = Settings {
            aim_profile: AimProfile::Custom, sniper_profile: AimProfile::Precision,
            sniper_gain_x: 0.8, sniper_r2_freeze: false, r2_precision: false, ..Settings::default()
        };
        assert!(aiming(c"Sniper Horizontal", &s).contains("0.44x"));
        assert!(aiming(c"Aim Profile", &s).contains("constant"));
        s.aim_tuning_mut(true).fine = 0.25;
        assert!(aiming(c"Sniper Horizontal", &s).contains("0.20x"));
        assert!(aiming(c"R2 Weapon Filter", &s).contains("is off"));
        s.sniper_r2_freeze = true;
        s.sniper_r2_threshold = 3.0;
        assert!(!aiming(c"R2 Weapon Filter", &s).contains("is off"));
        assert!(aiming(c"Freeze Start (%)", &s).contains("below 1.5%"));
        s.sniper_r2_threshold = 0.0;
        assert!(aiming(c"Freeze Start (%)", &s).contains("first nonzero"));
        s.r2_precision = true;
        assert!(aiming(c"Precision Start (%)", &s).contains("below 1.5%"));
        assert!(aiming(c"Require L2", &s).contains("Hold L2"));
        s.r2_require_l2 = false;
        for activation in [ActivationMode::L2Hold, ActivationMode::L2AndWeapon, ActivationMode::WeaponHeld] {
            s.activation = activation;
            let help = aiming(c"Require L2", &s);
            assert!(help.contains("without L2"));
            assert_eq!(help.contains("still requires"), activation != ActivationMode::WeaponHeld);
        }
    }

    #[test]
    fn help_explains_zoom_and_the_actual_trigger_thresholds() {
        let mut s = Settings { r2_precision: true, sniper_r2_freeze: true, scope_matching: 0.0, ..Settings::default() };
        assert!(aiming(c"Automatic Zoom Compensation (%)", &s).contains("tiny hand movement"));
        s.scope_matching = 50.0;
        assert!(aiming(c"Automatic Zoom Compensation (%)", &s).contains("50%"));
        s.scope_matching = 100.0;
        assert!(aiming(c"Automatic Zoom Compensation (%)", &s).contains("pistol"));
        assert!(aiming(c"Freeze Trigger", &s).contains("DualSense stop"));
        assert!(aiming(c"R2 Fallback (%)", &s).contains("Only used without"));
        s.r2_use_fallback = true;
        s.r2_freeze_fallback = 70.0;
        assert!(aiming(c"Freeze Trigger", &s).contains("even on a DualSense"));
        let help = aiming(c"R2 Fallback (%)", &s);
        assert!(help.contains("70%") && help.contains("68%"));
        s.r2_precision_threshold = 70.0;
        let help = aiming(c"R2 Fallback (%)", &s);
        assert!(help.contains("71%") && help.contains("70.5%"));
    }

    #[test]
    fn vehicle_help_uses_the_selected_family_and_shortcuts() {
        let find = |tab, section, label, s: &Settings| {
            let (_, &(_, entry)) = tab_sections_rows(tab).find(|(h, (l, _))| *h == section && *l == label).unwrap();
            help_text(section, label, entry, s)
        };
        let mut s = Settings { quad: None, keyboard_menu: true, menu_vk: Some(0x73), response_toggle_key: Some(0x73), ..Settings::default() };
        assert!(find(1, c"Quads", c"Gyro Steering", &s).contains("motorcycle"));
        s.quad_mut().tuning_mut().speed_softening = 0.65;
        assert!(find(1, c"Quads", c"Gyro Steering", &s).contains("independent"));
        assert!(find(1, c"Quads", c"High-Speed Center Softening (%)", &s).contains("65%"));
        assert!(find(5, c"Vehicle Adaptation", c"Response Toggle Key", &s).contains("conflict"));
        s.keyboard_menu = false;
        assert!(!find(5, c"Vehicle Adaptation", c"Response Toggle Key", &s).contains("conflict"));
    }
}
