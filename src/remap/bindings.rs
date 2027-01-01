// SPDX-License-Identifier: GPL-3.0-or-later
//! Keyboard bindings for one controller button or a two-button chord.

use super::{KEYS, key_index};
#[cfg(not(pengvin))]
use super::Ctx;

// HID and SDL both translate to this order. The picker uses the same order.
// Bit positions here are independent of SDL's button numbering.
#[rustfmt::skip]
const BUTTONS: &[(&str, &str, i32)] = &[
    ("cross", "Cross / A", 0), ("circle", "Circle / B", 1),
    ("square", "Square / X", 2), ("triangle", "Triangle / Y", 3),
    ("up", "D-pad Up", 11), ("right", "D-pad Right", 14),
    ("down", "D-pad Down", 12), ("left", "D-pad Left", 13),
    ("l1", "L1 / LB", 9), ("r1", "R1 / RB", 10),
    ("l2", "L2 / LT", -1), ("r2", "R2 / RT", -1),
    ("l3", "L3 / LS", 7), ("r3", "R3 / RS", 8),
    ("create", "Create / View", 4), ("options", "Options / Menu", 6),
    ("touchpad", "Touchpad Click", 20), ("home", "PS / Guide", 5),
    ("mic", "DualSense Mute", -1),
    ("left_fn", "Edge Left Fn", -1), ("right_fn", "Edge Right Fn", -1),
    ("left_paddle", "Left Paddle / L4", 17), ("right_paddle", "Right Paddle / R4", 16),
];

const SCOPES: &[(&str, &str)] = &[("gameplay", "Any Gameplay"), ("foot", "On Foot"), ("driving", "Driving")];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Binding {
    scope: usize,
    buttons: u32,
    key: usize,
}

impl Binding {
    pub(super) fn parse(name: &str, value: &str) -> Option<Self> {
        let (scope, names) = name.split_once('.')?;
        let scope = SCOPES.iter().position(|(id, _)| *id == scope)?;
        let find = |name| BUTTONS.iter().position(|(id, _, _)| *id == name);
        let (first, second) = match names.split_once('+') {
            Some((a, b)) => (find(a)?, Some(find(b)?)),
            None => (find(names)?, None),
        };
        let value = value.to_ascii_uppercase();
        let key = key_index(value.strip_prefix("KEY_")?)?;
        Self::new(scope, first, second, key)
    }

    fn new(scope: usize, first: usize, second: Option<usize>, key: usize) -> Option<Self> {
        if scope >= SCOPES.len() || first >= BUTTONS.len() || key >= KEYS.len()
            || second.is_some_and(|b| b >= BUTTONS.len() || b == first || matches!((first, b), (4, 6) | (6, 4) | (5, 7) | (7, 5)))
        {
            return None;
        }
        let buttons = (1 << first) | second.map_or(0, |b| 1 << b);
        Some(Self { scope, buttons, key })
    }

    pub(super) fn same_source(self, other: Self) -> bool {
        self.scope == other.scope && self.buttons == other.buttons
    }

    #[cfg(not(pengvin))]
    fn name(self) -> String {
        let buttons = BUTTONS.iter().enumerate().filter(|(index, _)| self.buttons & (1 << index) != 0)
            .map(|(_, (id, _, _))| *id).collect::<Vec<_>>().join("+");
        format!("bind.{}.{buttons}", SCOPES[self.scope].0)
    }

    #[cfg(not(pengvin))]
    fn matches(self, ctx: Option<Ctx>, buttons: u32) -> bool {
        let in_scope = match ctx {
            Some(Ctx::Foot) => self.scope != 2,
            Some(Ctx::Driving) => self.scope != 1,
            None => true,
            _ => false,
        };
        in_scope && buttons & self.buttons == self.buttons
    }
}

#[cfg(not(pengvin))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Layout {
    #[default]
    Xbox,
    Nintendo,
    DualShock,
    DualSense,
    DualSenseEdge,
}

#[cfg(not(pengvin))]
impl Layout {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Xbox => "Xbox layout",
            Self::Nintendo => "Nintendo layout",
            Self::DualShock => "DualShock 4",
            Self::DualSense => "DualSense",
            Self::DualSenseEdge => "DualSense Edge",
        }
    }
    pub(crate) fn playstation(self) -> bool {
        matches!(self, Self::DualShock | Self::DualSense | Self::DualSenseEdge)
    }

    fn label(self, button: usize) -> &'static str {
        let (_, label, _) = BUTTONS[button];
        let (sony, xbox) = label.split_once(" / ").unwrap_or((label, label));
        match (self, button) {
            (Self::Nintendo, 0..=3) => ["B", "A", "Y", "X"][button],
            (Self::Nintendo, 8..=11) => ["L", "R", "ZL", "ZR"][button - 8],
            (Self::Nintendo, 14..=17) => ["Minus", "Plus", "Capture", "Home"][button - 14],
            (Self::DualShock, 14) => "Share",
            (layout, _) if layout.playstation() => sony,
            _ => xbox,
        }
    }

    fn includes(self, button: usize) -> bool {
        match self {
            Self::DualSenseEdge => true,
            Self::DualSense => button <= 18,
            Self::DualShock => button <= 17,
            Self::Nintendo => button <= 17,
            Self::Xbox => button < 16 || matches!(button, 17 | 21 | 22),
        }
    }
}

#[cfg(not(pengvin))]
pub(crate) fn scope_names() -> impl Iterator<Item = &'static str> {
    SCOPES.iter().map(|(_, label)| *label)
}

#[cfg(not(pengvin))]
pub(crate) fn key_from_scan(scan: u16, extended: bool) -> Option<usize> {
    let (scan, extended) = match scan {
        0x36 => (0x2A, false), // right Shift sends the same binding as left Shift
        0x1D | 0x38 => (scan, false), // either Ctrl / Alt
        _ => (scan, extended),
    };
    KEYS.iter().position(|&(_, code, ext)| (code, ext) == (scan, extended))
}

#[cfg(not(pengvin))]
fn keyboard_layout() -> windows_sys::Win32::UI::Input::KeyboardAndMouse::HKL {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyboardLayout;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    unsafe { GetKeyboardLayout(GetWindowThreadProcessId(GetForegroundWindow(), std::ptr::null_mut())) }
}

#[cfg(not(pengvin))]
pub(crate) fn key_from_event(scan: u16, extended: bool, virtual_key: u32) -> Option<usize> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MAPVK_VK_TO_VSC_EX, MapVirtualKeyExW};

    if scan != 0 {
        return key_from_scan(scan, extended);
    }
    // Some accessibility tools send virtual-key events without a scancode.
    let mapped = unsafe { MapVirtualKeyExW(virtual_key, MAPVK_VK_TO_VSC_EX, keyboard_layout()) };
    key_from_scan((mapped & 0xFF) as u16, mapped >> 8 == 0xE0)
}

#[cfg(not(pengvin))]
pub(crate) fn key_labels() -> Vec<String> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MAPVK_VSC_TO_VK_EX, MapVirtualKeyExW};

    // Display letters as they are named on the foreground game's layout, but
    // keep the existing physical scancode in the persisted rule.
    let layout = keyboard_layout();
    KEYS.iter().map(|&(name, scan, extended)| {
        let scan = u32::from(scan) | if extended { 0xE000 } else { 0 };
        let vk = unsafe { MapVirtualKeyExW(scan, MAPVK_VSC_TO_VK_EX, layout) };
        match char::from_u32(vk) {
            Some(key) if name.len() == 1 && key.is_ascii_alphanumeric() => key.to_string(),
            _ => name.into(),
        }
    }).collect()
}

/// Index zero in the second-button and key pickers means None / Unbound.
#[cfg(not(pengvin))]
#[derive(Clone, Copy, Default)]
pub(crate) struct Selection {
    pub first: usize,
    pub second: usize,
    pub scope: usize,
    pub output: usize,
}

#[cfg(not(pengvin))]
impl Selection {
    pub(crate) fn from_buttons(layout: Layout, mask: u32, count: u32) -> Option<Self> {
        if mask.count_ones() != count { return None; }
        let mut buttons = (0..BUTTONS.len()).filter(|&button| mask & (1 << button) != 0 && layout.includes(button));
        let first = buttons.next()?;
        let second = buttons.next();
        if u32::from(second.is_some()) + 1 != count { return None; }
        Binding::new(0, first, second, 0)?;
        Some(Self { first, second: second.map_or(0, |button| button + 1), ..Self::default() })
    }

    pub(crate) fn label(self, layout: Layout) -> String {
        let first = layout.label(self.first);
        self.second.checked_sub(1).map_or_else(|| first.to_string(), |second| {
            format!("{first} + {}", layout.label(second))
        })
    }

    fn binding(self) -> Option<Binding> {
        Binding::new(self.scope, self.first, self.second.checked_sub(1), self.output.saturating_sub(1))
    }

    pub fn saved_key(self) -> usize {
        let Some(binding) = self.binding() else { return 0 };
        super::CONFIG.read().unwrap_or_else(|e| e.into_inner()).bindings.iter()
            .rev().find(|saved| saved.same_source(binding)).map_or(0, |saved| saved.key + 1)
    }

    pub(super) fn write(self, doc: &mut super::edit::Doc) -> Option<()> {
        let binding = self.binding()?;
        let line = binding.name();
        // Also remove any manually written variant with the two buttons reversed.
        for key in doc.lines.iter().filter_map(|line| {
            let key = super::edit::key_of(line)?;
            let saved = Binding::parse(key.strip_prefix("bind.")?, "KEY_A")?;
            saved.same_source(binding).then_some(key)
        }).collect::<Vec<_>>() {
            if self.output == 0 || key != line {
                doc.unset(&key);
            }
        }
        if self.output != 0 {
            doc.set(&line, &format!("KEY_{}", KEYS[binding.key].0));
        }
        Some(())
    }
}

#[cfg(not(pengvin))]
pub(crate) fn choices(layout: Layout) -> Vec<Selection> {
    let buttons: Vec<_> = (0..BUTTONS.len()).filter(|&button| layout.includes(button)).collect();
    let mut choices = Vec::new();
    for (index, &first) in buttons.iter().enumerate() {
        for &second in &buttons[index + 1..] {
            if Binding::new(0, first, Some(second), 0).is_some() {
                choices.push(Selection { first, second: second + 1, ..Selection::default() });
            }
        }
    }
    choices.extend(buttons.into_iter().map(|first| Selection { first, ..Selection::default() }));
    choices
}

#[cfg(all(not(pengvin), feature = "vise"))]
pub(crate) const LEFT_BUTTON: u32 = 1 << 7;

#[cfg(not(pengvin))]
pub(crate) fn sony_buttons(face: u8, shoulder: u8, system: u8, full_dualsense: bool) -> u32 {
    const HAT: [u32; 8] = [1 << 4, (1 << 4) | (1 << 5), 1 << 5, (1 << 5) | (1 << 6),
        1 << 6, (1 << 6) | (1 << 7), 1 << 7, (1 << 7) | (1 << 4)];
    let dpad = HAT.get(usize::from(face & 0x0F)).copied().unwrap_or(0);
    let face = u32::from(face >> 4);
    let face = (face & 0b0110) >> 1 | (face & 0b0001) << 2 | (face & 0b1000);
    let sticks = u32::from(shoulder & 0xC0) << 6;
    let menu = u32::from(shoulder & 0x30) << 10;
    let extra = if full_dualsense { (u32::from(system & 4) << 16) | (u32::from(system & 0xF0) << 15) } else { 0 };
    let standard = (u32::from(system & 2) << 15) | (u32::from(system & 1) << 17);
    face | dpad | (u32::from(shoulder & 0x0F) << 8) | sticks | menu | standard | extra
}

#[cfg(not(pengvin))]
pub(crate) fn sdl_buttons(raw: u32, triggers: [i16; 2], layout: Layout) -> u32 {
    let buttons = BUTTONS.iter().enumerate().fold(0, |bits, (i, &(_, _, sdl))| {
        let sdl = if layout == Layout::Nintendo && i == 16 { 15 } else { sdl };
        if sdl >= 0 && raw & (1 << sdl) != 0 { bits | (1 << i) } else { bits }
    });
    buttons | (u32::from(triggers[0] > 16384) << 10) | (u32::from(triggers[1] > 16384) << 11)
}

#[cfg(not(pengvin))]
#[derive(Default)]
pub(super) struct KeyState {
    pub(super) held_through_pause: u128,
}

#[cfg(not(pengvin))]
impl KeyState {
    pub(super) fn update(&mut self, rules: &[Binding], ctx: Option<Ctx>, pads: impl IntoIterator<Item = u32>) -> u128 {
        let (all, active) = pads.into_iter().fold((0, 0), |(mut all, mut active), pad| {
            for rule in rules {
                if rule.matches(None, pad) {
                    all |= 1u128 << rule.key;
                    if rule.matches(ctx, pad) { active |= 1u128 << rule.key; }
                }
            }
            (all, active)
        });
        if matches!(ctx, Some(Ctx::Foot | Ctx::Driving)) {
            self.held_through_pause &= all;
            active & !self.held_through_pause
        } else {
            self.held_through_pause = all;
            0
        }
    }
}

#[cfg(all(test, not(pengvin)))]
mod tests {
    use super::*;

    #[test]
    fn dualsense_chord_requires_both_buttons_on_one_pad_and_a_fresh_press_after_pause() {
        let binding = Binding::parse("driving.l1+cross", "KEY_E").unwrap();
        let l1 = sony_buttons(8, 1, 0, true);
        let cross = sony_buttons(0x28, 0, 0, true);
        let both = sony_buttons(0x28, 1, 0, true);
        let e = 1 << key_index("E").unwrap();
        let mut keys = KeyState::default();
        assert_eq!(l1 | cross, both);
        assert_eq!(keys.update(&[binding], Some(Ctx::Driving), [l1, cross]), 0);
        assert_eq!(keys.update(&[binding], Some(Ctx::Foot), [both]), 0);
        assert_eq!(keys.update(&[binding], Some(Ctx::Driving), [both]), e);
        assert_eq!(keys.update(&[binding], Some(Ctx::Menu), [both]), 0);
        assert_eq!(keys.update(&[binding], Some(Ctx::Driving), [both]), 0);
        assert_eq!(keys.update(&[binding], Some(Ctx::Driving), [l1]), 0);
        assert_eq!(keys.update(&[binding], Some(Ctx::Driving), [both]), e);
    }

    #[test]
    fn selecting_a_chord_updates_or_clears_the_same_binding_in_either_button_order() {
        let mut doc = super::super::edit::Doc::new("shift = btn17\nfoot.btn16 = X\nbind.gameplay.l1+cross = KEY_A\n");
        let e = key_index("E").unwrap() + 1;
        let mut selection = Selection { first: 0, second: 9, output: e, ..Selection::default() };
        assert!(selection.write(&mut doc).is_some());
        assert_eq!(doc.text(), "shift = btn17\nfoot.btn16 = X\nbind.gameplay.cross+l1 = KEY_E\n");
        selection = Selection { first: 8, second: 1, output: 0, ..selection };
        assert!(selection.write(&mut doc).is_some());
        assert_eq!(doc.text(), "shift = btn17\nfoot.btn16 = X\n");
        assert!(Binding::parse("gameplay.l1+l1", "KEY_E").is_none());
        assert!(Binding::parse("gameplay.up+down", "KEY_E").is_none());
    }

    #[test]
    fn sony_reports_map_face_buttons_and_edge_controls_to_the_picker_labels() {
        let pairs = [(0x18, "square"), (0x28, "cross"), (0x48, "circle"), (0x88, "triangle")];
        for (face, button) in pairs {
            let binding = Binding::parse(&format!("gameplay.{button}"), "KEY_A").unwrap();
            assert_eq!(sony_buttons(face, 0, 0, true), binding.buttons);
        }
        let left_paddle = Binding::parse("gameplay.left_paddle", "KEY_A").unwrap();
        assert_eq!(sony_buttons(8, 0, 0x40, true), left_paddle.buttons);
        assert_eq!(sony_buttons(8, 0, 0x40, false), 0);
    }

    #[test]
    fn picker_lists_each_possible_combo_once_then_single_buttons_for_the_selected_pad() {
        let edge = choices(Layout::DualSenseEdge);
        let total_pairs = BUTTONS.len() * (BUTTONS.len() - 1) / 2 - 2;
        assert_eq!(edge.len(), total_pairs + BUTTONS.len());
        assert_eq!(edge[0].label(Layout::DualSenseEdge), "Cross + Circle");
        assert_eq!(edge[total_pairs].label(Layout::DualSenseEdge), "Cross");
        let distinct = edge.iter().map(|choice| choice.binding().unwrap().buttons)
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(edge.len(), distinct.len());
        assert_eq!(choices(Layout::Xbox)[0].label(Layout::Xbox), "A + B");
        assert_eq!(choices(Layout::Nintendo)[0].label(Layout::Nintendo), "B + A");
        assert!(choices(Layout::DualShock).iter().all(|choice| !choice.label(Layout::DualShock).contains("Fn")));
    }

    #[cfg(all(not(pengvin), feature = "vise"))]
    #[test]
    fn response_shortcut_consumes_left_for_remapping_on_only_its_pad() {
        use crate::input::{self, LEFT, ResponseChord, Source};
        let rules = [
            Binding::parse("driving.r3+left", "KEY_E").unwrap(),
            Binding::parse("driving.left", "KEY_F").unwrap(),
        ];
        let combined_keys = (1 << key_index("E").unwrap()) | (1 << key_index("F").unwrap());
        let keys = || input::with_remap_buttons(|pads| {
            KeyState::default().update(&rules, Some(Ctx::Driving), pads) & combined_keys
        });
        let mut chord = ResponseChord::default();
        let mut publish = |face, buttons, r3| {
            let menu = input::from_sony(face, buttons);
            let remap = sony_buttons(face, buttons, 0, true);
            let (toggle, flags) = chord.update(true, r3, menu & LEFT != 0);
            input::publish_buttons(Source::Hid, 85, menu | flags, remap, Layout::DualSense);
            toggle
        };
        assert!(!publish(8, 0x80, true));
        assert!(publish(6, 0x80, true));
        assert_eq!(keys(), 0);
        assert!(input::pad_samples().iter().any(|pad| {
            pad.id == (Source::Hid, 85) && pad.buttons & LEFT_BUTTON != 0
        }));
        assert!(!publish(6, 0, false));
        assert_eq!(keys(), 0);

        input::publish_buttons(Source::Hid, 86, LEFT, LEFT_BUTTON, Layout::DualSense);
        assert_eq!(keys(), 1 << key_index("F").unwrap());
        input::forget(Source::Hid, 86);

        assert!(!publish(8, 0, false));
        assert!(!publish(6, 0, false));
        assert_eq!(keys(), 1 << key_index("F").unwrap());
        input::forget(Source::Hid, 85);
    }
}
