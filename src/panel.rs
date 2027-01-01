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
        SELECTED.store(index.min(row_count(active_tab()) - 1), Ordering::Release);
    }
}

pub fn tab_count() -> usize { TABS.len() }

pub fn tab_label(index: usize) -> &'static str { text(TABS[index].0) }

fn active_tab() -> usize { TAB.load(Ordering::Acquire) }

fn is_remap_tab(tab: usize) -> bool { TABS[tab].0 == c"Remapping" }

fn row_count(tab: usize) -> usize { TABS[tab].2.len() + usize::from(is_remap_tab(tab)) }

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

fn unavailable(tab: usize, label: &'static str, entry: Value) -> Option<&'static str> {
    if matches!(entry, Value::OpenRemapping) && cfg!(pengvin) {
        return Some("Windows only");
    }
    if label == "Check for Updates" && cfg!(all(pengvin, not(feature = "pengvin-update-check"))) {
        return Some("Via launcher");
    }
    if !cfg!(all(not(pengvin), feature = "vise"))
        && (settings_ui::requires_vise(TABS[tab].0, label)
            || matches!(entry, Value::RecordSteering | Value::SaveSteeringCapture))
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
    let Some(&(label, entry)) = TABS[tab].2.get(sel) else {
        if is_remap_tab(tab) && act == Act::Go { open_remap(); }
        return;
    };
    if unavailable(tab, text(label), entry).is_some() { return; }
    let before = config::current();
    let mut next = before;
    let direction = if act == Act::Left { -1 } else { 1 };
    match entry {
        Value::Bool(get, set) => set(&mut next, !get(before)),
        Value::Float(get, set, min, max, step) => set(&mut next, (get(before) + direction as f32 * step).clamp(min, max)),
        Value::List(get, set, options) => set(&mut next, (get(before) + direction).rem_euclid(options.len() as i32)),
        Value::RestoreSteeringProfile if act == Act::Go => next.reset_steering_profile(),
        #[cfg(not(pengvin))]
        Value::OpenRemapping if act == Act::Go => { crate::menu::open_binding_picker(); }
        #[cfg(all(not(pengvin), feature = "vise"))]
        Value::RecordSteering => {
            let enabled = crate::steering_capture::recording();
            if !crate::steering_capture::set_recording(!enabled) {
                crate::menu::hint("Wait for the current capture to finish saving");
            }
        }
        #[cfg(all(not(pengvin), feature = "vise"))]
        Value::SaveSteeringCapture if act == Act::Go => {
            if let Err(message) = crate::steering_capture::save() { crate::menu::hint(message); }
        }
        _ => {}
    }
    if next != before { config::update_and_save(next); }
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
    pub help: &'static str,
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
        return View { remap: true, tab: None, help: "", title: pages.title(), status, warn, rows, sel, top: *top };
    }
    let tab = active_tab();
    let settings = config::current();
    let sel = SELECTED.load(Ordering::Acquire).min(row_count(tab) - 1);
    let mut rows: Vec<_> = TABS[tab].2.iter().map(|&(label, entry)| setting_row(tab, label, entry, settings)).collect();
    if is_remap_tab(tab) {
        rows.push(Row { label: "Legacy Remapping Rules".into(), value: format!("{} rules", remap::rule_count()), kind: Kind::Link });
    }
    let help = TABS[tab].2.get(sel).map_or("Edit controller, mouse and trackpad rules.", |&(label, _)| text(settings_ui::row_help(label)));
    View {
        remap: false,
        tab: Some(tab),
        help,
        title: "GyroAim  Live Settings".into(),
        status: status(),
        warn: false,
        rows,
        sel,
        top: scroll(0, sel, row_count(tab)),
    }
}

fn setting_row(tab: usize, label: &'static std::ffi::CStr, entry: Value, settings: Settings) -> Row {
    let label = text(label);
    let on_off = |enabled| if enabled { "On" } else { "Off" }.to_owned();
    let (value, kind) = if let Some(reason) = unavailable(tab, label, entry) {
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
            Value::RecordSteering => (on_off(crate::steering_capture::recording()), Kind::Value),
            _ => (String::new(), Kind::Link),
        }
    };
    Row { label: label.into(), value, kind }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_overlays_can_expose_steering_mode_and_touch_gate() {
        let (_, _, steering) = TABS.iter().find(|&&(tab, _, _)| tab == c"Steering").unwrap();
        for label in [c"Steering Mode", c"Steering Touchpad Gate"] {
            let &(_, entry) = steering.iter().find(|&&(name, _)| name == label).unwrap();
            let Value::List(get, set, options) = entry else { panic!("expected a list"); };
            let mut s = Settings::default();
            for index in 0..options.len() as i32 {
                set(&mut s, index);
                assert_eq!(get(s), index);
                assert_eq!(setting_row(0, label, entry, s).value, text(options[index as usize]));
            }
        }
        assert!(TABS.iter().all(|(_, _, rows)| !rows.is_empty()));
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
