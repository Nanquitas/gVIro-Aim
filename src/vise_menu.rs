// SPDX-License-Identifier: GPL-3.0-or-later
//! A native Settings page reached from the Pause menu's VISE Plugins list.

use std::ffi::{CStr, c_char, c_void};
use std::mem::{offset_of, size_of};
use std::ptr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::core::w;

use crate::config::{self, ActivationMode, DrivingMode, GyroSpace, Settings, SteeringMode, SteeringProfile, TouchGate};
use crate::menu;
use crate::steering_capture;

use super::steering_guide;
use super::{Handle, Host, OK, View};

type Id = u32;
type Context = usize;
type Create = extern "C" fn(Context, *const c_char, *mut Id) -> i32;
type AddGroup = extern "C" fn(Context, Id, *const c_char, *mut Id) -> i32;
type PageCall = extern "C" fn(Context, Id) -> i32;
type SetPageActive = unsafe extern "C" fn(*mut c_void, Handle, i32) -> i32;

#[repr(C)]
struct PauseHost {
    base: Host,
    // target_image; three event functions; three script functions.
    earlier: [usize; 7],
    register_hud: Option<steering_guide::Register>,
    unregister_hud_and_keys: [usize; 3],
    register: Option<unsafe extern "C" fn(*mut c_void, *const Entry, *mut Handle) -> i32>,
    unregister: usize,
    set_active: Option<SetPageActive>,
}

#[repr(C)]
struct Entry {
    size: u32,
    flags: u32,
    label: View,
    select: extern "C" fn(*mut c_void, Handle) -> i32,
    command: Option<extern "C" fn(*mut c_void, Handle, *const c_void) -> i32>,
    user: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct GameUi {
    size: u32,
    version: u32,
    available: u32,
    reserved: u32,
    ctx: Context,
    // The Settings Pages block starts at 792 (VISE core's game_ui.hpp).
    earlier: [usize; 96],
    create: Option<Create>,
    destroy: Option<PageCall>,
    add_tab: Option<AddGroup>,
    add_section: Option<AddGroup>,
    add_row: Option<extern "C" fn(Context, Id, *const RowDesc, *mut Id) -> i32>,
    set_int: Option<extern "C" fn(Context, Id, i32) -> i32>,
    set_float: Option<extern "C" fn(Context, Id, f32) -> i32>,
    set_range: usize,
    poll_row: Option<extern "C" fn(Context, Id, *mut i32, *mut f32, *mut i32) -> i32>,
    open: Option<PageCall>,
    is_open: Option<extern "C" fn(Context, Id, *mut i32) -> i32>,
    set_help: usize,
    focused_row: Option<extern "C" fn(Context, Id, *mut Id) -> i32>,
}

const _: () = assert!(size_of::<Entry>() == 48);
const _: () = assert!(offset_of!(PauseHost, register_hud) == 152);
const _: () = assert!(offset_of!(PauseHost, register) == 184);
const _: () = assert!(offset_of!(GameUi, create) == 792 && offset_of!(GameUi, set_help) == 880);
const _: () = assert!(offset_of!(GameUi, focused_row) == 888 && size_of::<GameUi>() == 896);

#[repr(C)]
struct RowDesc {
    size: u32,
    kind: u32,
    label: *const c_char,
    help: *const c_char,
    int_value: i32,
    int_min: i32,
    int_max: i32,
    int_step: i32,
    int_default: i32,
    float_value: f32,
    float_min: f32,
    float_max: f32,
    float_step: f32,
    float_default: f32,
    options: *const *const c_char,
    option_count: u32,
    flags: u32,
}

#[derive(Clone, Copy)]
enum Value {
    Bool(fn(Settings) -> bool, fn(&mut Settings, bool)),
    Float(fn(Settings) -> f32, fn(&mut Settings, f32), f32, f32, f32),
    List(fn(Settings) -> i32, fn(&mut Settings, i32), &'static [&'static CStr]),
    RestoreSteeringProfile,
    RecordSteering,
    SaveSteeringCapture,
    OpenRemapping,
}

type Row = (&'static CStr, Value);
type Tab = (&'static CStr, &'static CStr, &'static [Row]);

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

static TABS: &[Tab] = &[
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
        (c"Restore Selected Profile", Value::RestoreSteeringProfile),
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
    (c"Plane", c"Gyro Flight Controls", &[
        (c"Gyro Flight", switch!(plane.enabled)),
        (c"Roll Sensitivity", slider!(plane.roll_sensitivity, 0.2, 5.0, 0.1)),
        (c"Pitch Sensitivity", slider!(plane.pitch_sensitivity, 0.2, 5.0, 0.1)),
        (c"Flight Deadzone (degrees)", slider!(plane.deadzone_deg, 0.0, 15.0, 0.5)),
        (c"Full Roll Input (degrees)", slider!(plane.roll_lock_deg, 10.0, 90.0, 1.0)),
        (c"Full Pitch Input (degrees)", slider!(plane.pitch_lock_deg, 10.0, 90.0, 1.0)),
        (c"Invert Roll", switch!(plane.invert_roll)),
        (c"Invert Pitch", switch!(plane.invert_pitch)),
        (c"Touchpad Gate", touch_gate!(plane.touch_gate)),
    ]),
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
];

fn row_help(label: &CStr) -> &'static CStr {
    match label.to_bytes() {
        b"Gyro Steering" => c"Use motion to steer from the driver's seat. If the car pulls to one side, use Steering Touchpad Gate to pause gyro and set a new center.",
        b"Steering Mode" => c"Wheel (A): turn the controller like a wheel. Side Tilt (B): lower one grip and raise the other. Auto (Grip): use B flat or triggers-down, then blend to A as you raise the controller.",
        b"Steering Touchpad Gate" => c"Off leaves steering active while you touch the pad. Enable Pause on Touch to pause gyro, hold the controller straight and release to recenter. The left stick still works. A quick two-finger tap resets center in any gate mode.",
        b"Steering Profile" => c"Balanced is a starting point. Responsive turns quicker. Comfort softens small corrections. Custom starts with your existing settings. Each profile saves its own tuning.",
        b"Restore Selected Profile" => c"Restore the selected preset's sliders. Custom goes back to factory values. Other profiles and shared controls keep their settings.",
        b"Steering Sensitivity" => c"Scales how much steering the same tilt gives you. Start at 1.0. Raise it for quicker turns and lower it for finer control.",
        b"Steering Deadzone (degrees)" => c"Controller tilt ignored around center. Raise it if the car wanders with steady hands. Lower it if fine corrections are hard to make. Try 1.5 to 2 degrees.",
        b"Steering Lock (degrees)" => c"Controller tilt needed for full steering at sensitivity 1.0. A larger angle makes steering less abrupt. Try 45 degrees.",
        b"Invert Steering" => c"Reverse the direction of gyro steering. The left stick keeps its usual direction.",
        b"Steering Response Curve" => c"Higher values soften small movements around center while keeping full steering at the end. Try 0.55 for precise corrections.",
        b"Steering Smoothing (ms)" => c"Time in milliseconds used to smooth gyro steering. Higher values reduce jitters and add lag. Zero disables smoothing. Try 20 ms.",
        b"High-Speed Center Softening (%)" => c"Reduces small gyro corrections by up to this percentage. It starts at 25 km/h, reaches the setting at 100 km/h and stays there at any higher speed. Try 25%.",
        b"Touchpad Gate" => c"Off ignores touch. Enable on Touch uses gyro while your finger rests on the pad. Pause on Touch temporarily releases gyro while you touch it.",
        b"Record Steering Inputs" => c"Keep up to the last 10 minutes of controller motion and steering data while driving a car. Turn this off to pause and keep the data in memory.",
        b"Save Steering Capture" => c"Stop recording and export the buffer as CSV in mods/GyroAim-captures. Use this after a steering issue and before closing the game.",
        b"Gyro Flight" => c"Tilt the controller to roll and pitch from the pilot seat of a fixed-wing plane. Your grip on entry sets the neutral position.",
        b"Roll Sensitivity" => c"Higher values make the wings bank more for the same sideways tilt.",
        b"Pitch Sensitivity" => c"Higher values move the nose more when you raise or lower the trigger edge.",
        b"Flight Deadzone (degrees)" => c"Ignore small movements around the neutral grip on both flight axes. Increase it if the plane responds to hand tremor.",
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

struct Route {
    ctx: usize,
    entry: Handle,
    set_active: SetPageActive,
}

impl Route {
    fn set_active(&self, active: bool) -> bool {
        // VISE owns the context and removes the entry before plugin shutdown.
        unsafe { (self.set_active)(self.ctx as *mut c_void, self.entry, i32::from(active)) == OK }
    }
}

struct Page {
    api: GameUi,
    id: Id,
    rows: Vec<(Id, Value)>,
    steering_mode_row: Option<Id>,
    requested: Option<Instant>,
    was_open: bool,
    route: Option<Route>,
    picker_active: bool,
}

static PAGE: Mutex<Option<Page>> = Mutex::new(None);
static NEXT_REGISTER: Mutex<Option<Instant>> = Mutex::new(None);

pub(super) fn shutdown() {
    // VISE releases its tables on shutdown. Stop the window timer from calling into them.
    *PAGE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    steering_guide::show(None);

    steering_capture::set_recording(false);
    menu::close_binding_picker();
}

fn game_ui() -> Option<GameUi> {
    // SAFETY: VISE owns the core module for the lifetime of this plugin.
    let get = unsafe {
        let core = GetModuleHandleW(w!("vise_core.dll"));
        if core.is_null() { return None }
        let proc = GetProcAddress(core, c"vise_core_get_gameui_api".as_ptr().cast())?;
        std::mem::transmute::<_, unsafe extern "C" fn(*mut c_void, u32) -> i32>(proc)
    };
    // Zero is valid for this ABI prefix (integers and nullable function pointers).
    let mut api: GameUi = unsafe { std::mem::zeroed() };
    // SAFETY: the export copies at most the supplied number of bytes.
    if unsafe { get(ptr::from_mut(&mut api).cast(), size_of::<GameUi>() as u32) } == 0
        || api.available == 0 || (api.size as usize) < offset_of!(GameUi, set_help)
    {
        return None;
    }
    if (api.size as usize) < size_of::<GameUi>() {
        api.focused_row = None;
    }
    Some(api)
}

pub(super) fn register(host: &Host) {
    if !config::current().native_menu || host.minor < 5 || (host.size as usize) < size_of::<PauseHost>() {
        return;
    }
    let mut next = NEXT_REGISTER.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    if next.is_some_and(|at| now < at) || PAGE.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
        return;
    }
    *next = Some(now + Duration::from_secs(2));
    // SAFETY: Host is the first field of the size-checked VISE table.
    let pause_host = unsafe { &*ptr::from_ref(host).cast::<PauseHost>() };
    let Some(register) = pause_host.register else { return };
    let Some(mut page) = game_ui().and_then(Page::create) else { return };
    let entry = Entry {
        size: size_of::<Entry>() as u32,
        flags: 0,
        label: View::new("gVIro Aim"),
        select: on_select,
        command: Some(on_command),
        user: ptr::null_mut(),
    };
    let mut id = Handle::default();
    // SAFETY: entry and handle live for the call. VISE copies the descriptor.
    if unsafe { register(host.ctx, &entry, &mut id) } == OK {
        if page.api.focused_row.is_some() && let Some(register_hud) = pause_host.register_hud
            && steering_guide::prepare()
        {
            let mut handle = Handle::default();
            // SAFETY: the host owns this callback registration until plugin shutdown.
            if unsafe { register_hud(host.ctx, steering_guide::draw, ptr::null_mut(), &mut handle) } == OK {
                tracing::info!("GyroAim registered illustrated steering help");
            }
        }
        page.route = pause_host.set_active.map(|set_active| Route { ctx: host.ctx as usize, entry: id, set_active });
        *PAGE.lock().unwrap_or_else(|e| e.into_inner()) = Some(page);
        tracing::info!("GyroAim registered Pause > VISE Plugins > gVIro Aim");
    } else {
        page.destroy();
    }
}

extern "C" fn on_command(_user: *mut c_void, _entry: Handle, _command: *const c_void) -> i32 {
    i32::from(menu::binding_picker_open())
}

extern "C" fn on_select(_user: *mut c_void, _entry: Handle) -> i32 {
    std::panic::catch_unwind(|| {
        let mut state = PAGE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(page) = state.as_mut() else { return 0 };
        if !config::current().native_menu { return 0 }
        page.sync(config::current());
        let (api, id) = (page.api, page.id);
        page.requested = Some(Instant::now());
        page.was_open = false;
        drop(state);
        if api.open.is_some_and(|open| open(api.ctx, id) == OK) {
            tracing::info!("GyroAim requested the native Settings page from Pause");
        } else {
            menu::hint("gVIro Aim could not open the native Settings page");
        }
        1
    }).unwrap_or(1)
}

/// Called on the existing menu thread. These GameUI functions use the table's
/// synchronized backing values and run even while the game is paused.
pub(crate) fn poll() {
    let mut state = PAGE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(page) = state.as_mut() else { return };
    let Some(requested) = page.requested else { return };
    let api = page.api;
    let Some(check) = api.is_open else { return };
    let mut open = 0;
    if check(api.ctx, page.id, &mut open) != OK { return }
    if open != 0 && !page.was_open {
        page.was_open = true;
        tracing::info!("GyroAim native Settings page opened");
    }
    if page.picker_active {
        if open == 0 { menu::close_binding_picker(); }
        if menu::binding_picker_open() { return; }
        page.picker_active = false;
        if let Some(route) = &page.route { route.set_active(false); }
        // Discard any changes the underlying page received while the dialog owned input.
        for &(row, _) in &page.rows { read_row(api, row); }
        page.sync(config::current());
    }
    if !page.was_open {
        if requested.elapsed() > Duration::from_secs(3) {
            page.requested = None;
            tracing::warn!("GyroAim native Settings page did not open");
        }
        return;
    }

    let before = config::current();
    let mut after = before;
    let mut go_to_remap = false;
    let mut restore_profile = false;
    let mut recording = None;
    let mut save_capture = false;
    for (row, value) in &page.rows {
        let Some((integer, float)) = read_row(api, *row) else { continue };
        match value {
            Value::Bool(_, set) => set(&mut after, integer != 0),
            Value::Float(_, set, min, max, _) if float.is_finite() => set(&mut after, float.clamp(*min, *max)),
            Value::List(_, set, options) if (0..options.len() as i32).contains(&integer) => set(&mut after, integer),
            Value::RestoreSteeringProfile => restore_profile = true,
            Value::RecordSteering if open != 0 => recording = Some(integer != 0),
            Value::SaveSteeringCapture if open != 0 => save_capture = true,
            Value::OpenRemapping => go_to_remap = true,
            _ => {}
        }
    }
    if restore_profile {
        after.reset_steering_profile();
    }
    if open != 0 && (restore_profile || after.steering_profile != before.steering_profile) {
        page.sync(after);
    }
    if open != 0 && go_to_remap {
        page.picker_active = menu::open_binding_picker();
        if page.picker_active {
            if let Some(route) = &page.route { route.set_active(true); }
            tracing::info!("GyroAim opened the remapping dialog while native Settings stayed open");
        }
    }
    if open == 0 {
        page.requested = None;
    }
    let mut focused = 0;
    let show_guide = open != 0 && !page.picker_active
        && api.focused_row.is_some_and(|get| get(api.ctx, page.id, &mut focused) == OK
            && page.steering_mode_row == Some(focused));
    steering_guide::show(show_guide.then_some(after.steering_mode));
    drop(state);
    if after != before {
        config::update_and_save(after);
        if after.steering_mode != before.steering_mode {
            tracing::info!(mode = ?after.steering_mode, "GyroAim changed the Native steering mode");
        }
        tracing::info!("GyroAim applied changes from the native Settings page");
    }
    if let Some(enabled) = recording {
        if steering_capture::set_recording(enabled) {
            if enabled {
                tracing::info!("GyroAim started steering capture");
            }
        } else {
            menu::hint("Wait for the current capture to finish saving");
        }
    }
    if save_capture && let Err(message) = steering_capture::save() {
        menu::hint(message);
    }
    if recording.is_some() || save_capture {
        if let Some(page) = PAGE.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            page.sync_recorder();
        }
    }
}

fn read_row(api: GameUi, row: Id) -> Option<(i32, f32)> {
    let (mut integer, mut float, mut changed) = (0, 0.0, 0);
    (api.poll_row?(api.ctx, row, &mut integer, &mut float, &mut changed) == OK && changed != 0)
        .then_some((integer, float))
}

impl Page {
    fn create(api: GameUi) -> Option<Self> {
        let (create, add_tab, add_section, add_row) = (api.create?, api.add_tab?, api.add_section?, api.add_row?);
        let defaults = Settings::default();
        let current = config::current();
        let mut id = 0;
        if create(api.ctx, c"gVIro Aim".as_ptr(), &mut id) != OK { return None }
        let mut page = Self {
            api, id, rows: Vec::new(), steering_mode_row: None, requested: None, was_open: false, route: None, picker_active: false,
        };
        let rows = (|| {
            let mut rows = Vec::new();
            for (tab_name, section_name, values) in TABS {
                let mut tab = 0;
                if add_tab(api.ctx, id, tab_name.as_ptr(), &mut tab) != OK { return None }
                let mut section = 0;
                if add_section(api.ctx, tab, section_name.as_ptr(), &mut section) != OK { return None }
                for (label, value) in *values {
                    let options: Vec<_> = match value {
                        Value::List(_, _, choices) => choices.iter().map(|name| name.as_ptr()).collect(),
                        _ => Vec::new(),
                    };
                    // This descriptor contains plain scalars and pointers; the SDK copies strings and choices.
                    let mut desc: RowDesc = unsafe { std::mem::zeroed() };
                    desc.size = size_of::<RowDesc>() as u32;
                    desc.label = label.as_ptr();
                    desc.help = row_help(label).as_ptr();
                    match value {
                        Value::Bool(get, _) => {
                            desc.int_value = i32::from(get(current));
                            desc.int_default = i32::from(get(defaults));
                        }
                        Value::Float(get, _, min, max, step) => {
                            desc.kind = 2;
                            desc.float_value = get(current);
                            desc.float_default = get(defaults);
                            (desc.float_min, desc.float_max, desc.float_step) = (*min, *max, *step);
                        }
                        Value::List(get, _, _) => {
                            desc.kind = 3;
                            desc.int_value = get(current);
                            desc.int_default = get(defaults);
                            desc.options = options.as_ptr();
                            desc.option_count = options.len() as u32;
                        }
                        Value::RecordSteering => {
                            desc.int_value = steering_capture::recording().into();
                        }
                        Value::OpenRemapping | Value::RestoreSteeringProfile | Value::SaveSteeringCapture => {
                            desc.kind = 4;
                        }
                    }
                    let mut row = 0;
                    if add_row(api.ctx, section, &desc, &mut row) != OK { return None }
                    if *label == c"Steering Mode" {
                        page.steering_mode_row = Some(row);
                    }
                    rows.push((row, *value));
                }
            }
            Some(rows)
        })();
        if let Some(rows) = rows { Some(Self { rows, ..page }) } else { page.destroy(); None }
    }

    fn sync(&mut self, settings: Settings) {
        for (row, value) in &self.rows {
            match value {
                Value::Bool(get, _) => { self.api.set_int.map(|set| set(self.api.ctx, *row, get(settings).into())); }
                Value::List(get, _, _) => { self.api.set_int.map(|set| set(self.api.ctx, *row, get(settings))); }
                Value::Float(get, _, _, _, _) => { self.api.set_float.map(|set| set(self.api.ctx, *row, get(settings))); }
                _ => {}
            }
        }
        self.sync_recorder();
    }

    fn sync_recorder(&self) {
        if let Some(set) = self.api.set_int {
            for &(row, value) in &self.rows {
                if matches!(value, Value::RecordSteering) {
                    set(self.api.ctx, row, steering_capture::recording().into());
                }
            }
        }
    }

    fn destroy(self) {
        if let Some(destroy) = self.api.destroy { destroy(self.api.ctx, self.id); }
    }
}
