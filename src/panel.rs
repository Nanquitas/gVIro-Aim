// SPDX-License-Identifier: GPL-3.0-or-later
//! What the settings overlay shows and changes, shared by the Windows drawing
//! (`menu.rs`) and the PengVIn one (`pengvin/overlay.rs`): the settings, and the
//! remapping pages (`remap/pages.rs`) that the last row opens.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use crate::config::{self, Settings};
use crate::remap;
use crate::remap::pages::{Act, Kind, Pages, Row};
use crate::settings_ui::{self, TABS, Value};

/// Settings rows, and also how many rows of a longer page fit.
pub const ITEM_COUNT: usize = 21;
/// The open tab; Aiming is the first one.
static TAB: AtomicUsize = AtomicUsize::new(0);

/// The selected settings row.
static SELECTED: AtomicUsize = AtomicUsize::new(0);
/// The remapping pages while they are open, and the first row shown.
static PAGES: Mutex<Option<(Pages, usize)>> = Mutex::new(None);

/// Runs `f` on the remapping pages; `None` when they aren't open.
/// `f` must not use this module's other functions.
fn with_pages<R>(f: impl FnOnce(&mut Pages) -> R) -> Option<R> {
    PAGES.lock().unwrap_or_else(PoisonError::into_inner).as_mut().map(|(pages, _)| f(pages))
}

fn set_pages(pages: Option<Pages>) {
    *PAGES.lock().unwrap_or_else(PoisonError::into_inner) = pages.map(|p| (p, 0));
}

pub fn close_pages() {
    set_pages(None);
}

pub fn open_remap() {
    set_pages(Pages::open());
}

#[cfg(not(pengvin))]
pub(crate) fn open_binding_picker() -> bool {
    let pages = Pages::open_picker();
    let ready = pages.is_some();
    set_pages(pages);
    ready
}

#[cfg(not(pengvin))]
pub(crate) fn update_picker_layout() {
    with_pages(Pages::update_picker_layout);
}

#[cfg(not(pengvin))]
pub(crate) fn picker_row_count() -> Option<usize> {
    with_pages(|pages| pages.picker_row_count()).flatten()
}

#[cfg(not(pengvin))]
pub(crate) fn picker_capturing() -> bool {
    with_pages(|pages| pages.picker_capturing()) == Some(true)
}

#[cfg(not(pengvin))]
pub(crate) fn picker_capturing_keyboard() -> bool {
    with_pages(|pages| pages.picker_capturing_keyboard()) == Some(true)
}

#[cfg(not(pengvin))]
pub(crate) fn poll_picker_capture(now: Instant, in_front: bool) -> bool {
    with_pages(|pages| pages.poll_picker_capture(now, in_front)) == Some(true)
}

#[cfg(not(pengvin))]
pub(crate) fn capture_picker_key(key: usize) {
    with_pages(|pages| pages.capture_picker_key(key));
}

pub fn in_pages() -> bool {
    with_pages(|_| ()).is_some()
}

/// Whether a page waits for a button to be pressed.
pub fn capturing() -> bool {
    with_pages(|p| p.capturing()) == Some(true)
}

/// Gives a waiting page the inputs held now (none unless the game is in front).
/// `true` when it stopped waiting.
pub fn poll_capture(in_front: bool, now: Instant) -> bool {
    let (buttons, touch) = if in_front { remap::raw_inputs() } else { (0, 0) };
    with_pages(|p| p.poll_capture(buttons, touch, now)) == Some(true)
}

/// Reads `GyroRemap.ini` again for the open page.
pub fn refresh_pages() {
    with_pages(|p| {
        if !p.capturing() {
            p.refresh();
        }
    });
}

pub fn move_selection(delta: i32) {
    if with_pages(|p| p.move_selection(delta)).is_none() {
        let sel = SELECTED.load(Ordering::Acquire) as i32;
        SELECTED.store((sel + delta).rem_euclid(row_count(active_tab()) as i32) as usize, Ordering::Release);
    }
}

pub fn select(index: usize) {
    if with_pages(|p| p.select(index)).is_none() {
        let tab = active_tab();
        let setting = settings_ui::tab_lines(tab).take(index).filter(|(_, _, entry)| entry.is_some()).count();
        SELECTED.store(setting.min(row_count(tab) - 1), Ordering::Release);
    }
}

pub fn tab_count() -> usize { TABS.len() }

pub fn tab_label(index: usize) -> &'static str {
    text(TABS[index].0)
}

fn active_tab() -> usize { TAB.load(Ordering::Acquire) }

fn is_remap_tab(tab: usize) -> bool { TABS[tab].0 == c"Remapping" }

fn row_count(tab: usize) -> usize { settings_ui::tab_rows(tab).count() + usize::from(is_remap_tab(tab)) }

pub fn choose_tab(index: usize) {
    if index < tab_count() && !in_pages() {
        TAB.store(index, Ordering::Release);
        SELECTED.store(0, Ordering::Release);
    }
}

/// Every time the overlay opens it starts on Aiming, whatever tab it was closed on.
pub fn show_first_tab() {
    TAB.store(0, Ordering::Release);
    SELECTED.store(0, Ordering::Release);
}

pub fn cycle_tab(direction: i32) {
    choose_tab((active_tab() as i32 + direction).rem_euclid(tab_count() as i32) as usize);
}

fn text(value: &'static std::ffi::CStr) -> &'static str {
    value.to_str().expect("settings labels are UTF-8")
}

fn unavailable(tab: usize, section: &std::ffi::CStr, label: &'static str, entry: Value) -> Option<&'static str> {
    #[cfg(pengvin)]
    if matches!(label, "Keyboard Menu Shortcut" | "Controller Menu Shortcut") && crate::pengvin::actions_registered() {
        return Some("Via PengVIn Hotkeys");
    }
    if matches!(entry, Value::OpenRemapping) && cfg!(pengvin) {
        return Some("Windows only");
    }
    if label == "Check for Updates" && cfg!(all(pengvin, not(feature = "pengvin-update-check"))) {
        return Some("Via launcher");
    }
    if !cfg!(all(not(pengvin), feature = "vise"))
        && (settings_ui::requires_vise(TABS[tab].0, section, label)
            || matches!(entry, Value::RecordInputs(_) | Value::SaveCapture(_)))
    {
        return Some("Requires VISE");
    }
    None
}

/// Changes or opens the selected row.
pub fn act(act: Act) {
    if with_pages(|p| p.act(act)).is_some() {
        return;
    }
    let tab = active_tab();
    let sel = SELECTED.load(Ordering::Acquire);
    let Some((section, &(label, entry))) = settings_ui::tab_sections_rows(tab).nth(sel) else {
        if is_remap_tab(tab) && act == Act::Go { open_remap(); }
        return;
    };
    if unavailable(tab, section, text(label), entry).is_some() { return; }
    let before = config::current();
    let mut next = before;
    let direction = if act == Act::Left { -1 } else { 1 };
    match entry {
        Value::Bool(get, set) => set(&mut next, !get(before)),
        Value::Float(get, _, _, _, step) => {
            let _ = entry.edit_float(&mut next, get(before) + direction as f32 * step);
        }
        Value::List(get, set, options) => set(&mut next, (get(before) + direction).rem_euclid(options.len() as i32)),
        Value::RestoreProfile(restore) if act == Act::Go => restore(&mut next),
        #[cfg(not(pengvin))]
        Value::OpenRemapping if act == Act::Go => { crate::menu::open_binding_picker(); }
        #[cfg(all(not(pengvin), feature = "vise"))]
        Value::RecordInputs(mode) => {
            let enabled = crate::steering_capture::recording(mode);
            if !crate::steering_capture::set_recording(mode, !enabled) {
                crate::menu::hint("Wait for the current capture to finish saving");
            }
        }
        #[cfg(all(not(pengvin), feature = "vise"))]
        Value::SaveCapture(mode) if act == Act::Go => {
            if let Err(message) = crate::steering_capture::save(mode) { crate::menu::hint(message); }
        }
        _ => {}
    }
    if next != before { config::update_and_save(before, next); }
}

/// Goes back one page. `false` when the overlay should close.
pub fn back() -> bool {
    #[cfg(not(pengvin))]
    if let Some((true, backed)) = with_pages(|p| {
        let picker = p.is_picker();
        (picker, picker && p.back())
    }) {
        return backed;
    }
    match with_pages(Pages::back) {
        Some(true) => true,
        Some(false) => {
            close_pages();
            true
        }
        None => false,
    }
}

/// What the open page shows.
pub struct View {
    pub remap: bool,
    pub tab: Option<usize>,
    pub help: String,
    pub title: String,
    pub status: String,
    pub warn: bool,
    pub rows: Vec<Row>,
    pub sel: usize,
    /// First row on screen.
    pub top: usize,
}

/// First row to show so that `sel` stays on screen, moving as little as possible.
fn scroll(top: usize, sel: usize, count: usize) -> usize {
    top.clamp((sel + 1).saturating_sub(ITEM_COUNT), sel).min(count.saturating_sub(ITEM_COUNT))
}

/// The open page. `status` is the line under the title of the settings page.
pub fn view(status: impl FnOnce() -> String) -> View {
    if let Some((pages, top)) = PAGES.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
        let (rows, sel, (status, warn)) = (pages.rows(), pages.selected(), pages.status());
        *top = scroll(*top, sel, rows.len());
        return View { remap: true, tab: None, help: String::new(), title: pages.title(), status, warn, rows, sel, top: *top };
    }
    let tab = active_tab();
    let settings = config::current();
    let sel = SELECTED.load(Ordering::Acquire).min(row_count(tab) - 1);
    let mut rows: Vec<_> = settings_ui::tab_lines(tab).map(|(section, label, entry)| {
        match entry {
            Some(entry) => setting_row(tab, section, label, entry, settings),
            None => Row { label: text(label).into(), value: String::new(), kind: Kind::Heading },
        }
    }).collect();
    if is_remap_tab(tab) {
        rows.push(Row { label: "Legacy Remapping Rules".into(), value: format!("{} rules", remap::rule_count()), kind: Kind::Link });
    }
    let help = settings_ui::tab_sections_rows(tab).nth(sel).map_or_else(
        || "Edit controller, mouse and trackpad rules.".to_owned(),
        |(section, &(label, entry))| settings_ui::help_text(section, label, entry, &settings),
    );
    let display_sel = rows.iter().enumerate().filter(|(_, row)| row.kind != Kind::Heading)
        .nth(sel).map_or(0, |(index, _)| index);
    let top = scroll(0, display_sel, rows.len());
    View {
        remap: false,
        tab: Some(tab),
        help,
        title: "GyroAim  Live Settings".into(),
        status: status(),
        warn: false,
        rows,
        sel: display_sel,
        top,
    }
}

fn setting_row(tab: usize, section: &std::ffi::CStr, label: &'static std::ffi::CStr, entry: Value, settings: Settings) -> Row {
    let label = text(label);
    let on_off = |enabled: bool| text(settings_ui::OFF_ON[usize::from(enabled)]).to_owned();
    let (value, kind) = if let Some(reason) = unavailable(tab, section, label, entry) {
        (reason.into(), Kind::Disabled)
    } else {
        match entry {
            Value::Bool(get, _) => (on_off(get(settings)), Kind::Value),
            Value::Float(get, _, _, _, step) => {
                let precision = if step >= 1.0 { 0 } else if step >= 0.1 { 1 } else { 2 };
                (format!("{:.*}", precision, get(settings)), Kind::Value)
            }
            Value::List(get, _, choices) => (choices.get(get(settings) as usize).map_or("", |value| text(value)).into(), Kind::Value),
            #[cfg(all(not(pengvin), feature = "vise"))]
            Value::RecordInputs(mode) => (on_off(crate::steering_capture::recording(mode)), Kind::Value),
            _ => (String::new(), Kind::Link),
        }
    };
    Row { label: label.into(), value, kind }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aiming_activation_choices_follow_menu_order_and_round_trip_through_ini() {
        use config::ActivationMode;
        let &(_, entry) = settings_ui::tab_rows(0).find(|&&(name, _)| name == c"Activation").unwrap();
        let Value::List(get, set, options) = entry else { panic!("expected activation choices") };
        assert_eq!(options, &[c"Hold L2", c"Weapon Held", c"L2 or Weapon", c"L2 and Weapon", c"Always On", c"Off"]);
        let mut s = Settings::default();
        for (index, label) in options.iter().enumerate() {
            set(&mut s, index as i32);
            assert_eq!(get(s), index as i32);
            assert_eq!(s.activation.label(), text(label));
            assert_eq!(setting_row(0, c"On Foot", c"Activation", entry, s).value, text(label));
            let ini = s.render_ini("[gyro]\n", |_| None);
            assert_eq!(Settings::parse_with_env(&ini, |_| None).activation, s.activation);
        }
        assert_eq!(ActivationMode::L2OrWeapon.cycle(1), ActivationMode::L2AndWeapon);
        assert_eq!(ActivationMode::L2AndWeapon.as_str(), "l2_and_weapon");
        assert_eq!(ActivationMode::Off.cycle(1), ActivationMode::L2Hold);
        assert_eq!(ActivationMode::L2Hold.cycle(-1), ActivationMode::Off);
        assert_eq!(ActivationMode::parse("l2_weapon"), ActivationMode::L2OrWeapon);
    }

    #[test]
    fn l2_start_is_editable_in_whole_percent_and_survives_toggling() {
        let mut rows = settings_ui::tab_rows(0).skip_while(|(name, _)| *name != c"Custom L2 Threshold");
        let Some(&(_, Value::Bool(enabled, toggle))) = rows.next() else { panic!() };
        let &(label, slider) = rows.next().unwrap();
        assert_eq!(label, c"L2 Start (%)");
        assert!(matches!(slider, Value::Float(_, _, 0.0, 100.0, 1.0)));
        let mut s = Settings::default();
        let help = |s: &Settings| settings_ui::help_text(c"On Foot", label, slider, s);
        assert!(!enabled(s) && help(&s).contains("15%"));
        toggle(&mut s, true);
        assert!(help(&s).contains("100%") && help(&s).contains("98%"));
        assert_eq!(slider.edit_float(&mut s, 0.0), Some(0.0));
        assert!(help(&s).contains("nonzero"));
        assert_eq!(slider.edit_float(&mut s, 74.9), Some(75.0));
        toggle(&mut s, false);
        assert_eq!(setting_row(0, c"On Foot", label, slider, s).value, "75");
        toggle(&mut s, true);
        assert!(help(&s).contains("73%"));
    }

    #[test]
    fn trigger_freeze_choices_round_trip_without_changing_the_enable_switch() {
        use config::FreezeMode;
        let entries: Vec<_> = settings_ui::tab_sections_rows(0)
            .filter(|(section, _)| *section == c"Trigger Assist")
            .map(|(_, &(name, entry))| (name, entry)).collect();
        assert!(entries.iter().map(|(name, _)| *name).eq([c"R2 Assist", c"R2 Weapon Filter", c"Require L2", c"Freeze Start (%)", c"Precision Start (%)", c"Precision Speed (%)", c"Freeze Trigger", c"R2 Fallback (%)"]));
        let Value::List(get, set, choices) = entries[1].1 else { panic!("expected freeze modes") };
        assert_eq!(choices, &[c"Sniper Rifles", c"Scoped Weapons", c"All Weapons"]);
        let old = "[gyro]\nsniper_r2_freeze = true\nsniper_r2_threshold = 7\n";
        let mut s = Settings::parse_with_env(old, |_| None);
        assert_eq!(s.r2_freeze_mode, FreezeMode::SniperRifles);
        let Value::Bool(required, require) = entries[2].1 else { panic!("expected L2 gate") };
        assert!(required(s));
        require(&mut s, false);
        assert_eq!(entries[4].1.edit_float(&mut s, 12.0), Some(12.0));
        let Value::List(source, select, options) = entries[6].1 else { panic!("expected freeze trigger") };
        assert_eq!(options, &[c"Adaptive Stop", c"R2 Fallback"]);
        assert_eq!(source(s), 0);
        select(&mut s, 1);
        assert_eq!(entries[7].1.edit_float(&mut s, 70.0), Some(70.0));
        let Value::List(read, change, kinds) = entries[0].1 else { panic!("expected assist modes") };
        assert_eq!(read(s), 1);
        assert_eq!(kinds.len(), 4);
        for i in [0, 2, 3, 1] {
            change(&mut s, i);
            let saved = Settings::parse_with_env(&s.render_ini(old, |_| None), |_| None);
            assert_eq!(read(saved), i);
            assert!(!required(saved));
            assert_eq!(source(saved), 1);
            assert_eq!(saved.r2_freeze_fallback, 70.0);
            assert_eq!(saved.r2_start_pct(), if i >= 2 { 12.0 } else { 7.0 });
            assert_eq!(saved.r2_precision, i >= 2);
            assert_eq!(saved.sniper_r2_freeze, matches!(i, 1 | 3));
        }
        for (index, key) in ["sniper_rifles", "scoped_weapons", "all_weapons"].iter().enumerate() {
            set(&mut s, index as i32);
            assert_eq!(get(s), index as i32);
            let ini = s.render_ini(old, |_| None);
            assert!(ini.contains(&format!("r2_freeze_mode = {key}")));
            let saved = Settings::parse_with_env(&ini, |_| None);
            assert_eq!(saved.r2_freeze_mode, s.r2_freeze_mode);
            assert!(saved.sniper_r2_freeze);
            assert_eq!(saved.sniper_r2_threshold, 7.0);
        }
        assert_eq!(Settings::parse_with_env("r2_freeze_mode = unknown", |_| None).r2_freeze_mode, FreezeMode::SniperRifles);
    }

    #[test]
    fn both_overlays_can_expose_steering_mode_and_touch_gate() {
        let expected = [c"Aiming", c"4 Wheels", c"2 Wheels", c"Marine", c"Aircraft", c"Other", c"Remapping"];
        assert!(TABS.iter().map(|(tab, _)| *tab).eq(expected));
        for label in [c"Steering Mode", c"Steering Touchpad Gate"] {
            let &(_, entry) = settings_ui::tab_rows(1).find(|&&(name, _)| name == label).unwrap();
            let Value::List(get, set, options) = entry else { panic!("expected a list"); };
            let mut s = Settings::default();
            for index in 0..options.len() as i32 {
                set(&mut s, index);
                assert_eq!(get(s), index);
                assert_eq!(setting_row(1, c"Cars & Trucks", label, entry, s).value, text(options[index as usize]));
            }
        }
        assert!(TABS.iter().all(|(_, sections)| !sections.is_empty() && sections.iter().all(|(_, rows)| !rows.is_empty())));
    }

    #[test]
    fn aiming_sections_keep_sniper_and_general_choices_separate() {
        let mut s = Settings::default();
        for (heading, label, index) in [
            (c"General Aim", c"Aim Profile", 3),
            (c"Sniper Rifles", c"Sniper Profile", 1),
        ] {
            let (_, &(_, Value::List(get, set, options))) = settings_ui::tab_sections_rows(0)
                .find(|(section, (name, _))| *section == heading && *name == label).unwrap()
                else { panic!("expected an aiming profile list") };
            set(&mut s, index);
            assert_eq!(get(s), index);
            assert_eq!(options.len(), 4);
        }
        assert_eq!(s.aim_profile, crate::config::AimProfile::Responsive);
        assert_eq!(s.sniper_profile, crate::config::AimProfile::Precision);
        let labels = settings_ui::tab_sections_rows(0)
            .filter(|(section, _)| *section == c"Sniper Rifles")
            .map(|(_, (label, _))| *label).collect::<Vec<_>>();
        assert_eq!(labels, [
            c"Sniper Profile", c"Sniper Horizontal", c"Sniper Vertical", c"Slow Movement Gain",
            c"Fast Movement Gain", c"Acceleration Start (deg/s)", c"Acceleration End (deg/s)", c"Restore Selected Profile",
        ]);
        assert!(settings_ui::requires_vise(c"Aiming", c"Aim Multipliers", "Automatic Zoom Compensation (%)"));
    }

    #[test]
    fn aiming_profile_rows_switch_edit_and_restore_the_visible_six_sliders() {
        let mut s = Settings::default();
        for (sniper, section) in [(false, c"General Aim"), (true, c"Sniper Rifles")] {
            let (_, rows) = TABS[0].1.iter().find(|(name, _)| *name == section).unwrap();
            let Value::List(_, select, _) = rows[0].1 else { panic!() };
            let Value::RestoreProfile(restore) = rows[7].1 else { panic!() };
            let read = |s: Settings| rows[1..7].iter().map(|(_, v)| {
                let Value::Float(get, ..) = v else { panic!() };
                get(s)
            }).collect::<Vec<_>>();
            let other = s.aim_tuning(!sniper);
            select(&mut s, 1);
            let original = read(s);
            assert_eq!(original, [1.0, 1.0, 0.55, 1.0, 8.0, 60.0]);
            let edited = [0.85, 0.75, 0.35, 1.55, 11.0, 45.0];
            for ((_, v), input) in rows[1..7].iter().zip(edited) {
                assert_eq!(v.edit_float(&mut s, input), Some(input));
            }
            select(&mut s, 3);
            assert_eq!(read(s), [1.0, 1.0, 1.0, 1.6, 3.0, 38.0]);
            select(&mut s, 1);
            assert_eq!(read(s), edited);
            restore(&mut s);
            assert_eq!(read(s), original);
            assert_eq!(s.aim_tuning(!sniper), other);
        }
    }

    #[test]
    fn each_zoom_slider_edits_just_its_own_point_and_range() {
        let sections = TABS[0].1;
        for (range, (section, rows)) in sections[sections.len() - 2..].iter().enumerate() {
            let levels: &[f32] = if range == 0 { &config::AFTERMATH_LEVELS } else { &config::CONVERT_LEVELS };
            assert_eq!(rows.len(), levels.len());
            for (i, &(label, entry)) in rows.iter().enumerate() {
                let mut s = Settings::default();
                let mut expected = s;
                let power = if range == 0 { 3 + i } else { 4 + i };
                let suffix = if i == 0 { " (Min)" } else if i + 1 == rows.len() { " (Max)" } else { "" };
                assert_eq!(text(label), format!("Multiplier at {power}x{suffix}"));
                assert!(!text(label).contains('%'));
                assert!(settings_ui::requires_vise(c"Aiming", section, text(label)));
                let Value::Float(get, _, 0.5, 1.5, 0.05) = entry else { panic!() };
                assert_eq!(entry.edit_float(&mut s, 0.75), Some(0.75));
                assert_eq!(get(s), 0.75);
                if range == 0 {
                    expected.aim_multipliers.zoom_3_9[i] = 0.75;
                } else {
                    expected.aim_multipliers.zoom_4_12[i] = 0.75;
                }
                assert_eq!(s, expected);
                s.aim_multipliers.scope = 0.8;
                let help = settings_ui::help_text(section, label, entry, &s);
                assert!(help.contains("0.60x"), "{help}");
            }
        }
    }

    #[test]
    fn calibration_is_grouped_with_the_shared_gyro_pause() {
        let aiming = TABS.iter().position(|(tab, _)| *tab == c"Aiming").unwrap();
        let other = TABS.iter().position(|(tab, _)| *tab == c"Other").unwrap();
        assert!(!settings_ui::tab_rows(aiming).any(|(label, _)| *label == c"Auto Calibrate"));
        let (heading, calibration) = TABS[other].1[0];
        assert_eq!(heading, c"Calibration");
        assert!(calibration.iter().map(|(label, _)| *label).eq([
            c"Auto Calibrate",
            c"Hold L1 + R1 / LB + RB to Pause Gyro",
        ]));
        let (_, Value::Bool(get, set)) = *settings_ui::tab_rows(other).next().unwrap() else {
            panic!("expected an Auto Calibrate switch");
        };
        let mut settings = Settings::default();
        set(&mut settings, false);
        assert!(!settings.auto_calibrate);
        assert!(!get(settings));
    }

    #[test]
    fn vehicle_diagnostics_follow_the_settings_sections_in_the_same_order() {
        use crate::steering::VehicleMode;
        for (tab, vehicles) in [
            (c"4 Wheels", [
                (c"Cars & Trucks", c"Car & Truck Diagnostics", VehicleMode::Car),
                (c"Quads", c"Quad Diagnostics", VehicleMode::Quad),
            ]),
            (c"2 Wheels", [
                (c"Motorcycles", c"Motorcycle Diagnostics", VehicleMode::Motorcycle),
                (c"Bicycles", c"Bicycle Diagnostics", VehicleMode::Bicycle),
            ]),
            (c"Marine", [
                (c"Boats", c"Boat Diagnostics", VehicleMode::Boat),
                (c"Jet Skis", c"Jet Ski Diagnostics", VehicleMode::Watercraft),
            ]),
            (c"Aircraft", [
                (c"Planes", c"Plane Diagnostics", VehicleMode::Plane),
                (c"Helicopters", c"Helicopter Diagnostics", VehicleMode::Helicopter),
            ]),
        ] {
            let index = TABS.iter().position(|(name, _)| *name == tab).unwrap();
            let (_, sections) = TABS[index];
            let [(first, first_diagnostics, _), (second, second_diagnostics, _)] = vehicles;
            let expected = [first, second, first_diagnostics, second_diagnostics];
            assert!(sections.iter().map(|(heading, _)| *heading).eq(expected));
            let overlay_headings = settings_ui::tab_lines(index)
                .filter_map(|(heading, _, row)| row.is_none().then_some(heading));
            assert!(overlay_headings.eq(expected));
            for ((_, rows), (_, _, mode)) in sections[2..].iter().zip(vehicles) {
                assert!(matches!(rows, [(_, Value::RecordInputs(start)), (_, Value::SaveCapture(save))]
                    if *start == mode && *save == mode));
            }
        }
    }

    #[test]
    fn help_fits_the_native_text_limit() {
        for (_, sections) in TABS {
            for (section, rows) in *sections {
                for &(label, value) in *rows {
                    let fallback = settings_ui::row_help(section, label).to_bytes();
                    assert!(!fallback.is_empty() && fallback.len() <= 255, "{label:?}");
                    let mut s = Settings::default();
                    let check = |s: &Settings| {
                        let help = settings_ui::help_text(section, label, value, s);
                        assert!(!help.is_empty() && help.len() <= 255 && !help.contains('\0'), "{label:?} {help}");
                    };
                    check(&s);
                    match value {
                        Value::List(_, set, choices) => {
                            for index in 0..choices.len() {
                                set(&mut s, index as i32);
                                check(&s);
                            }
                        }
                        Value::Bool(_, set) => {
                            set(&mut s, true);
                            check(&s);
                            set(&mut s, false);
                            check(&s);
                        }
                        Value::Float(_, _, min, max, _) => {
                            for v in [min, max] {
                                value.edit_float(&mut s, v);
                                check(&s);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    #[test]
    fn shared_vehicle_rows_enforce_the_angle_gap_in_both_edit_directions() {
        let find = |rows: &[settings_ui::Row], target| {
            let (_, Value::Float(get, set, _, _, _)) = *rows.iter().find(|(label, _)| *label == target).unwrap()
                else { panic!("expected an angle row") };
            (get, set)
        };
        for (_, sections) in &TABS[1..5] {
            for (_, rows) in sections.iter().take(2) {
                let mut settings = Settings::default();
                if rows.iter().any(|(label, _)| *label == c"Steering Deadzone (degrees)") {
                    let (deadzone, set_deadzone) = find(rows, c"Steering Deadzone (degrees)");
                    let (lock, set_lock) = find(rows, c"Steering Lock (degrees)");
                    set_deadzone(&mut settings, 15.0);
                    set_lock(&mut settings, 10.0);
                    assert_eq!((deadzone(settings), lock(settings)), (15.0, 20.0));
                    set_deadzone(&mut settings, 0.0);
                    set_lock(&mut settings, 10.0);
                    set_deadzone(&mut settings, 15.0);
                    assert_eq!((deadzone(settings), lock(settings)), (5.0, 10.0));
                } else {
                    let (deadzone, set_deadzone) = find(rows, c"Flight Deadzone (degrees)");
                    let (roll, set_roll) = find(rows, c"Full Roll Input (degrees)");
                    let (pitch, set_pitch) = find(rows, c"Full Pitch Input (degrees)");
                    set_deadzone(&mut settings, 15.0);
                    set_roll(&mut settings, 10.0);
                    set_pitch(&mut settings, 10.0);
                    assert_eq!((deadzone(settings), roll(settings), pitch(settings)), (15.0, 20.0, 20.0));
                    set_deadzone(&mut settings, 0.0);
                    set_pitch(&mut settings, 10.0);
                    set_deadzone(&mut settings, 15.0);
                    assert_eq!((deadzone(settings), roll(settings), pitch(settings)), (5.0, 20.0, 10.0));
                }
            }
        }
    }

    #[test]
    fn overlay_opens_on_aiming_whatever_tab_it_was_closed_on() {
        assert_eq!(tab_label(active_tab()), "Aiming");
        cycle_tab(1);
        move_selection(1);
        assert_ne!(tab_label(active_tab()), "Aiming");
        show_first_tab();
        assert_eq!(tab_label(active_tab()), "Aiming");
        assert_eq!(SELECTED.load(Ordering::Acquire), 0);
    }

    #[test]
    fn long_pages_scroll_just_enough() {
        assert_eq!(scroll(0, 5, 10), 0);
        assert_eq!(scroll(0, ITEM_COUNT - 1, 70), 0);
        assert_eq!(scroll(0, ITEM_COUNT, 70), 1);
        assert_eq!(scroll(20, 19, 70), 19);
        assert_eq!(scroll(0, 69, 70), 70 - ITEM_COUNT);
        assert_eq!(scroll(52, 0, 70), 0);
        assert_eq!(scroll(30, 2, 5), 0);
    }
}
