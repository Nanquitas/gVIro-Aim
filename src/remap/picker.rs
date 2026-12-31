// SPDX-License-Identifier: GPL-3.0-or-later
//! Vertical combo, context and key lists for the dialog opened by VISE Settings.

use std::time::{Duration, Instant};

use super::bindings::{self, Layout, Selection};
use super::pages::{Kind, Row};
use crate::input::{self, PadSample};

const CAPTURE_TIME: Duration = Duration::from_secs(10);
const SOURCE_ACTIONS: &[&str] = &["Detect a two-button combo", "Detect a single button", "Browse buttons and combos"];
const KEY_ACTIONS: &[&str] = &["Detect a keyboard key", "Unbound", "Browse keyboard keys"];
const BROWSE: usize = 2;

enum Capture {
    Controller { count: u32, ignored: Vec<PadSample>, until: Instant },
    Keyboard { until: Instant },
}

fn detect_controller(count: u32, ignored: &mut [PadSample], samples: &[PadSample]) -> Option<(Layout, Selection)> {
    for held in ignored.iter_mut() {
        held.buttons &= samples.iter().find(|pad| pad.id == held.id).map_or(0, |pad| pad.buttons);
    }
    samples.iter().find_map(|pad| {
        let held = ignored.iter().find(|held| held.id == pad.id).map_or(0, |held| held.buttons);
        Selection::from_buttons(pad.layout, pad.buttons & !held, count).map(|selection| (pad.layout, selection))
    })
}

#[derive(Clone, Copy)]
enum Stage {
    Source,
    Buttons,
    Context,
    Output,
    Keys,
    ConfirmKey,
}

pub(super) struct Picker {
    layout: Layout,
    combos: Vec<Selection>,
    stage: Stage,
    combo_index: usize,
    source_action: usize,
    scope: usize,
    key_action: usize,
    key_index: usize,
    keys: Vec<String>,
    capture: Option<Capture>,
    message: Option<(String, bool)>,
}

impl Picker {
    #[cfg(any(test, feature = "vise"))]
    pub fn new(layout: Layout) -> Self {
        Self { layout, combos: bindings::choices(layout), stage: Stage::Source, combo_index: 0,
            source_action: 0, scope: 0, key_action: 0, key_index: 0, keys: bindings::key_labels(), capture: None, message: None }
    }

    pub fn row_count(&self) -> usize {
        if self.capture.is_some() { return 1; }
        match self.stage {
            Stage::Source => SOURCE_ACTIONS.len(),
            Stage::Buttons => self.combos.len(),
            Stage::Context => bindings::scope_names().count(),
            Stage::Output => KEY_ACTIONS.len(),
            Stage::Keys => self.keys.len(),
            Stage::ConfirmKey => 1,
        }
    }

    pub fn selected(&self) -> usize {
        if self.capture.is_some() { return 0; }
        match self.stage {
            Stage::Source => self.source_action,
            Stage::Buttons => self.combo_index,
            Stage::Context => self.scope,
            Stage::Output => self.key_action,
            Stage::Keys => self.key_index,
            Stage::ConfirmKey => 0,
        }
    }

    pub fn select(&mut self, index: usize) {
        if self.capture.is_some() { return; }
        let index = index.min(self.row_count() - 1);
        match self.stage {
            Stage::Source => self.source_action = index,
            Stage::Buttons => self.combo_index = index,
            Stage::Context => self.scope = index,
            Stage::Output => self.key_action = index,
            Stage::Keys => self.key_index = index,
            Stage::ConfirmKey => (),
        }
        self.message = None;
    }

    pub fn move_selection(&mut self, delta: i32) {
        self.select(self.selected().saturating_add_signed(delta as isize));
    }

    fn selection(&self) -> Selection {
        Selection { scope: self.scope, ..self.combos[self.combo_index] }
    }

    pub fn set_layout(&mut self, layout: Layout) {
        if self.layout == layout { return; }
        let current = self.combos[self.combo_index];
        let combos = bindings::choices(layout);
        // Keep the selected source while picking its context or output, even if a
        // different controller was used to navigate there.
        if let Some(index) = combos.iter().position(|choice| (choice.first, choice.second) == (current.first, current.second)) {
            self.combo_index = index;
        } else if matches!(self.stage, Stage::Source | Stage::Buttons) {
            self.combo_index = 0;
        } else {
            return;
        }
        self.layout = layout;
        self.combos = combos;
    }

    pub fn accept(&mut self) -> Option<Selection> {
        self.message = None;
        if self.capture.take().is_some() { return None; }
        match self.stage {
            Stage::Source if self.source_action == BROWSE => self.stage = Stage::Buttons,
            Stage::Source => {
                let count = if self.source_action == 0 { 2 } else { 1 };
                self.capture = Some(Capture::Controller { count, ignored: input::pad_samples(), until: Instant::now() + CAPTURE_TIME });
            }
            Stage::Buttons => {
                self.scope = 0;
                self.stage = Stage::Context;
            }
            Stage::Context => {
                self.keys = bindings::key_labels();
                self.key_index = self.selection().saved_key().saturating_sub(1);
                self.key_action = 0;
                self.stage = Stage::Output;
            }
            Stage::Output if self.key_action == 0 => {
                self.capture = Some(Capture::Keyboard { until: Instant::now() + CAPTURE_TIME });
            }
            Stage::Output if self.key_action == BROWSE => self.stage = Stage::Keys,
            Stage::Output => return Some(self.selection()),
            Stage::Keys | Stage::ConfirmKey => return Some(Selection { output: self.key_index + 1, ..self.selection() }),
        }
        None
    }

    pub fn capturing(&self) -> bool {
        self.capture.is_some()
    }

    pub fn capturing_keyboard(&self) -> bool {
        matches!(self.capture, Some(Capture::Keyboard { .. }))
    }

    pub fn captured_key(&mut self, key: usize) {
        if !self.capturing_keyboard() || key >= self.keys.len() { return; }
        self.capture = None;
        self.key_index = key;
        self.stage = Stage::ConfirmKey;
        tracing::info!("GyroAim detected a keyboard input in the pause dialog");
    }

    pub fn poll_capture(&mut self, now: Instant, in_front: bool) -> bool {
        let Some(capture) = &mut self.capture else { return false };
        let until = match capture {
            Capture::Controller { until, .. } | Capture::Keyboard { until } => *until,
        };
        if now >= until || !in_front {
            self.capture = None;
            self.message = Some(("Capture cancelled. Select Detect to try again.".into(), true));
            return true;
        }
        let Capture::Controller { count, ignored, .. } = capture else { return false };
        let Some((layout, selection)) = detect_controller(*count, ignored, &input::pad_samples()) else { return false };
        self.set_layout(layout);
        if let Some(index) = self.combos.iter().position(|combo| (combo.first, combo.second) == (selection.first, selection.second)) {
            self.combo_index = index;
            self.stage = Stage::Context;
            self.scope = 0;
            tracing::info!("GyroAim detected a controller input in the pause dialog");
        }
        self.capture = None;
        true
    }

    pub fn saved(&mut self, result: Result<(), String>) {
        self.message = Some(match result {
            Ok(()) => {
                let message = if matches!(self.stage, Stage::Output) { "Binding removed" } else { "Binding saved" };
                self.stage = Stage::Context;
                (message.into(), false)
            }
            Err(message) => (message, true),
        });
    }

    pub fn back(&mut self) -> bool {
        self.message = None;
        if self.capture.take().is_some() { return true; }
        self.stage = match self.stage {
            Stage::Source => return false,
            Stage::Buttons | Stage::Context => Stage::Source,
            Stage::Output => Stage::Context,
            Stage::Keys | Stage::ConfirmKey => Stage::Output,
        };
        true
    }

    pub fn title(&self) -> String {
        match self.stage {
            Stage::Source => "Choose a button or combo".into(),
            Stage::Buttons => "Buttons and combos".into(),
            _ => self.selection().label(self.layout),
        }
    }

    pub fn status(&self) -> (String, bool) {
        if let Some(capture) = &self.capture {
            let instruction = match capture {
                Capture::Controller { count: 2, .. } => "Hold two buttons together on one controller",
                Capture::Controller { .. } => "Press one controller button",
                Capture::Keyboard { .. } => "Press the keyboard key you want to send",
            };
            return (instruction.into(), false);
        }
        if let Some(message) = &self.message { return message.clone(); }
        let status = match self.stage {
            Stage::Source => self.layout.name().into(),
            Stage::Buttons => format!("{}   ·   {} choices", self.layout.name(), self.combos.len()),
            Stage::Context => "Choose when the binding can run".into(),
            Stage::Output => format!("{}   ·   Current key: {}", bindings::scope_names().nth(self.scope).unwrap_or_default(),
                self.key_label(self.selection().saved_key())),
            Stage::Keys => "Choose a keyboard key to save".into(),
            Stage::ConfirmKey => "Confirm to save the detected key".into(),
        };
        (status, false)
    }

    pub fn rows(&self) -> Vec<Row> {
        let link = |label: String| Row { label, value: String::new(), kind: Kind::Link };
        if self.capture.is_some() {
            return vec![link("Cancel capture".into())];
        }
        match self.stage {
            Stage::Source => SOURCE_ACTIONS.iter().map(|label| link((*label).into())).collect(),
            Stage::Buttons => self.combos.iter().map(|combo| link(combo.label(self.layout))).collect(),
            Stage::Context => bindings::scope_names().enumerate().map(|(scope, name)| {
                let saved = Selection { scope, ..self.selection() }.saved_key();
                Row { label: name.into(), value: self.key_label(saved).into(), kind: Kind::Link }
            }).collect(),
            Stage::Output => KEY_ACTIONS.iter().map(|label| link((*label).into())).collect(),
            Stage::Keys => self.keys.iter().cloned().map(link).collect(),
            Stage::ConfirmKey => vec![link(format!("Save {}", self.keys[self.key_index]))],
        }
    }

    fn key_label(&self, output: usize) -> &str {
        output.checked_sub(1).and_then(|index| self.keys.get(index)).map_or("Unbound", String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_ignores_the_button_that_opened_it_and_never_joins_two_pads() {
        let pad = |id, buttons| PadSample { id: (input::Source::Hid, id), layout: Layout::DualSense, buttons };
        let cross = 1 << 0;
        let circle = 1 << 1;
        let mut ignored = [pad(1, cross)];
        assert!(detect_controller(2, &mut ignored, &[pad(1, cross | circle)]).is_none());
        assert!(detect_controller(2, &mut ignored, &[pad(1, 0)]).is_none());
        assert!(detect_controller(2, &mut ignored, &[pad(1, cross), pad(2, circle)]).is_none());
        let (layout, selected) = detect_controller(2, &mut ignored, &[pad(1, cross | circle)]).unwrap();
        assert_eq!(selected.label(layout), "Cross + Circle");
        let (layout, selected) = detect_controller(1, &mut [], &[pad(2, circle)]).unwrap();
        assert_eq!(selected.label(layout), "Circle");
    }

    #[test]
    fn keyboard_capture_confirms_the_physical_key_before_saving() {
        let mut picker = Picker::new(Layout::DualSense);
        picker.select(BROWSE);
        assert!(picker.accept().is_none());
        assert!(picker.accept().is_none());
        assert!(picker.accept().is_none());
        assert_eq!(picker.rows()[picker.selected()].label, "Detect a keyboard key");
        assert!(picker.accept().is_none());
        assert!(picker.capturing_keyboard());
        let e = bindings::key_from_scan(0x12, false).unwrap();
        picker.captured_key(e);
        assert!(!picker.capturing());
        assert_eq!(picker.row_count(), 1);
        assert_eq!(picker.rows()[0].label, format!("Save {}", picker.keys[e]));
        assert_eq!(picker.accept().unwrap().output, e + 1);
    }

    #[test]
    fn lists_are_opt_in_and_unbound_is_available_directly() {
        let mut picker = Picker::new(Layout::DualSense);
        assert_eq!(picker.row_count(), 3);
        assert_eq!(picker.rows()[BROWSE].label, "Browse buttons and combos");
        picker.select(BROWSE);
        assert!(picker.accept().is_none());
        assert_eq!(picker.rows()[0].label, "Cross + Circle");
        assert!(picker.accept().is_none());
        assert!(picker.accept().is_none());
        assert_eq!(picker.row_count(), 3);
        picker.select(BROWSE);
        assert!(picker.accept().is_none());
        assert_eq!(picker.row_count(), picker.keys.len());
        assert!(picker.back());
        picker.select(1);
        assert_eq!(picker.rows()[1].label, "Unbound");
        assert_eq!(picker.accept().unwrap().output, 0);
    }
}
