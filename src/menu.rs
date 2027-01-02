// SPDX-License-Identifier: GPL-3.0-or-later
//! In-game live settings overlay.
//!
//! Open / close with `F4` (configurable) or **RB + D-pad down** on a
//! controller; `Shift+F4` reloads `GyroAim.ini`. Every change applies
//! immediately and saves to `GyroAim.ini`.
//!
//! The overlay is a translucent, topmost tool window drawn over the game's
//! client area. It never takes focus (no taskbar button, no Alt-Tab entry, so
//! a fullscreen game is not minimised), and is hidden whenever the game is not
//! the foreground window. While it is open, its navigation keys are held back
//! from the game by a low-level keyboard hook and controller input is held back
//! through the `XInputGetState` hook (see `xinput.rs`).
//!
//! The last row opens the remapping pages (`remap/pages.rs`), which edit
//! `GyroRemap.ini`; this file only draws their rows and passes the input on.
//!
//! The same window also shows a short notice when a GyroAim update is out.

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW,
    CreateSolidBrush, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, DeleteDC,
    DeleteObject, DrawTextW, EndPaint, FillRect, FrameRect, HDC, InvalidateRect, PAINTSTRUCT,
    SRCCOPY, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
#[cfg(feature = "vise")]
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect,
    GetForegroundWindow, GetMessageW, GetWindowThreadProcessId, HC_ACTION, HHOOK, HWND_TOPMOST,
    IDC_ARROW, IsIconic, IsWindow, KBDLLHOOKSTRUCT, LLKHF_EXTENDED, LWA_ALPHA, LoadCursorW, MA_NOACTIVATE, MSG,
    PostMessageW, RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SetLayeredWindowAttributes, SetTimer, SetWindowPos, SetWindowsHookExW, ShowWindow,
    TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_APP, WM_ERASEBKGND, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOUSEWHEEL, WM_PAINT, WM_SYSKEYDOWN, WM_TIMER, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_sys::w;

use crate::config;
use crate::panel::{self, ITEM_COUNT};
use crate::remap::pages::{Act, Kind};
use crate::{input, remap, update};

static OPEN: AtomicBool = AtomicBool::new(false);
static BINDING_PICKER: AtomicBool = AtomicBool::new(false);
static PICKER_KEYBOARD: AtomicBool = AtomicBool::new(true);
static MENU_HWND: AtomicIsize = AtomicIsize::new(0);
#[derive(Clone)]
struct Notice {
    text: String,
    update: bool,
}

static NOTICE: Mutex<Option<Notice>> = Mutex::new(None);

const TICK_MS: u32 = 16;
const NOTICE_FOR: Duration = Duration::from_secs(9);
const RESPONSE_NOTICE_FOR: Duration = Duration::from_millis(1400);
const STATUS_REFRESH: Duration = Duration::from_millis(500);
const ALPHA: u8 = 240;

/// Posted by the keyboard hook: `wparam` is the virtual key.
const WM_APP_KEY: u32 = WM_APP + 1;
/// Posted from other threads to re-evaluate what to show right away.
const WM_APP_REFRESH: u32 = WM_APP + 2;
const WM_APP_TOGGLE: u32 = WM_APP + 3;
const WM_APP_CLOSE_PICKER: u32 = WM_APP + 4;
const WM_APP_BINDING_KEY: u32 = WM_APP + 5;
#[cfg(feature = "vise")]
const WM_APP_RESPONSE_TOGGLE: u32 = WM_APP + 6;
#[cfg(feature = "vise")]
const WM_APP_RESPONSE_PAD: u32 = WM_APP + 7;

// Layout at 1080p; scaled with the game's height.
const WIN_W: i32 = 640;
const HEADER_H: i32 = 46;
const STATUS_H: i32 = 26;
const TABS_H: i32 = 30;
const HELP_H: i32 = 56;
const ROW_H: i32 = 27;
const FOOTER_H: i32 = 50;
const VALUE_W: i32 = 240;
/// The remapping pages have longer names and values.
const REMAP_WIN_W: i32 = 640;
const REMAP_VALUE_W: i32 = 270;
const PAD_X: i32 = 18;
const NOTICE_W: i32 = 600;
const NOTICE_H: i32 = 64;
const NOTICE_TOP: i32 = 36;
const RESPONSE_NOTICE_W: i32 = 224;
const RESPONSE_NOTICE_H: i32 = 48;
const RESPONSE_NOTICE_INSET: i32 = 24;

const RGB_BG: COLORREF = 0x001E1916; // #16191E
const RGB_ROW_ALT: COLORREF = 0x00241F1B; // #1B1F24
const RGB_SEL: COLORREF = 0x00573A22; // #223A57
const RGB_HEADER: COLORREF = 0x00171310; // #101317
const RGB_BORDER: COLORREF = 0x00463A30; // #303A46
const RGB_TEXT: COLORREF = 0x00F0EAE4; // #E4EAF0
const RGB_DIM: COLORREF = 0x00ACA096; // #96A0AC
const RGB_ACCENT: COLORREF = 0x00FFBE7A; // #7ABEFF
const RGB_GOOD: COLORREF = 0x0078DC8C; // #8CDC78
const RGB_WARN: COLORREF = 0x0060BEFF; // #FFBE60

pub fn is_open() -> bool {
    OPEN.load(Ordering::Acquire)
}

pub(crate) fn binding_picker_open() -> bool {
    BINDING_PICKER.load(Ordering::Acquire)
}

/// Called from VISE's settings poll, on this overlay's window thread.
pub(crate) fn open_binding_picker() -> bool {
    set_open(true);
    if !panel::open_binding_picker() {
        set_open(false);
        hint("Could not open GyroRemap.ini");
        return false;
    }
    with_ui(|ui| ui.pad_quiet = true);
    PICKER_KEYBOARD.store(true, Ordering::Release);
    BINDING_PICKER.store(true, Ordering::Release);
    repaint();
    true
}

#[cfg(feature = "vise")]
pub(crate) fn close_binding_picker() {
    if binding_picker_open() { post(WM_APP_CLOSE_PICKER, 0); }
}

/// Queues a short notice shown at the top of the game window the next time
/// the game is in the foreground (used for "update available").
pub fn notify(text: String) {
    show_notice(Notice { text, update: true });
}

pub(super) fn hint(text: &str) {
    show_notice(Notice { text: text.into(), update: false });
}

fn show_notice(notice: Notice) {
    *NOTICE.lock().unwrap_or_else(PoisonError::into_inner) = Some(notice);
    post(WM_APP_REFRESH, 0);
}

/// Opens or closes the settings overlay from any thread.
pub fn toggle() {
    post(WM_APP_TOGGLE, 0);
}

#[cfg(feature = "vise")]
pub(crate) fn request_response_pad_toggle(shortcut: config::ResponseTogglePad) {
    post(WM_APP_RESPONSE_PAD, shortcut as usize);
}

fn post(msg: u32, wparam: WPARAM) {
    let hwnd = MENU_HWND.load(Ordering::Acquire);
    if hwnd != 0 {
        unsafe { PostMessageW(hwnd as HWND, msg, wparam, 0) };
    }
}

/// Starts the overlay thread (hotkeys, controller shortcut, drawing).
pub fn start() {
    let _ = std::thread::Builder::new().name("gyro-aim-menu".into()).spawn(run_window);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Hidden,
    Menu,
    Remap,
    Picker(usize),
    Notice,
    ResponseNotice,
}

impl Mode {
    fn is_menu(self) -> bool {
        matches!(self, Mode::Menu | Mode::Remap | Mode::Picker(_))
    }

    /// `(window width, value column width)`.
    fn widths(self) -> (i32, i32) {
        if matches!(self, Mode::Remap | Mode::Picker(_)) { (REMAP_WIN_W, REMAP_VALUE_W) } else { (WIN_W, VALUE_W) }
    }

    fn visible_rows(self) -> usize {
        match self {
            Mode::Picker(count) => count.min(ITEM_COUNT),
            _ => ITEM_COUNT,
        }
    }

    fn list_top(self) -> i32 { HEADER_H + STATUS_H + if self == Mode::Menu { TABS_H } else { 0 } }

    fn footer_top(self) -> i32 {
        self.list_top() + self.visible_rows() as i32 * ROW_H + if self == Mode::Menu { HELP_H } else { 0 }
    }
}

struct Ui {
    hwnd: HWND,
    mode: Mode,
    placed: Option<(RECT, Mode)>,
    scale: f32,
    game: HWND,
    prev_hotkey: bool,
    prev_combo: bool,
    /// After the overlay shortcut fires, ignore navigation until it is released.
    pad_quiet: bool,
    repeater: input::Repeater,
    hook: HHOOK,
    notice: Option<(Notice, Option<Instant>)>,
    notice_paused: Option<Instant>,
    response_notice: Option<(&'static str, Instant)>,
    last_status: Instant,
    settings_revision: u64,
}

thread_local! {
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
}

fn with_ui<R>(f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    UI.with(|ui| ui.borrow_mut().as_mut().map(f))
}

fn run_window() {
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(std::ptr::null());
        let class_name = w!("GyroAimOverlay");
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: std::ptr::null_mut(),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name,
        };
        let _ = RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
            class_name,
            w!("GyroAim"),
            WS_POPUP,
            0,
            0,
            WIN_W,
            200,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null::<c_void>(),
        );
        if hwnd.is_null() {
            tracing::warn!("GyroAim could not create the settings overlay window");
            return;
        }
        SetLayeredWindowAttributes(hwnd, 0, ALPHA, LWA_ALPHA);
        UI.with(|ui| {
            *ui.borrow_mut() = Some(Ui {
                hwnd,
                mode: Mode::Hidden,
                placed: None,
                scale: 1.0,
                game: std::ptr::null_mut(),
                prev_hotkey: false,
                prev_combo: false,
                pad_quiet: false,
                repeater: input::Repeater::default(),
                hook: std::ptr::null_mut(),
                notice: None,
                notice_paused: None,
                response_notice: None,
                last_status: Instant::now(),
                settings_revision: config::revision(),
            })
        });
        MENU_HWND.store(hwnd as isize, Ordering::Release);
        SetTimer(hwnd, 1, TICK_MS, None);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// The game's window when it (not some other app) is in the foreground.
fn game_foreground(ours: HWND) -> Option<HWND> {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_null() || fg == ours || IsIconic(fg) != 0 {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, &mut pid);
        (pid == std::process::id()).then_some(fg)
    }
}

fn key_down(vk: u32) -> bool {
    unsafe { GetAsyncKeyState(vk as i32) as u16 & 0x8000 != 0 }
}

fn set_open(open: bool) {
    if !open {
        BINDING_PICKER.store(false, Ordering::Release);
        remap::overlay_closing();
    }
    OPEN.store(open, Ordering::Release);
    if open {
        panel::show_first_tab();
        // The menu shows any pending notice itself.
        with_ui(|ui| ui.notice = None);
        NOTICE.lock().unwrap_or_else(PoisonError::into_inner).take();
    }
    panel::close_pages();
    tracing::debug!(open, "GyroAim settings menu toggled");
}

fn tick() {
    let Some(ours) = with_ui(|ui| ui.hwnd) else {
        return;
    };
    let now = Instant::now();
    let game = game_foreground(ours);
    #[cfg(feature = "vise")]
    crate::vise::pause::poll();
    let settings = config::current();

    // Keyboard hotkey (F4 by default; Shift+F4 reloads the INI).
    let hotkey = settings.menu_hotkey().is_some_and(key_down);
    let hotkey_rising = with_ui(|ui| std::mem::replace(&mut ui.prev_hotkey, hotkey)) == Some(false) && hotkey;
    if hotkey_rising && game.is_some() && !binding_picker_open() {
        if key_down(u32::from(VK_SHIFT)) {
            if let Some(reloaded) = config::reload_from_disk() {
                tracing::info!(
                    enabled = reloaded.enabled,
                    activation = ?reloaded.activation,
                    driving = ?reloaded.driving,
                    space = ?reloaded.space,
                    touch_gate = ?reloaded.touch_gate,
                    steering = reloaded.steering,
                    "GyroAim reloaded settings from GyroAim.ini"
                );
            }
            repaint();
        } else {
            set_open(!is_open());
        }
    }

    // Controller: RB + D-pad down toggles; D-pad / A / B / Y drive the menu.
    let buttons = if game.is_some() { input::poll() } else { 0 };
    let combo = !binding_picker_open() && settings.controller_menu && buttons & input::MENU_COMBO == input::MENU_COMBO;
    let (pressed, repeated, quiet) = with_ui(|ui| {
        let (pressed, repeated) = ui.repeater.update(buttons, now);
        if combo && !ui.prev_combo {
            ui.pad_quiet = true;
        }
        ui.prev_combo = combo;
        let quiet = ui.pad_quiet;
        if ui.pad_quiet && buttons & !input::RB == 0 {
            ui.pad_quiet = false;
        }
        (pressed, repeated, quiet)
    })
    .unwrap_or_default();
    if binding_picker_open() && panel::picker_capturing() {
        if panel::poll_picker_capture(now, game.is_some()) { repaint(); }
        with_ui(|ui| ui.pad_quiet = true);
    } else if panel::capturing() {
        // The next press picks an input, so it must not steer the menu.
        let ended = panel::poll_capture(game.is_some(), now);
        with_ui(|ui| ui.pad_quiet = true);
        if ended {
            repaint();
        }
    } else if combo && pressed & input::MENU_COMBO != 0 {
        set_open(!is_open());
    } else if is_open() && !quiet && !combo && !panel::in_pages() && pressed & (input::LB | input::RB) != 0 {
        panel::cycle_tab(if pressed & input::LB != 0 { -1 } else { 1 });
        repaint();
    } else if is_open() && !quiet && buttons & input::RB == 0 {
        let nav = pressed | repeated;
        if binding_picker_open() && nav != 0 {
            PICKER_KEYBOARD.store(false, Ordering::Release);
            panel::update_picker_layout();
        }
        if nav & input::UP != 0 {
            move_selection(-1);
        }
        if nav & input::DOWN != 0 {
            move_selection(1);
        }
        if nav & input::LEFT != 0 {
            act(Act::Left);
        }
        if nav & input::RIGHT != 0 {
            act(Act::Right);
        }
        if pressed & input::A != 0 {
            act(Act::Go);
        }
        if pressed & input::B != 0 {
            back();
        }
        if pressed & input::Y != 0 && !panel::in_pages() {
            update::open_release_page();
        }
    }

    // Pick up a queued notice.
    let queued_notice = NOTICE.lock().unwrap_or_else(PoisonError::into_inner).take();
    let mut notice_changed = queued_notice.is_some();
    if let Some(text) = queued_notice {
        with_ui(|ui| {
            ui.notice = Some((text, None));
            ui.notice_paused = None;
        });
    }
    let showing_response_notice = with_ui(|ui| {
        let Some((_, since)) = ui.response_notice else { return false };
        if now.saturating_duration_since(since) < RESPONSE_NOTICE_FOR {
            return true;
        }
        ui.response_notice = None;
        false
    }).unwrap_or(false);
    let showing_notice = game.is_some() && with_ui(|ui| {
        let Some((notice, shown)) = &mut ui.notice else { return false };
        if notice.update && showing_response_notice {
            ui.notice_paused.get_or_insert(now);
            return false;
        }
        if let Some(paused) = ui.notice_paused.take() && let Some(since) = shown {
            *since += now.saturating_duration_since(paused);
        }
        let since = shown.get_or_insert(now);
        if now.saturating_duration_since(*since) < NOTICE_FOR {
            return true;
        }
        ui.notice = None;
        notice_changed = true;
        false
    }).unwrap_or(false);

    let mode = if game.is_none() {
        Mode::Hidden
    } else if is_open() {
        if let Some(count) = panel::picker_row_count() {
            Mode::Picker(count)
        } else if panel::in_pages() {
            Mode::Remap
        } else {
            Mode::Menu
        }
    } else if showing_notice {
        Mode::Notice
    } else if showing_response_notice {
        Mode::ResponseNotice
    } else {
        Mode::Hidden
    };
    let shortcut_active = cfg!(feature = "vise") && game.is_some() && settings.response_hotkey().is_some();
    apply_mode(mode, game, shortcut_active);

    // Keep the hook / pad status line live.
    let status_due = mode.is_menu()
        && with_ui(|ui| {
            let due = now.saturating_duration_since(ui.last_status) >= STATUS_REFRESH;
            if due {
                ui.last_status = now;
            }
            due
        })
        .unwrap_or(false);
    if status_due {
        panel::refresh_pages();
    }
    let settings_changed = mode == Mode::Menu && with_ui(|ui| {
        let revision = config::revision();
        std::mem::replace(&mut ui.settings_revision, revision) != revision
    }).unwrap_or(false);
    if status_due || settings_changed || notice_changed {
        repaint();
    }
}

fn apply_mode(mode: Mode, game: Option<HWND>, shortcut_active: bool) {
    with_ui(|ui| {
        if let Some(g) = game {
            ui.game = g;
        }
        let target = match (mode, game_client_rect(ui.game)) {
            (Mode::Hidden, _) | (_, None) => None,
            (mode, Some(client)) => Some((client, mode)),
        };
        let next_mode = target.map_or(Mode::Hidden, |(_, m)| m);
        if !next_mode.is_menu() {
            HELD_KEY.store(0, Ordering::Release);
        }
        #[cfg(feature = "vise")]
        let shortcut_active = shortcut_active || RESPONSE_KEY_HELD.load(Ordering::Acquire) != 0;
        update_kbd_hook(ui, next_mode.is_menu() || shortcut_active);
        if target.map(|(r, m)| (rect_key(r), m)) == ui.placed.map(|(r, m)| (rect_key(r), m)) {
            return;
        }
        ui.placed = target;
        ui.mode = next_mode;
        let Some((client, mode)) = target else {
            unsafe { ShowWindow(ui.hwnd, SW_HIDE) };
            return;
        };
        let game_h = (client.bottom - client.top).max(1);
        ui.scale = (game_h as f32 / 1080.0).clamp(1.0, 2.5);
        let s = |v: i32| (v as f32 * ui.scale).round() as i32;
        let (w, h, x, y) = match mode {
            Mode::Notice => {
                let (w, h) = (s(NOTICE_W), s(NOTICE_H));
                (w, h, client.left + (client.right - client.left - w) / 2, client.top + s(NOTICE_TOP))
            }
            Mode::ResponseNotice => {
                let (w, h) = (s(RESPONSE_NOTICE_W), s(RESPONSE_NOTICE_H));
                let x = (client.right - s(RESPONSE_NOTICE_INSET) - w).max(client.left);
                let y = client.top + (game_h * 43 / 100 - h / 2).max(0);
                (w, h, x, y)
            }
            _ => {
                let w = s(mode.widths().0);
                let h = s(mode.footer_top() + FOOTER_H);
                (
                    w,
                    h,
                    client.left + (client.right - client.left - w) / 2,
                    client.top + ((client.bottom - client.top - h) / 2).max(0),
                )
            }
        };
        unsafe {
            SetWindowPos(ui.hwnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            ShowWindow(ui.hwnd, SW_SHOWNOACTIVATE);
            InvalidateRect(ui.hwnd, std::ptr::null(), 0);
        }
    });
}

fn rect_key(r: RECT) -> (i32, i32, i32, i32) {
    (r.left, r.top, r.right, r.bottom)
}

/// The game's client area in screen coordinates.
fn game_client_rect(game: HWND) -> Option<RECT> {
    unsafe {
        if game.is_null() || IsWindow(game) == 0 {
            return None;
        }
        let mut rc: RECT = std::mem::zeroed();
        if GetClientRect(game, &mut rc) == 0 || rc.right <= 0 || rc.bottom <= 0 {
            return None;
        }
        let mut origin = POINT { x: 0, y: 0 };
        ClientToScreen(game, &mut origin);
        Some(RECT {
            left: origin.x,
            top: origin.y,
            right: origin.x + rc.right,
            bottom: origin.y + rc.bottom,
        })
    }
}

/// Keeps the keyboard hook active while the menu or the focused game's shortcut needs it.
fn update_kbd_hook(ui: &mut Ui, want: bool) {
    unsafe {
        if want && ui.hook.is_null() {
            // The hook is gone before the key that closed the menu is let go.
            HELD_KEY.store(0, Ordering::Release);
            ui.hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kbd_hook), GetModuleHandleW(std::ptr::null()), 0);
        } else if !want && !ui.hook.is_null() {
            UnhookWindowsHookEx(ui.hook);
            ui.hook = std::ptr::null_mut();
        }
    }
}

const NAV_KEYS: [u16; 10] = [VK_UP, VK_DOWN, VK_LEFT, VK_RIGHT, VK_RETURN, VK_SPACE, VK_ESCAPE, VK_TAB, b'R' as u16, b'U' as u16];

/// The navigation key held down right now, to tell a press from its auto-repeat.
static HELD_KEY: AtomicU32 = AtomicU32::new(0);

#[cfg(feature = "vise")]
static RESPONSE_KEY_HELD: AtomicU32 = AtomicU32::new(0);

#[cfg(feature = "vise")]
fn toggle_vehicle_response() {
    let before = config::current();
    let after = config::update_and_save(before, config::Settings {
        adaptive_vehicle_response: !before.adaptive_vehicle_response,
        ..before
    });
    let enabled = after.adaptive_vehicle_response;
    tracing::info!(enabled, overlay_open = is_open(), "GyroAim automatic vehicle response toggled");
    with_ui(|ui| ui.response_notice = Some((response_status(after), Instant::now())));
    post(WM_APP_REFRESH, 0);
    repaint();
}

#[cfg(feature = "vise")]
fn response_status(settings: config::Settings) -> &'static str {
    if !settings.adaptive_vehicle_response {
        "Off"
    } else if settings.vehicle_response_strength == 0.0 {
        "On · 0% strength · Inactive"
    } else {
        "On"
    }
}

#[cfg(all(test, feature = "vise"))]
#[test]
fn response_notice_distinguishes_zero_strength_from_off() {
    let mut settings = config::Settings::default();
    assert_eq!(response_status(settings), "On");
    settings.vehicle_response_strength = 0.0;
    assert_eq!(response_status(settings), "On · 0% strength · Inactive");
    settings.adaptive_vehicle_response = false;
    assert_eq!(response_status(settings), "Off");
}

#[cfg(feature = "vise")]
fn response_key_event(ours: HWND, vk: u32, down: bool) -> bool {
    let held = RESPONSE_KEY_HELD.load(Ordering::Acquire);
    if held == vk {
        if !down {
            RESPONSE_KEY_HELD.store(0, Ordering::Release);
        }
        return true;
    }
    if !down || held != 0 || !matches!(vk, 0x23 | 0x24 | 0x70..=0x7B)
        || config::current().response_hotkey() != Some(vk)
        || game_foreground(ours).is_none() || panel::in_pages()
        || [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN].into_iter().map(u32::from).any(key_down)
    {
        return false;
    }
    RESPONSE_KEY_HELD.store(vk, Ordering::Release);
    post(WM_APP_RESPONSE_TOGGLE, vk as usize);
    true
}

unsafe extern "system" fn kbd_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if code == HC_ACTION as i32 && lparam != 0 {
            let info = &*(lparam as *const KBDLLHOOKSTRUCT);
            let vk = info.vkCode as u16;
            let ours = MENU_HWND.load(Ordering::Acquire) as HWND;
            let down = matches!(wparam as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            #[cfg(feature = "vise")]
            if response_key_event(ours, info.vkCode, down) {
                return 1;
            }
            if !is_open() {
                return CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam);
            }
            if binding_picker_open() && vk != VK_ESCAPE && game_foreground(ours).is_some()
                && panel::picker_capturing_keyboard()
            {
                if down {
                    if HELD_KEY.swap(info.vkCode, Ordering::AcqRel) != info.vkCode
                        && let Some(key) = remap::bindings::key_from_event(info.scanCode as u16, info.flags & LLKHF_EXTENDED != 0, info.vkCode)
                    {
                        post(WM_APP_BINDING_KEY, key);
                    }
                } else {
                    HELD_KEY.store(0, Ordering::Release);
                }
                return 1;
            }
            let nav = NAV_KEYS.contains(&vk) || (binding_picker_open() && matches!(vk, VK_PRIOR | VK_NEXT));
            if nav && game_foreground(ours).is_some() {
                if down {
                    let repeat = HELD_KEY.swap(info.vkCode, Ordering::AcqRel) == info.vkCode;
                    // Holding an arrow repeats; holding Enter must not press through several pages.
                    if !repeat || matches!(vk, VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT) {
                        post(WM_APP_KEY, usize::from(vk));
                    }
                } else {
                    HELD_KEY.store(0, Ordering::Release);
                }
                return 1; // keep it from the game
            }
        }
        CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
    }
}

fn on_key(vk: u16) {
    if panel::capturing() && vk != VK_ESCAPE {
        return;
    }
    if binding_picker_open() {
        PICKER_KEYBOARD.store(true, Ordering::Release);
        if panel::picker_capturing() {
            if vk == VK_ESCAPE { back(); }
            return;
        }
        if matches!(vk, VK_PRIOR | VK_NEXT) {
            move_selection(if vk == VK_PRIOR { -(ITEM_COUNT as i32) } else { ITEM_COUNT as i32 });
            return;
        }
        if matches!(vk, v if v == u16::from(b'R') || v == u16::from(b'U')) { return; }
    }
    match vk {
        VK_ESCAPE => back(),
        VK_UP => move_selection(-1),
        VK_DOWN => move_selection(1),
        VK_LEFT => act(Act::Left),
        VK_RIGHT => act(Act::Right),
        VK_TAB => {
            panel::cycle_tab(if key_down(u32::from(VK_SHIFT)) { -1 } else { 1 });
            repaint();
        }
        VK_RETURN | VK_SPACE => act(Act::Go),
        v if v == u16::from(b'R') => {
            if panel::in_pages() {
                panel::refresh_pages();
            } else {
                let _ = config::reload_from_disk();
            }
            repaint();
        }
        v if v == u16::from(b'U') => update::open_release_page(),
        _ => {}
    }
}

fn move_selection(delta: i32) {
    panel::move_selection(delta);
    repaint();
}

/// Changes or opens the selected row.
fn act(act: Act) {
    panel::act(act);
    repaint();
}

/// B / Esc: one page back, or closes the menu.
fn back() {
    if !panel::back() {
        set_open(false);
    }
    repaint();
}

fn repaint() {
    let hwnd = MENU_HWND.load(Ordering::Acquire);
    if hwnd != 0 {
        unsafe { InvalidateRect(hwnd as HWND, std::ptr::null(), 0) };
    }
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

struct Painter {
    hdc: HDC,
    scale: f32,
}

impl Painter {
    fn s(&self, v: i32) -> i32 {
        (v as f32 * self.scale).round() as i32
    }

    unsafe fn fill(&self, rc: RECT, color: COLORREF) {
        unsafe {
            let brush = CreateSolidBrush(color);
            FillRect(self.hdc, &rc, brush);
            DeleteObject(brush);
        }
    }

    unsafe fn text(&self, s: &str, mut rc: RECT, color: COLORREF, align: u32) {
        if s.is_empty() {
            return; // DrawTextW faults on an empty Vec's pointer
        }
        unsafe {
            SetTextColor(self.hdc, color);
            let wide = to_wide(s);
            DrawTextW(
                self.hdc,
                wide.as_ptr(),
                wide.len() as i32,
                &mut rc,
                align | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
        }
    }

    unsafe fn paragraph(&self, s: &str, mut rc: RECT, color: COLORREF) {
        if s.is_empty() { return; }
        let wide = to_wide(s);
        unsafe {
            SetTextColor(self.hdc, color);
            DrawTextW(self.hdc, wide.as_ptr(), wide.len() as i32, &mut rc, DT_LEFT | DT_WORDBREAK | DT_NOPREFIX);
        }
    }

    unsafe fn font(&self, px: i32, weight: i32) -> *mut c_void {
        unsafe { CreateFontW(-self.s(px), 0, 0, 0, weight, 0, 0, 0, 0, 0, 0, 5, 0, w!("Segoe UI")) }
    }
}

fn view() -> panel::View {
    panel::view(|| format!("Hook: {}   ·   Pad: {}", crate::hook::status_label(), crate::hid::connected_summary()))
}

unsafe fn paint_menu(p: &Painter, rc: RECT, mode: Mode, notice: Option<&Notice>) {
    unsafe {
        let settings = config::current();
        let s = |v| p.s(v);
        let body = p.font(15, 500);
        let title_font = p.font(18, 600);
        let small = p.font(13, 400);

        p.fill(rc, RGB_BG);

        let view = view();

        // Header: title, version / update badge.
        p.fill(RECT { bottom: s(HEADER_H), ..rc }, RGB_HEADER);
        let header = RECT { left: s(PAD_X), top: 0, right: rc.right - s(PAD_X), bottom: s(HEADER_H) };
        let old = SelectObject(p.hdc, title_font);
        p.text(&view.title, header, RGB_ACCENT, DT_LEFT);
        SelectObject(p.hdc, small);
        match update::available() {
            _ if view.remap => {
                if view.rows.len() > ITEM_COUNT {
                    p.text(&format!("{} / {}", view.sel + 1, view.rows.len()), header, RGB_DIM, DT_RIGHT);
                }
            }
            Some(tag) => p.text(&format!("Update {tag} out  ·  U / Y"), header, RGB_GOOD, DT_RIGHT),
            None => p.text(&format!("v{}", update::CURRENT), header, RGB_DIM, DT_RIGHT),
        }

        // Status line.
        let status = RECT { top: s(HEADER_H), bottom: s(HEADER_H + STATUS_H), ..rc };
        p.fill(status, RGB_ROW_ALT);
        let notice = notice.filter(|n| !n.update && !view.remap);
        p.text(
            notice.map_or(view.status.as_str(), |n| n.text.as_str()),
            RECT { left: s(PAD_X), right: rc.right - s(PAD_X), ..status },
            if notice.is_some() { RGB_ACCENT } else if view.warn { RGB_WARN } else { RGB_DIM },
            DT_LEFT,
        );

        if let Some(selected) = view.tab {
            let count = panel::tab_count() as i32;
            for index in 0..count {
                let tab = RECT {
                    left: rc.right * index / count, right: rc.right * (index + 1) / count,
                    top: s(HEADER_H + STATUS_H), bottom: s(mode.list_top()),
                };
                let active = index as usize == selected;
                p.fill(tab, if active { RGB_SEL } else { RGB_HEADER });
                p.text(panel::tab_label(index as usize), tab, if active { RGB_ACCENT } else { RGB_DIM }, DT_CENTER);
            }
        }

        // Rows.
        SelectObject(p.hdc, body);
        let list_top = s(mode.list_top());
        let value_w = if view.remap { REMAP_VALUE_W } else { VALUE_W };
        for (line, (i, item)) in view.rows.iter().enumerate().skip(view.top).take(mode.visible_rows()).enumerate() {
            let top = list_top + p.s(line as i32 * ROW_H);
            let bottom = list_top + p.s((line as i32 + 1) * ROW_H);
            let row = RECT { left: 0, top, right: rc.right, bottom };
            if item.kind == Kind::Heading {
                p.fill(row, RGB_HEADER);
                SelectObject(p.hdc, small);
                p.text(&item.label, RECT { left: s(PAD_X), right: rc.right - s(PAD_X), ..row }, RGB_ACCENT, DT_LEFT);
                SelectObject(p.hdc, body);
                continue;
            }
            let selected = i == view.sel;
            if selected {
                p.fill(row, RGB_SEL);
                p.fill(RECT { right: s(4), ..row }, RGB_ACCENT);
            } else if i % 2 == 1 {
                p.fill(row, RGB_ROW_ALT);
            }
            let color = match (item.kind, selected) {
                (Kind::Danger, _) => RGB_WARN,
                (Kind::Disabled, _) => RGB_DIM,
                (_, true) => RGB_ACCENT,
                _ => RGB_TEXT,
            };
            p.text(&item.label, RECT { left: s(PAD_X), right: rc.right - s(value_w), ..row }, color, DT_LEFT);
            let value = match item.kind {
                Kind::Link => format!("{}  ›", item.value),
                Kind::Value if selected => format!("‹  {}  ›", item.value),
                _ => item.value.clone(),
            };
            p.text(&value, RECT { left: rc.right - s(value_w), right: rc.right - s(PAD_X), ..row }, RGB_TEXT, DT_RIGHT);
        }

        // Footer: keyboard and controller hints.
        let footer_top = p.s(mode.footer_top());
        if view.tab.is_some() {
            let help = RECT { top: footer_top - s(HELP_H), bottom: footer_top, ..rc };
            SelectObject(p.hdc, small);
            p.fill(help, RGB_ROW_ALT);
            p.paragraph(&view.help, RECT { left: s(PAD_X), top: help.top + s(6), right: rc.right - s(PAD_X), ..help }, RGB_DIM);
        }
        p.fill(RECT { top: footer_top, ..rc }, RGB_HEADER);
        SelectObject(p.hdc, small);
        let key = config::format_vk(settings.menu_hotkey());
        let half = (rc.bottom - footer_top) / 2;
        let line = |n: i32| RECT {
            left: s(PAD_X),
            right: rc.right - s(PAD_X),
            top: footer_top + n * half,
            bottom: footer_top + (n + 1) * half,
        };
        let (keys, pad) = if binding_picker_open() {
            let pad = match input::layout() {
                layout if layout.playstation() => "D-pad move   Cross select   Circle back",
                remap::bindings::Layout::Nintendo => "D-pad move   B select   A back",
                _ => "D-pad move   A select   B back",
            };
            let keys = if view.rows.len() > ITEM_COUNT {
                "↑↓ move   PgUp / PgDn jump   Enter select   Esc back"
            } else {
                "↑↓ move   Enter select   Esc back"
            };
            if PICKER_KEYBOARD.load(Ordering::Acquire) { (keys.into(), pad) } else { (pad.into(), keys) }
        } else if view.remap {
            (
                format!("Keys   ↑↓ select   ←→ change / clear   Enter open   Esc back   {key} close"),
                "Pad    D-pad select / change   A open / change   B back   RB + ↓ close",
            )
        } else {
            (
                format!("Tab / Shift+Tab tabs   ↑↓ select   ←→ change   Enter open   Esc / {key} close"),
                "LB / RB tabs   D-pad select / change   A open   B close   RB + ↓ toggle",
            )
        };
        p.text(&keys, line(0), RGB_DIM, DT_LEFT);
        p.text(pad, line(1), RGB_DIM, DT_LEFT);

        SelectObject(p.hdc, old);
        DeleteObject(body);
        DeleteObject(title_font);
        DeleteObject(small);
    }
}

unsafe fn paint_notice(p: &Painter, rc: RECT, notice: Option<&Notice>) {
    unsafe {
        let title_font = p.font(16, 600);
        let small = p.font(13, 400);
        p.fill(rc, RGB_HEADER);
        p.fill(RECT { right: p.s(5), ..rc }, RGB_GOOD);
        let mid = (rc.top + rc.bottom) / 2;
        let inner = RECT { left: p.s(PAD_X), right: rc.right - p.s(PAD_X), ..rc };
        let old = SelectObject(p.hdc, title_font);
        if let Some(notice) = notice {
            let bottom = if notice.update { mid } else { rc.bottom - p.s(6) };
            p.text(&notice.text, RECT { top: rc.top + p.s(6), bottom, ..inner }, RGB_GOOD, DT_LEFT);
            if notice.update {
                SelectObject(p.hdc, small);
                let key = config::format_vk(config::current().menu_hotkey());
                p.text(
                    &format!("Open GyroAim with {key} or RB + D-pad down, then press U / Y for the download page"),
                    RECT { top: mid, bottom: rc.bottom - p.s(6), ..inner },
                    RGB_DIM,
                    DT_LEFT,
                );
            }
        }
        SelectObject(p.hdc, old);
        DeleteObject(title_font);
        DeleteObject(small);
    }
}

unsafe fn paint_response_notice(p: &Painter, rc: RECT, status: &str) {
    unsafe {
        p.fill(rc, RGB_HEADER);
        let inner = RECT { left: p.s(12), right: rc.right - p.s(12), ..rc };
        let title = p.font(13, 400);
        let body = p.font(14, 600);
        let old = SelectObject(p.hdc, title);
        p.text("Automatic Vehicle Response", RECT { top: p.s(6), bottom: p.s(23), ..inner }, RGB_DIM, DT_LEFT);
        SelectObject(p.hdc, body);
        p.text(status, RECT { top: p.s(23), bottom: p.s(42), ..inner }, RGB_TEXT, DT_LEFT);
        SelectObject(p.hdc, old);
        DeleteObject(body);
        DeleteObject(title);
    }
}

unsafe fn paint(hwnd: HWND) {
    unsafe {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let screen = BeginPaint(hwnd, &mut ps);
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        // Draw off-screen first so live status refreshes never flicker.
        let hdc = CreateCompatibleDC(screen);
        let bmp = CreateCompatibleBitmap(screen, rc.right.max(1), rc.bottom.max(1));
        let old_bmp = SelectObject(hdc, bmp);
        SetBkMode(hdc, TRANSPARENT as i32);

        let (mode, scale, notice, response_status) = with_ui(|ui| {
            (ui.mode, ui.scale, ui.notice.as_ref().map(|n| n.0.clone()), ui.response_notice.map(|notice| notice.0))
        }).unwrap_or((Mode::Hidden, 1.0, None, None));
        let p = Painter { hdc, scale };
        match mode {
            Mode::Menu | Mode::Remap | Mode::Picker(_) => paint_menu(&p, rc, mode, notice.as_ref()),
            Mode::Notice => paint_notice(&p, rc, notice.as_ref()),
            Mode::ResponseNotice => paint_response_notice(&p, rc, response_status.unwrap_or_default()),
            Mode::Hidden => p.fill(rc, RGB_BG),
        }
        let border = CreateSolidBrush(RGB_BORDER);
        FrameRect(hdc, &rc, border);
        DeleteObject(border);

        BitBlt(screen, 0, 0, rc.right, rc.bottom, hdc, 0, 0, SRCCOPY);
        SelectObject(hdc, old_bmp);
        DeleteObject(bmp);
        DeleteDC(hdc);
        EndPaint(hwnd, &ps);
    }
}

fn on_click(x: i32, y: i32) {
    let Some((scale, mode)) = with_ui(|ui| (ui.scale, ui.mode)) else {
        return;
    };
    if !mode.is_menu() || panel::capturing() {
        return;
    }
    if binding_picker_open() { PICKER_KEYBOARD.store(true, Ordering::Release); }
    let s = |v: i32| (v as f32 * scale).round() as i32;
    let list_top = s(mode.list_top());
    let list_bottom = s(mode.list_top() + mode.visible_rows() as i32 * ROW_H);
    if mode == Mode::Menu && y >= s(HEADER_H + STATUS_H) && y < list_top && x >= 0 && x < s(WIN_W) {
        panel::choose_tab(x as usize * panel::tab_count() / s(WIN_W) as usize);
        repaint();
        return;
    }
    if y < list_top || y >= list_bottom {
        return;
    }
    let view = view();
    let idx = view.top + (((y - list_top) as f32 / (ROW_H as f32 * scale)) as usize).min(ITEM_COUNT - 1);
    let Some(kind) = view.rows.get(idx).map(|r| r.kind) else {
        return;
    };
    if kind == Kind::Heading { return; }
    panel::select(idx);
    let (width, value_w) = mode.widths();
    if kind != Kind::Value {
        act(Act::Go);
    } else if view.sel == idx || x >= s(width) - s(value_w) {
        // Left half of the value column steps down, right half steps up.
        act(if x < s(width) - s(value_w) / 2 { Act::Left } else { Act::Right });
    }
    repaint();
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            unsafe { paint(hwnd) };
            0
        }
        WM_ERASEBKGND => 1,
        WM_TIMER | WM_APP_REFRESH => {
            tick();
            0
        }
        WM_APP_KEY => {
            on_key(wparam as u16);
            0
        }
        WM_APP_TOGGLE => {
            if !binding_picker_open() { set_open(!is_open()); }
            tick();
            0
        }
        WM_APP_CLOSE_PICKER => {
            if binding_picker_open() { set_open(false); }
            repaint();
            0
        }
        WM_APP_BINDING_KEY => {
            if binding_picker_open() {
                PICKER_KEYBOARD.store(true, Ordering::Release);
                panel::capture_picker_key(wparam);
                repaint();
            }
            0
        }
        #[cfg(feature = "vise")]
        WM_APP_RESPONSE_TOGGLE => {
            if config::current().response_hotkey() == Some(wparam as u32) && game_foreground(hwnd).is_some() && !panel::in_pages() {
                toggle_vehicle_response();
            }
            0
        }
        #[cfg(feature = "vise")]
        WM_APP_RESPONSE_PAD => {
            if wparam != 0 && config::current().response_toggle_pad as usize == wparam
                && game_foreground(hwnd).is_some() && crate::steering::is_live()
                && !is_open() && !binding_picker_open()
            {
                toggle_vehicle_response();
            }
            0
        }
        // Clicking the overlay must never pull focus away from the game.
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_LBUTTONDOWN => {
            let x = (lparam & 0xffff) as i16 as i32;
            let y = ((lparam >> 16) & 0xffff) as i16 as i32;
            on_click(x, y);
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam >> 16) & 0xffff) as i16;
            if is_open() {
                if !panel::in_pages() {
                    act(if delta > 0 { Act::Right } else { Act::Left });
                } else if !panel::capturing() {
                    if binding_picker_open() { PICKER_KEYBOARD.store(true, Ordering::Release); }
                    move_selection(if delta > 0 { -1 } else { 1 });
                }
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
