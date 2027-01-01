// SPDX-License-Identifier: GPL-3.0-or-later
//! The settings overlay on PengVIn: same rows, keys and pad controls as the
//! Windows one (`menu.rs`), drawn into the game's picture by PengVIn.
//!
//! Keys arrive on PengVIn's input thread and are only queued there. The
//! controller thread acts on them and on the pad in [`step`], and leaves what
//! the page shows in [`SHOWN`] for the drawing thread.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::panel::{self, ITEM_COUNT, View};
use crate::pengvin::abi::{Surface, Utf8};
use crate::pengvin::{device, pad, status_label, window_focused};
use crate::remap::pages::{Act, Kind};
use crate::{config, input, update};

static OPEN: AtomicBool = AtomicBool::new(false);
/// The open page as last drawn up by the controller thread.
static SHOWN: Mutex<Option<Arc<View>>> = Mutex::new(None);
static KEYS: Mutex<Vec<Key>> = Mutex::new(Vec::new());
static NOTICE: Mutex<Option<(String, Option<Instant>)>> = Mutex::new(None);
static PAD: Mutex<Option<PadNav>> = Mutex::new(None);

const NOTICE_FOR: Duration = Duration::from_secs(9);
/// How often the page is drawn up again when nothing was pressed (status line, countdown).
const REDRAW_EVERY: Duration = Duration::from_millis(100);
/// How often an open remapping page looks for edits to the file.
const REREAD_EVERY: Duration = Duration::from_millis(500);
const MOD_SHIFT: u8 = 1 << 1;

const VK_TAB: u8 = 0x09;
const VK_RETURN: u8 = 0x0D;
const VK_ESCAPE: u8 = 0x1B;
const VK_SPACE: u8 = 0x20;
const VK_LEFT: u8 = 0x25;
const VK_UP: u8 = 0x26;
const VK_RIGHT: u8 = 0x27;
const VK_DOWN: u8 = 0x28;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Key {
    Toggle,
    Reload,
    Tab(i32),
    Nav(u8),
}

#[derive(Default)]
struct PadNav {
    repeater: input::Repeater,
    combo: bool,
    /// After the controller shortcut fires, ignore the pad until it is released.
    quiet: bool,
    drawn: Option<Instant>,
    reread: Option<Instant>,
}

pub fn is_open() -> bool {
    OPEN.load(Ordering::Acquire)
}

/// Queues a short notice shown at the top of the game (used for "update available").
pub fn notify(text: String) {
    *NOTICE.lock().unwrap_or_else(PoisonError::into_inner) = Some((text, None));
}

fn set_open(open: bool) {
    panel::close_pages();
    if open {
        panel::show_first_tab();
        // The overlay shows an available update itself.
        *NOTICE.lock().unwrap_or_else(PoisonError::into_inner) = None;
        draw_up();
    } else {
        pad::overlay_closing();
    }
    OPEN.store(open, Ordering::Release);
}

fn draw_up() {
    let mut view = panel::view(|| format!("Hook: {}   |   Pad: {}", status_label(), device::connected_summary()));
    // PengVIn's font is only sure to have plain letters.
    for row in &mut view.rows {
        row.label = row.label.replace('·', "|");
    }
    *SHOWN.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(view));
}

/// Toggles the overlay, called by PengVIn Hotkeys when actions are registered.
pub fn toggle() {
    set_open(!is_open());
}

/// Reloads `GyroAim.ini`, preserving any active `LARP_DS_GYRO_*` overrides.
pub fn reload() {
    if let Some(s) = config::reload_from_disk() {
        tracing::info!(enabled = s.enabled, activation = ?s.activation, driving = ?s.driving, space = ?s.space, "GyroAim reloaded settings from GyroAim.ini");
    }
}

/// A key press. `true` keeps it from the game.
pub fn on_key(vk: u8, repeats: u16, modifiers: u8) -> bool {
    let menu_key_matches = config::current().menu_hotkey() == Some(u32::from(vk));
    let key = if menu_key_matches && modifiers & MOD_SHIFT != 0 {
        if repeats > 0 {
            return true;
        }
        Key::Reload
    } else if menu_key_matches && !crate::pengvin::actions_registered() {
        if repeats > 0 {
            return true;
        }
        Key::Toggle
    } else if is_open() && vk == VK_TAB {
        if repeats > 0 { return true; }
        Key::Tab(if modifiers & MOD_SHIFT != 0 { -1 } else { 1 })
    } else if is_open()
        && (matches!(vk, VK_RETURN | VK_ESCAPE | VK_SPACE | VK_LEFT | VK_UP | VK_RIGHT | VK_DOWN | b'R')
            || (cfg!(feature = "pengvin-update-check") && vk == b'U'))
    {
        // Holding an arrow repeats; holding Enter must not press through several pages.
        if repeats > 0 && !matches!(vk, VK_LEFT | VK_UP | VK_RIGHT | VK_DOWN) {
            return true;
        }
        Key::Nav(vk)
    } else {
        return false;
    };
    KEYS.lock().unwrap_or_else(PoisonError::into_inner).push(key);
    true
}

/// Acts on queued keys and on the pad's buttons, as published through [`input`].
pub fn step(now: Instant) {
    let keys = std::mem::take(&mut *KEYS.lock().unwrap_or_else(PoisonError::into_inner));
    let mut changed = !keys.is_empty();
    for key in keys {
        match key {
            Key::Toggle => set_open(!is_open()),
            Key::Reload => reload(),
            Key::Tab(direction) if is_open() => panel::cycle_tab(direction),
            Key::Tab(_) => {}
            Key::Nav(vk) if is_open() => on_nav(vk),
            Key::Nav(_) => {}
        }
    }
    let buttons = if window_focused() { input::poll() } else { 0 };
    let mut state = PAD.lock().unwrap_or_else(PoisonError::into_inner);
    let pad = state.get_or_insert_default();
    let (pressed, repeated) = pad.repeater.update(buttons, now);
    let combo = config::current().controller_menu && buttons & input::MENU_COMBO == input::MENU_COMBO;
    if combo && !pad.combo {
        pad.quiet = true;
    }
    pad.combo = combo;
    let quiet = pad.quiet;
    if quiet && buttons & !input::RB == 0 {
        pad.quiet = false;
    }
    if panel::capturing() {
        // The next press picks an input, so it must not steer the overlay.
        changed |= panel::poll_capture(window_focused(), now);
        pad.quiet = true;
    } else if combo && pressed & input::MENU_COMBO != 0 && !crate::pengvin::actions_registered() {
        set_open(!is_open());
    } else if is_open() && !quiet && !combo && !panel::in_pages() && pressed & (input::LB | input::RB) != 0 {
        panel::cycle_tab(if pressed & input::LB != 0 { -1 } else { 1 });
        changed = true;
    } else if is_open() && !quiet && buttons & input::RB == 0 {
        let nav = pressed | repeated;
        changed |= nav != 0;
        for (button, vk) in [(input::UP, VK_UP), (input::DOWN, VK_DOWN), (input::LEFT, VK_LEFT), (input::RIGHT, VK_RIGHT)] {
            if nav & button != 0 {
                on_nav(vk);
            }
        }
        if pressed & input::A != 0 {
            on_nav(VK_RETURN);
        }
        #[cfg(feature = "pengvin-update-check")]
        if pressed & input::Y != 0 && !panel::in_pages() {
            update::open_release_page();
        }
        if pressed & input::B != 0 {
            on_nav(VK_ESCAPE);
        }
    }
    let due = |at: Option<Instant>, every| at.is_none_or(|t| now.saturating_duration_since(t) >= every);
    if is_open() && due(pad.reread, REREAD_EVERY) {
        pad.reread = Some(now);
        panel::refresh_pages();
    }
    if is_open() && (changed || due(pad.drawn, REDRAW_EVERY)) {
        pad.drawn = Some(now);
        draw_up();
    }
}

fn on_nav(vk: u8) {
    if panel::capturing() && vk != VK_ESCAPE {
        return;
    }
    match vk {
        VK_ESCAPE => {
            if !panel::back() {
                set_open(false);
            }
        }
        VK_UP => panel::move_selection(-1),
        VK_DOWN => panel::move_selection(1),
        VK_LEFT => panel::act(Act::Left),
        VK_RIGHT => panel::act(Act::Right),
        VK_RETURN | VK_SPACE => panel::act(Act::Go),
        b'R' if panel::in_pages() => panel::refresh_pages(),
        b'R' => reload(),
        #[cfg(feature = "pengvin-update-check")]
        b'U' => update::open_release_page(),
        _ => {}
    }
}

// --- Drawing. Sizes are for a 1080 pixel high picture. ---

const WIDTH: f32 = 640.0;
const VALUE_W: f32 = 240.0;
/// The remapping pages have longer names and values.
const REMAP_WIDTH: f32 = 640.0;
const REMAP_VALUE_W: f32 = 290.0;
const HEADER_H: f32 = 46.0;
const STATUS_H: f32 = 26.0;
const TABS_H: f32 = 30.0;
const HELP_H: f32 = 56.0;
const ROW_H: f32 = 27.0;
const FOOTER_H: f32 = 50.0;
const PAD_X: f32 = 18.0;
const NOTICE_W: f32 = 600.0;
const NOTICE_H: f32 = 64.0;
const NOTICE_TOP: f32 = 36.0;

type Color = [f32; 3];

const fn rgb(hex: u32) -> Color {
    [(hex >> 16 & 0xff) as f32 / 255.0, (hex >> 8 & 0xff) as f32 / 255.0, (hex & 0xff) as f32 / 255.0]
}
const BG: Color = rgb(0x16191E);
const ROW_ALT: Color = rgb(0x1B1F24);
const SELECTION: Color = rgb(0x223A57);
const HEADER: Color = rgb(0x101317);
const BORDER: Color = rgb(0x303A46);
const TEXT: Color = rgb(0xE4EAF0);
const DIM: Color = rgb(0x96A0AC);
const ACCENT: Color = rgb(0x7ABEFF);
const GOOD: Color = rgb(0x8CDC78);
const WARN: Color = rgb(0xFFBE60);

const LEFT: i32 = 0;
const RIGHT: i32 = 2;

/// Draws at 1080p sizes from a corner of the picture.
struct Painter<'a> {
    surface: &'a Surface,
    x: f32,
    y: f32,
    scale: f32,
}

impl Painter<'_> {
    fn fill(&self, x: f32, y: f32, w: f32, h: f32, [r, g, b]: Color) {
        let k = self.scale;
        // SAFETY: the surface and its functions are lent for the overlay call this runs in.
        unsafe { (self.surface.rect)(self.surface.ctx, self.x + x * k, self.y + y * k, w * k, h * k, r, g, b, 0.94, 0.0) };
    }

    fn outline(&self, w: f32, h: f32, [r, g, b]: Color) {
        let k = self.scale;
        // SAFETY: as in `fill`.
        unsafe { (self.surface.outline)(self.surface.ctx, self.x, self.y, w * k, h * k, r, g, b, 1.0, 0.0, 1.0) };
    }

    fn measure(&self, text: &str, scale: f32) -> (f32, f32) {
        let (mut w, mut h) = (0.0, 0.0);
        // SAFETY: as in `fill`; `w` and `h` outlive the call.
        unsafe { (self.surface.measure)(self.surface.ctx, Utf8::new(text), scale, &mut w, &mut h) };
        (w, h)
    }

    /// The host's text scale for letters `size` high at 1080p. Found the way
    /// PengVIn's own SDK does it: from how wide a known line comes out.
    fn text_scale(&self, size: f32) -> f32 {
        const SAMPLE: &str = "The quick brown fox jumps over the lazy dog";
        let want = 20.764 * size * self.scale;
        let mut scale = (size * self.scale / 16.0).clamp(0.25, 16.0);
        let mut best = (f32::INFINITY, scale);
        for _ in 0..4 {
            let (width, _) = self.measure(SAMPLE, scale);
            if !width.is_finite() || width <= 0.0 {
                break;
            }
            let miss = (width - want).abs();
            if miss < best.0 {
                best = (miss, scale);
            }
            scale = (scale * want / width).clamp(0.25, 16.0);
        }
        best.1
    }

    /// One line, centred in the row from `top`, `height` high, cut to `room`.
    fn text(&self, text: &str, x: f32, (top, height): (f32, f32), scale: f32, room: f32, [r, g, b]: Color, align: i32) {
        if text.is_empty() {
            return;
        }
        let k = self.scale;
        let (mut w, mut h) = self.measure(text, scale);
        let mut text = std::borrow::Cow::Borrowed(text);
        while w > room * k && text.chars().count() > 4 {
            let keep = text.chars().count() - 4;
            text = std::borrow::Cow::Owned(format!("{}...", text.chars().take(keep).collect::<String>()));
            (w, h) = self.measure(&text, scale);
        }
        let y = self.y + (top + height / 2.0) * k - h / 2.0;
        // SAFETY: as in `fill`; the host reads the text during the call.
        unsafe { (self.surface.text)(self.surface.ctx, self.x + x * k, y, Utf8::new(&text), scale, r, g, b, 1.0, align) };
    }
}

/// Called for every frame of the game.
pub fn draw(surface: &Surface) {
    let sized = |v: f32| v.is_finite() && v >= 1.0;
    if !sized(surface.width) || !sized(surface.height) {
        return;
    }
    // As big as on Windows, but never bigger than the picture.
    let total = HEADER_H + STATUS_H + ITEM_COUNT as f32 * ROW_H + FOOTER_H;
    let scale = (surface.height / 1080.0).clamp(1.0, 2.5).min(surface.height / (total + TABS_H + HELP_H)).min(surface.width / REMAP_WIDTH);
    if is_open() {
        let Some(view) = SHOWN.lock().unwrap_or_else(PoisonError::into_inner).clone() else {
            return;
        };
        let width = if view.remap { REMAP_WIDTH } else { WIDTH };
        let total = if view.tab.is_some() { total + TABS_H + HELP_H } else { total };
        let (x, y) = ((surface.width - width * scale) / 2.0, (surface.height - total * scale) / 2.0);
        draw_menu(&Painter { surface, x, y, scale }, &view, width, total);
        return;
    }
    let text = {
        let mut notice = NOTICE.lock().unwrap_or_else(PoisonError::into_inner);
        let Some((text, shown)) = notice.as_mut() else {
            return;
        };
        if shown.get_or_insert_with(Instant::now).elapsed() >= NOTICE_FOR {
            *notice = None;
            return;
        }
        text.clone()
    };
    let x = (surface.width - NOTICE_W * scale) / 2.0;
    draw_notice(&Painter { surface, x, y: NOTICE_TOP * scale, scale }, &text);
}

fn draw_menu(p: &Painter, view: &View, width: f32, total: f32) {
    let (title, body, small) = (p.text_scale(18.0), p.text_scale(15.0), p.text_scale(13.0));
    let inner = width - 2.0 * PAD_X;
    p.fill(0.0, 0.0, width, total, BG);
    p.fill(0.0, 0.0, width, HEADER_H, HEADER);
    let (badge, color) = match update::available() {
        _ if view.remap && view.rows.len() <= ITEM_COUNT => (String::new(), DIM),
        _ if view.remap => (format!("{} / {}", view.sel + 1, view.rows.len()), DIM),
        Some(tag) => (format!("Update {tag} out - U / Y"), GOOD),
        None => (format!("v{}", update::CURRENT), DIM),
    };
    let badge_room = inner * if view.remap { 0.2 } else { 0.4 };
    p.text(&view.title, PAD_X, (0.0, HEADER_H), title, inner - badge_room, ACCENT, LEFT);
    p.text(&badge, width - PAD_X, (0.0, HEADER_H), small, badge_room, color, RIGHT);

    p.fill(0.0, HEADER_H, width, STATUS_H, ROW_ALT);
    p.text(&view.status, PAD_X, (HEADER_H, STATUS_H), small, inner, if view.warn { WARN } else { DIM }, LEFT);

    let mut list_top = HEADER_H + STATUS_H;
    if let Some(selected) = view.tab {
        let cell = width / panel::tab_count() as f32;
        for index in 0..panel::tab_count() {
            let left = index as f32 * cell;
            let active = index == selected;
            p.fill(left, list_top, cell, TABS_H, if active { SELECTION } else { HEADER });
            p.text(panel::tab_label(index), left + 6.0, (list_top, TABS_H), small, cell - 12.0, if active { ACCENT } else { DIM }, LEFT);
        }
        list_top += TABS_H;
    }
    let value_w = if view.remap { REMAP_VALUE_W } else { VALUE_W };
    for (line, (i, item)) in view.rows.iter().enumerate().skip(view.top).take(ITEM_COUNT).enumerate() {
        let row = (list_top + line as f32 * ROW_H, ROW_H);
        if item.kind == Kind::Heading {
            p.fill(0.0, row.0, width, ROW_H, HEADER);
            p.text(&item.label, PAD_X, row, small, inner, ACCENT, LEFT);
            continue;
        }
        let selected = i == view.sel;
        if selected {
            p.fill(0.0, row.0, width, ROW_H, SELECTION);
            p.fill(0.0, row.0, 4.0, ROW_H, ACCENT);
        } else if i % 2 == 1 {
            p.fill(0.0, row.0, width, ROW_H, ROW_ALT);
        }
        let color = match (item.kind, selected) {
            (Kind::Danger, _) => WARN,
            (Kind::Disabled, _) => DIM,
            (_, true) => ACCENT,
            _ => TEXT,
        };
        // Arrows get their own place, so a long value is cut and they are not.
        let (value, right) = match item.kind {
            Kind::Link => (item.value.clone(), ">"),
            Kind::Value if selected => (format!("<  {}", item.value), ">"),
            _ => (item.value.clone(), ""),
        };
        let arrow = if right.is_empty() { 0.0 } else { 16.0 };
        p.text(&item.label, PAD_X, row, body, width - value_w - PAD_X, color, LEFT);
        p.text(&value, width - PAD_X - arrow, row, body, value_w - PAD_X - arrow, TEXT, RIGHT);
        p.text(right, width - PAD_X, row, body, 16.0, TEXT, RIGHT);
    }

    let footer = total - FOOTER_H;
    if view.tab.is_some() {
        let top = footer - HELP_H;
        p.fill(0.0, top, width, HELP_H, ROW_ALT);
        let mut lines = vec![String::new()];
        for word in view.help.split_whitespace() {
            let line = lines.last_mut().unwrap();
            let next = if line.is_empty() { word.to_owned() } else { format!("{line} {word}") };
            if p.measure(&next, small).0 <= inner * p.scale || line.is_empty() {
                *line = next;
            } else {
                lines.push(word.to_owned());
            }
        }
        for (index, line) in lines.iter().take(3).enumerate() {
            p.text(line, PAD_X, (top + 4.0 + index as f32 * 16.0, 16.0), small, inner, DIM, LEFT);
        }
    }
    p.fill(0.0, footer, width, FOOTER_H, HEADER);
    let key = config::format_vk(config::current().menu_hotkey());
    let (keys, pad) = if view.remap {
        (
            format!("Keys   Up/Down select   Left/Right change / clear   Enter open   Esc back   {key} close"),
            "Pad    D-pad select / change   A open / change   B back   RB + Down close",
        )
    } else {
        (
            format!("Tab / Shift+Tab tabs   Up/Down select   Left/Right change   Esc / {key} close"),
            "LB / RB tabs   D-pad select / change   A open   B close   RB + Down toggle",
        )
    };
    p.text(&keys, PAD_X, (footer, FOOTER_H / 2.0), small, inner, DIM, LEFT);
    p.text(pad, PAD_X, (footer + FOOTER_H / 2.0, FOOTER_H / 2.0), small, inner, DIM, LEFT);
    p.outline(width, total, BORDER);
}

fn draw_notice(p: &Painter, text: &str) {
    let inner = NOTICE_W - 2.0 * PAD_X;
    p.fill(0.0, 0.0, NOTICE_W, NOTICE_H, HEADER);
    p.fill(0.0, 0.0, 5.0, NOTICE_H, GOOD);
    p.text(text, PAD_X, (6.0, 26.0), p.text_scale(16.0), inner, GOOD, LEFT);
    let key = config::format_vk(config::current().menu_hotkey());
    #[cfg(feature = "pengvin-update-check")]
    let hint = format!("Open GyroAim with {key} or RB + D-pad down, then press U / Y for the download page");
    #[cfg(not(feature = "pengvin-update-check"))]
    let hint = format!("Update GyroAim through the launcher's Mod Browser ({key} opens the menu)");
    p.text(&hint, PAD_X, (32.0, 26.0), p.text_scale(13.0), inner, DIM, LEFT);
    p.outline(NOTICE_W, NOTICE_H, BORDER);
}
