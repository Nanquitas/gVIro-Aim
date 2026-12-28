// SPDX-License-Identifier: GPL-3.0-or-later
//! What the settings overlay shows and changes, shared by the Windows drawing
//! (`menu.rs`) and the PengVIn one (`pengvin/overlay.rs`).

use crate::config::Settings;

pub const ITEM_COUNT: usize = 17;

pub fn item_row(settings: &Settings, index: usize) -> (&'static str, String) {
    let on_off = |b: bool| if b { "On".to_string() } else { "Off".to_string() };
    match index {
        0 => ("Gyro Aiming", on_off(settings.enabled)),
        1 => ("Horizontal Sens", format!("{}%", (settings.gain_x * 100.0).round() as i32)),
        2 => ("Vertical Sens", format!("{}%", (settings.gain_y.abs() * 100.0).round() as i32)),
        3 => ("Invert Vertical", on_off(settings.gain_y < 0.0)),
        4 => ("Activation", settings.activation.label().to_string()),
        5 => ("Driving Gyro", settings.driving.label().to_string()),
        6 => ("Gyro Space", settings.space.label().to_string()),
        7 => ("Smoothing", format!("{:.0} ms", settings.smoothing_ms)),
        8 => ("Stabilization", format!("{:.1} deg/s", settings.tightening_dps)),
        9 => ("Deadzone", format!("{:.1} deg/s", settings.deadzone_dps)),
        10 => ("Acceleration", format!("{:.2}x", settings.accel_max)),
        11 => ("Auto Calibrate", on_off(settings.auto_calibrate)),
        12 => ("Touchpad Gate", on_off(settings.touch_gate)),
        13 => ("Gyro Steering", on_off(settings.steering)),
        14 => ("Steering Sens", format!("{:.2}x", settings.steering_sensitivity)),
        15 => ("Steering Deadzone", format!("{:.1} deg", settings.steering_deadzone_deg)),
        16 => ("Check for Updates", on_off(settings.check_updates)),
        _ => ("", String::new()),
    }
}

pub fn adjust_item(settings: &mut Settings, index: usize, dir: i32) {
    let step_f = |v: f32, delta: f32, min: f32, max: f32| (v + delta * dir as f32).clamp(min, max);
    match index {
        0 => settings.enabled = !settings.enabled,
        1 => {
            let pct = ((settings.gain_x * 100.0).round() as i32 + dir * 5).clamp(1, 300);
            settings.gain_x = pct as f32 / 100.0;
        }
        2 => {
            let sign = if settings.gain_y < 0.0 { -1.0 } else { 1.0 };
            let pct = ((settings.gain_y.abs() * 100.0).round() as i32 + dir * 5).clamp(1, 300);
            settings.gain_y = sign * pct as f32 / 100.0;
        }
        3 => settings.gain_y = -settings.gain_y,
        4 => settings.activation = settings.activation.cycle(dir),
        5 => settings.driving = settings.driving.cycle(dir),
        6 => settings.space = settings.space.cycle(dir),
        7 => settings.smoothing_ms = step_f(settings.smoothing_ms, 2.0, 0.0, 50.0),
        8 => settings.tightening_dps = step_f(settings.tightening_dps, 0.5, 0.0, 20.0),
        9 => settings.deadzone_dps = step_f(settings.deadzone_dps, 0.1, 0.0, 5.0),
        10 => settings.accel_max = step_f(settings.accel_max, 0.1, 1.0, 4.0),
        11 => settings.auto_calibrate = !settings.auto_calibrate,
        12 => settings.touch_gate = !settings.touch_gate,
        13 => settings.steering = !settings.steering,
        14 => settings.steering_sensitivity = step_f(settings.steering_sensitivity, 0.1, 0.2, 5.0),
        15 => settings.steering_deadzone_deg = step_f(settings.steering_deadzone_deg, 0.5, 0.0, 15.0),
        16 => settings.check_updates = !settings.check_updates,
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_adjusts_and_formats_all_items() {
        let mut s = Settings::default();
        for i in 0..ITEM_COUNT {
            let (label, value) = item_row(&s, i);
            assert!(!label.is_empty());
            assert!(!value.is_empty());
        }
        adjust_item(&mut s, 0, 1);
        assert!(!s.enabled);
        adjust_item(&mut s, 1, 2);
        assert!((s.gain_x - 1.10).abs() < 1e-5);
        adjust_item(&mut s, 4, 1);
        assert_eq!(s.activation, crate::config::ActivationMode::WeaponHeld);
        adjust_item(&mut s, 12, 1);
        assert!(s.touch_gate);
        adjust_item(&mut s, 13, 1);
        assert!(s.steering);
        adjust_item(&mut s, 16, 1);
        assert!(!s.check_updates);
    }
}
