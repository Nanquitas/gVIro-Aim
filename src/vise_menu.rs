// SPDX-License-Identifier: GPL-3.0-or-later
//! A native Settings page reached from the Pause menu's VISE Plugins list.

use std::ffi::{CStr, CString, c_char, c_void};
use std::mem::{offset_of, size_of};
use std::ptr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::core::w;

use crate::config::{self, Settings};
use crate::menu;
use crate::settings_ui::{OFF_ON, TABS, Value, help_text, row_help};
use crate::steering::VehicleMode;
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
    set_help: Option<extern "C" fn(Context, Id, *const c_char) -> i32>,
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

type SteeringModeRow = (Id, fn(Settings) -> i32);

// VISE's settings_choice_add accepts per-choice descriptions only for the
// game's Display/Gameplay section. Plugin Settings Pages have one help slot
// per row. Keep its last accepted text so an idle page never forces a redraw.
struct HelpRow {
    id: Id,
    section: &'static CStr,
    label: &'static CStr,
    value: Value,
    shown: CString,
}

impl HelpRow {
    fn sync(&mut self, api: GameUi, settings: &Settings) {
        let Some(set) = api.set_help else { return };
        let next = help_text(self.section, self.label, self.value, settings);
        if self.shown.as_bytes() == next.as_bytes() { return; }
        if let Ok(next) = CString::new(next) && set(api.ctx, self.id, next.as_ptr()) == OK {
            self.shown = next;
        }
    }
}

struct Page {
    api: GameUi,
    id: Id,
    rows: Vec<(Id, Value)>,
    help_rows: Vec<HelpRow>,
    shown_settings: Settings,
    recorders: Vec<(Id, VehicleMode, bool)>,
    steering_mode_rows: Vec<SteeringModeRow>,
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

    steering_capture::stop_all();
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
    if (api.size as usize) < offset_of!(GameUi, focused_row) {
        api.set_help = None;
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
    let mut sync_controls = false;
    let mut restore_profile = Vec::new();
    let mut recording = Vec::new();
    let mut saves = Vec::new();
    for (row, value) in &page.rows {
        let Some((integer, float)) = read_row(api, *row) else { continue };
        match value {
            Value::Bool(_, set) => set(&mut after, integer != 0),
            Value::Float(..) => {
                sync_controls |= value.edit_float(&mut after, float).is_some_and(|accepted| accepted != float);
            }
            Value::List(_, set, options) if (0..options.len() as i32).contains(&integer) => {
                set(&mut after, integer);
                sync_controls = true;
            }
            Value::RestoreProfile(restore) => restore_profile.push(restore),
            Value::RecordInputs(mode) if open != 0 => recording.push((*mode, integer != 0)),
            Value::SaveCapture(mode) if open != 0 => saves.push(*mode),
            Value::OpenRemapping => go_to_remap = true,
            _ => {}
        }
    }
    for restore in restore_profile {
        restore(&mut after);
        sync_controls = true;
    }
    if open != 0 {
        page.refresh(after, sync_controls);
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
    let guide_mode = if open != 0 && !page.picker_active
        && api.focused_row.is_some_and(|get| get(api.ctx, page.id, &mut focused) == OK)
    {
        page.steering_mode_rows.iter()
            .find(|(row, _)| *row == focused)
            .map(|(_, get)| crate::config::SteeringMode::from_index(get(after)))
    } else {
        None
    };
    steering_guide::show(guide_mode);
    drop(state);
    if after != before {
        config::update_and_save(before, after);
        if after.steering_mode != before.steering_mode {
            tracing::info!(mode = ?after.steering_mode, "GyroAim changed the Native steering mode");
        }
        tracing::info!("GyroAim applied changes from the native Settings page");
    }
    let capture_changed = !recording.is_empty() || !saves.is_empty();
    for (mode, enabled) in recording {
        if steering_capture::set_recording(mode, enabled) {
            if enabled {
                tracing::info!(?mode, "GyroAim started vehicle capture");
            }
        } else {
            menu::hint("Wait for this vehicle capture to finish saving");
        }
    }
    for mode in saves {
        if let Err(message) = steering_capture::save(mode) { menu::hint(message); }
    }
    if capture_changed && let Some(page) = PAGE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        page.sync_recorders(true);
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
            api, id, rows: Vec::new(), shown_settings: current, help_rows: Vec::new(), recorders: Vec::new(),
            steering_mode_rows: Vec::new(), requested: None, was_open: false, route: None, picker_active: false,
        };
        let rows = (|| {
            let mut rows = Vec::new();
            for (tab_name, sections) in TABS {
                let mut tab = 0;
                if add_tab(api.ctx, id, tab_name.as_ptr(), &mut tab) != OK { return None }
                for (section_name, values) in *sections {
                    let mut section = 0;
                    if add_section(api.ctx, tab, section_name.as_ptr(), &mut section) != OK { return None }
                    for (label, value) in *values {
                        // VISE's switch uses localized game text. A list lets the plugin supply Off and On.
                        let choices = match value {
                            Value::List(_, _, choices) => *choices,
                            Value::Bool(..) | Value::RecordInputs(_) => &OFF_ON,
                            _ => &[],
                        };
                        let options: Vec<_> = choices.iter().map(|name| name.as_ptr()).collect();
                        // This descriptor contains plain scalars and pointers; the SDK copies strings and choices.
                        let mut desc: RowDesc = unsafe { std::mem::zeroed() };
                        desc.size = size_of::<RowDesc>() as u32;
                        desc.label = label.as_ptr();
                        let help = api.set_help.and_then(|_| {
                            CString::new(help_text(section_name, label, *value, &current)).ok()
                        });
                        desc.help = help.as_deref().unwrap_or_else(|| row_help(section_name, label)).as_ptr();
                        if !options.is_empty() {
                            desc.kind = 3;
                            desc.options = options.as_ptr();
                            desc.option_count = options.len() as u32;
                        }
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
                                desc.int_value = get(current);
                                desc.int_default = get(defaults);
                            }
                            Value::RecordInputs(mode) => {
                                desc.int_value = steering_capture::recording(*mode).into();
                            }
                            Value::OpenRemapping | Value::RestoreProfile(_) | Value::SaveCapture(_) => {
                                desc.kind = 4;
                            }
                        }
                        let mut row = 0;
                        if add_row(api.ctx, section, &desc, &mut row) != OK { return None }
                        if let Value::RecordInputs(mode) = *value {
                            page.recorders.push((row, mode, desc.int_value != 0));
                        }
                        if *label == c"Steering Mode" && let Value::List(get, _, _) = *value {
                            page.steering_mode_rows.push((row, get));
                        }
                        if let Some(shown) = help {
                            page.help_rows.push(HelpRow { id: row, section: section_name, label, value: *value, shown });
                        }
                        rows.push((row, *value));
                    }
                }
            }
            Some(rows)
        })();
        if let Some(rows) = rows { Some(Self { rows, ..page }) } else { page.destroy(); None }
    }

    fn refresh(&mut self, settings: Settings, refresh_controls: bool) {
        if refresh_controls || settings != self.shown_settings {
            self.sync(settings);
        } else {
            self.sync_recorders(false);
        }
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
        if settings != self.shown_settings {
            for row in &mut self.help_rows { row.sync(self.api, &settings); }
        }
        self.shown_settings = settings;
        self.sync_recorders(false);
    }

    fn sync_recorders(&mut self, force: bool) {
        if let Some(set) = self.api.set_int {
            for (row, mode, shown) in &mut self.recorders {
                let recording = steering_capture::recording(*mode);
                if (force || recording != *shown) && set(self.api.ctx, *row, recording.into()) == OK {
                    *shown = recording;
                }
            }
        }
    }

    fn destroy(self) {
        if let Some(destroy) = self.api.destroy { destroy(self.api.ctx, self.id); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_page_registers_both_zoom_ranges_and_updates_only_changed_help() {
        #[derive(Default)]
        struct HostRows {
            initial: Vec<(String, String)>,
            updates: Vec<(Id, String)>,
            sliders: std::collections::BTreeMap<Id, f32>,
        }
        // The mock owns the context for the entire test. VISE copies each
        // string during the call, including the initial row description.
        extern "C" fn create(_: Context, _: *const c_char, out: *mut Id) -> i32 {
            unsafe { *out = 1 };
            OK
        }
        extern "C" fn group(ctx: Context, _: Id, name: *const c_char, out: *mut Id) -> i32 {
            create(ctx, name, out)
        }
        extern "C" fn add(ctx: Context, _: Id, desc: *const RowDesc, out: *mut Id) -> i32 {
            unsafe {
                let rows = &mut *(ctx as *mut HostRows);
                let read = |p| CStr::from_ptr(p).to_string_lossy().into_owned();
                rows.initial.push((read((*desc).label), read((*desc).help)));
                *out = rows.initial.len() as Id;
            }
            OK
        }
        extern "C" fn slider(ctx: Context, row: Id, value: f32) -> i32 {
            // SAFETY: ctx points to the test recorder until the page is dropped.
            unsafe { &mut *(ctx as *mut HostRows) }.sliders.insert(row, value);
            OK
        }
        extern "C" fn help(ctx: Context, row: Id, text: *const c_char) -> i32 {
            unsafe {
                let rows = &mut *(ctx as *mut HostRows);
                rows.updates.push((row, CStr::from_ptr(text).to_string_lossy().into_owned()));
            }
            OK
        }

        let mut host = HostRows::default();
        // All unused ABI fields are plain integers or nullable function pointers.
        let mut api: GameUi = unsafe { std::mem::zeroed() };
        api.ctx = ptr::from_mut(&mut host) as Context;
        api.create = Some(create);
        api.add_tab = Some(group);
        api.add_section = Some(group);
        api.add_row = Some(add);
        api.set_help = Some(help);
        api.set_float = Some(slider);
        let mut page = Page::create(api).unwrap();
        let initial = page.shown_settings;
        assert_eq!(host.initial.iter().filter(|(k, _)| k.starts_with("Multiplier at ")).count(), 16);
        let five_x: Vec<_> = host.initial.iter().enumerate()
            .filter(|(_, (k, _))| k == "Multiplier at 5x")
            .map(|(i, _)| i as Id + 1).collect();
        assert_eq!(five_x.len(), 2);
        let id = |target: &str| host.initial.iter().position(|(k, _)| k == target).unwrap() as Id + 1;
        let row = id("Sniper Profile");
        assert!(host.initial[(row - 1) as usize].1.contains("Sniper aim"));
        page.refresh(initial, true);
        assert!(host.updates.is_empty());
        let next = Settings { sniper_profile: config::AimProfile::Balanced, ..initial };
        page.refresh(next, false);
        assert!(host.updates.iter().any(|(r, text)| *r == row && text.contains("0.80x")));
        assert!(!host.updates.iter().any(|(r, _)| *r == id("Aim Profile")));
        let sliders = |host: &HostRows| (1..=6).map(|i| host.sliders[&(row + i)]).collect::<Vec<_>>();
        assert_eq!(sliders(&host), [1.0, 1.0, 0.8, 1.25, 5.0, 50.0]);
        let mut edited = next;
        edited.aim_tuning_mut(true).fine = 0.25;
        page.refresh(edited, false);
        assert_eq!(sliders(&host)[2], 0.25);
        let Value::RestoreProfile(restore) = page.rows[(row + 6) as usize].1 else { panic!() };
        restore(&mut edited);
        page.refresh(edited, true);
        assert_eq!(sliders(&host)[2], 0.8);
        host.updates.clear();
        page.refresh(next, true);
        assert!(host.updates.is_empty());
        let mut zoom = next;
        zoom.aim_multipliers.zoom_4_12[8] = 0.75;
        page.refresh(zoom, false);
        assert_eq!(host.updates.len(), 1);
        assert_eq!(host.updates[0].0, id("Multiplier at 12x (Max)"));
        assert!(host.updates[0].1.contains("0.75x"));

        host.updates.clear();
        // Identical labels in separate sections must still target different rows.
        zoom.aim_multipliers.zoom_4_12[1] = 0.85;
        page.refresh(zoom, false);
        assert_eq!(host.updates.len(), 1);
        assert_eq!(host.updates[0].0, five_x[1]);
        assert_eq!(host.sliders[&five_x[1]], 0.85);
        assert_eq!(host.sliders[&five_x[0]], next.aim_multipliers.zoom_3_9[2]);

        host.updates.clear();
        zoom.r2_require_l2 = !zoom.r2_require_l2;
        page.refresh(zoom, false);
        assert_eq!(host.updates.len(), 1);
        assert_eq!(host.updates[0].0, id("Require L2"));

        zoom.r2_precision = true;
        zoom.sniper_r2_freeze = true;
        zoom.r2_use_fallback = false;
        page.refresh(zoom, false);
        host.updates.clear();
        zoom.r2_use_fallback = true;
        zoom.r2_freeze_fallback = 70.0;
        page.refresh(zoom, false);
        assert!(host.updates.iter().any(|(r, t)| *r == id("Freeze Trigger") && t.contains("even on a DualSense")));
        assert!(host.updates.iter().any(|(r, t)| *r == id("R2 Fallback (%)") && t.contains("68%")));
        assert_eq!(host.sliders[&id("R2 Fallback (%)")], 70.0);
        host.updates.clear();
        let start = id("L2 Start (%)");
        assert_eq!(start, id("Custom L2 Threshold") + 1);
        zoom.custom_l2_threshold = true;
        zoom.l2_threshold = 75.0;
        page.refresh(zoom, false);
        assert_eq!(host.sliders[&start], 75.0);
        assert!(host.updates.iter().any(|(r, t)| *r == start && t.contains("75%") && t.contains("73%")));
        let passenger_start = host.initial.iter().rposition(|(k, _)| k == "L2 Start (%)").unwrap() as Id + 1;
        assert_ne!(start, passenger_start);
        host.updates.clear();
        zoom.passenger_custom_l2_threshold = true;
        zoom.passenger_l2_threshold = 90.0;
        page.refresh(zoom, false);
        assert_eq!(host.sliders[&passenger_start], 90.0);
        assert_eq!(host.sliders[&start], 75.0);
        assert!(host.updates.iter().any(|(r, t)| *r == passenger_start && t.contains("88%")));
        assert!(!host.updates.iter().any(|(r, _)| *r == start));
        let compensation = id("Automatic Zoom Compensation (%)");
        zoom.scope_matching = 0.0;
        page.refresh(zoom, false);
        host.updates.clear();
        zoom.scope_matching = 100.0;
        page.refresh(zoom, false);
        assert_eq!(host.sliders[&compensation], 100.0);
        assert!(host.updates.iter().any(|(r, t)| *r == compensation && t.contains("pistol")));

        api.set_help = None;
        host.initial.clear();
        let fallback = Page::create(api).unwrap();
        assert!(fallback.help_rows.is_empty());
        assert!(host.initial.iter().all(|(_, help)| !help.is_empty()));
    }

    #[test]
    fn open_native_page_refreshes_values_changed_by_the_overlay() {
        extern "C" fn set_float(ctx: Context, row: Id, value: f32) -> i32 {
            // SAFETY: this test is the only caller and the recorder lives longer than the page.
            let writes = unsafe { &mut *(ctx as *mut Vec<(Id, f32)>) };
            writes.push((row, value));
            OK
        }

        let initial = Settings::default();
        let mut writes: Vec<(Id, f32)> = Vec::new();
        // All unused ABI fields are plain integers or nullable function pointers.
        let mut api: GameUi = unsafe { std::mem::zeroed() };
        api.ctx = (&mut writes as *mut Vec<(Id, f32)>) as Context;
        api.set_float = Some(set_float);
        let mut page = Page {
            api, id: 1, shown_settings: initial, help_rows: Vec::new(), recorders: Vec::new(),
            rows: vec![(2, Value::Float(
                |s| s.vehicle_response_strength,
                |s, strength| s.vehicle_response_strength = strength,
                0.0, 1.0, 0.05,
            ))],
            steering_mode_rows: Vec::new(), requested: Some(Instant::now()),
            was_open: true, route: None, picker_active: false,
        };

        page.refresh(initial, false);
        let edited = Settings { vehicle_response_strength: 0.65, ..initial };
        page.refresh(edited, false);
        page.refresh(edited, false);
        assert_eq!(writes, [(2, 0.65)]);

        let &(_, lock) = crate::settings_ui::tab_rows(1)
            .find(|(label, _)| *label == c"Steering Lock (degrees)").unwrap();
        let mut settings = edited;
        settings.steering_tuning_mut().set_deadzone(15.0);
        settings.steering_tuning_mut().set_lock(20.0);
        page.rows = vec![(3, lock)];
        page.shown_settings = settings;

        let mut rejected = settings;
        let typed = 19.0;
        let accepted = lock.edit_float(&mut rejected, typed);
        assert_eq!(rejected, settings);
        page.refresh(rejected, accepted.is_some_and(|accepted| accepted != typed));
        assert_eq!(writes, [(2, 0.65), (3, 20.0)]);
    }
}
