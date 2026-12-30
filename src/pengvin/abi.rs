// SPDX-License-Identifier: GPL-3.0-or-later
//! The parts of PengVIn's mod interface (ABI v1) this mod uses. Layouts follow
//! `pengvin/vendor/pengvin_mod.h`; `pengvin/tests/check.sh` checks
//! the numbers here against that header.
//!
//! The host's table grows with each minor version, so nothing here spells out
//! the whole struct: each part is copied from its offset if the host has it.

use std::ffi::{c_char, c_void};

pub const ABI_VERSION: u32 = 1;

pub const LOG_ERROR: u8 = 0;
pub const LOG_WARN: u8 = 1;
pub const LOG_INFO: u8 = 2;
pub const LOG_DEBUG: u8 = 3;

pub const BLOCK_KEYBOARD: u32 = 1 << 0;
pub const BLOCK_ALL_PAD: u32 = 1 << 2;

pub const PAD_MENU: u32 = 1 << 0;
pub const PAD_VIEW: u32 = 1 << 1;
pub const PAD_A: u32 = 1 << 2;
pub const PAD_B: u32 = 1 << 3;
pub const PAD_X: u32 = 1 << 4;
pub const PAD_Y: u32 = 1 << 5;
pub const PAD_UP: u32 = 1 << 6;
pub const PAD_DOWN: u32 = 1 << 7;
pub const PAD_LEFT: u32 = 1 << 8;
pub const PAD_RIGHT: u32 = 1 << 9;
pub const PAD_LB: u32 = 1 << 10;
pub const PAD_RB: u32 = 1 << 11;
pub const PAD_RIGHT_SHOULDER: u32 = PAD_RB;
pub const PAD_LS: u32 = 1 << 12;
pub const PAD_RS: u32 = 1 << 13;

pub const EXTRA_GUIDE: u32 = 1 << 0;
pub const EXTRA_TOUCHPAD: u32 = 1 << 1;
pub const EXTRA_CREATE: u32 = 1 << 2;

pub const PROGRAM_NETWORK: u32 = 1;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Utf8 {
    pub data: *const u8,
    pub len: usize,
}

impl Utf8 {
    pub const fn new(s: &str) -> Self {
        Self { data: s.as_ptr(), len: s.len() }
    }

    /// # Safety
    /// `data` must be null or point to `len` readable bytes.
    pub unsafe fn to_string(self) -> String {
        if self.data.is_null() || self.len == 0 {
            return String::new();
        }
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(self.data, self.len) }).into_owned()
    }
}

pub type HookFn = unsafe extern "C" fn(user: usize, regs: *mut u8);
/// Offset of `rcx` in `pengvin_regs_t`.
pub const REGS_RCX: usize = 368;

type LogFn = unsafe extern "C" fn(usize, u8, Utf8);
type ToastFn = unsafe extern "C" fn(usize, Utf8, u32);
type StageEntryFn =
    unsafe extern "C" fn(usize, usize, *const u8, usize, Option<HookFn>, Option<HookFn>, usize, *const u64) -> bool;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Natives {
    pub resolve: usize,
    pub exists: Option<unsafe extern "C" fn(u64) -> bool>,
    pub invoke: Option<unsafe extern "C" fn(u64, *const u64, usize, *mut u64, usize) -> bool>,
    pub on_script_thread: Option<unsafe extern "C" fn() -> bool>,
    pub script_thread: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Memory {
    pub read: Option<unsafe extern "C" fn(usize, *mut u8, usize) -> bool>,
    pub write: Option<unsafe extern "C" fn(usize, *const u8, usize) -> bool>,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Hooks {
    pub ctx: usize,
    pub stage_patch: usize,
    pub stage_entry: Option<StageEntryFn>,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pad {
    pub buttons: u32,
    pub left_trigger: f32,
    pub right_trigger: f32,
    pub left_x: f32,
    /// Up is positive, unlike SDL.
    pub left_y: f32,
    pub right_x: f32,
    pub right_y: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Input {
    pub ctx: usize,
    pub focus: usize,
    pub block_title: Option<unsafe extern "C" fn(usize, u32)>,
    pub is_key_down: usize,
    pub pad_state: Option<unsafe extern "C" fn(u32, *mut Pad) -> bool>,
    /// 0 generic, 1 Xbox, 2 PlayStation, 3 Switch.
    pub pad_vendor: Option<unsafe extern "C" fn(u32) -> u8>,
    pub pointer_pos: usize,
    pub set_cursor_visible: usize,
    pub window_focused: Option<unsafe extern "C" fn() -> bool>,
}

/// ABI v1.2.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct InputExt {
    pub ctx: usize,
    pub block_key: Option<unsafe extern "C" fn(usize, u8)>,
    pub inject_key: Option<unsafe extern "C" fn(usize, u8, bool) -> bool>,
}

/// ABI v1.4.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Programs {
    pub ctx: usize,
    pub run: Option<unsafe extern "C" fn(usize, *const ProgramRun, *mut ProgramStarted) -> i32>,
}

#[repr(C)]
pub struct ProgramRun {
    pub size: u32,
    pub argc: u32,
    pub argv: *const *const c_char,
    pub input: i32,
    pub extra: u32,
    pub flags: u32,
}

#[repr(C)]
pub struct ProgramStarted {
    pub size: u32,
    pub pid: u32,
    pub output: i32,
    pub errors: i32,
    pub extra: [i32; 8],
}

/// ABI v1.6.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct InputMore {
    pub ctx: usize,
    pub mouse_buttons: usize,
    pub pad_extras: Option<unsafe extern "C" fn(usize, u32) -> u32>,
    pub pointer_view: usize,
    pub rumble: Option<unsafe extern "C" fn(usize, u32, u16, u16, u32) -> bool>,
}

/// ABI v1.6.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Http {
    pub ctx: usize,
    pub get: Option<unsafe extern "C" fn(usize, *const HttpGet) -> i64>,
    pub cancel: Option<unsafe extern "C" fn(usize, i64)>,
}

#[repr(C)]
pub struct HttpAnswer {
    pub error: i32,
    pub status: u32,
    pub flags: u32,
    pub reserved: u32,
    pub body: *const u8,
    pub len: u64,
}

#[repr(C)]
pub struct HttpGet {
    pub size: u32,
    pub timeout_ms: u32,
    pub connect_timeout_ms: u32,
    pub reserved: u32,
    pub url: Utf8,
    pub headers: Utf8,
    pub body_cap: u64,
    pub done: Option<unsafe extern "C" fn(usize, i64, *const HttpAnswer)>,
    pub user: usize,
}

/// The start of the drawing surface lent to the overlay callback.
#[repr(C)]
pub struct Surface {
    pub size: u32,
    pub ctx: usize,
    pub width: f32,
    pub height: f32,
    /// `x, y, w, h, r, g, b, a, radius`
    pub rect: unsafe extern "C" fn(usize, f32, f32, f32, f32, f32, f32, f32, f32, f32),
    /// `x, y, w, h, r, g, b, a, radius, thickness`
    pub outline: unsafe extern "C" fn(usize, f32, f32, f32, f32, f32, f32, f32, f32, f32, f32),
    pub line: usize,
    /// `x, y, text, scale, r, g, b, a, align` (0 left, 1 centre, 2 right)
    pub text: unsafe extern "C" fn(usize, f32, f32, Utf8, f32, f32, f32, f32, f32, i32),
    pub measure: unsafe extern "C" fn(usize, Utf8, f32, *mut f32, *mut f32),
}

#[repr(C)]
pub struct Callbacks {
    pub size: u32,
    pub user: usize,
    pub tick: Option<unsafe extern "C" fn(usize, u32, f64, bool)>,
    pub overlay: Option<unsafe extern "C" fn(usize, *const Surface)>,
    pub on_key: Option<unsafe extern "C" fn(usize, u8, bool, u16, u8) -> bool>,
    pub on_mouse: Option<unsafe extern "C" fn(usize, u8, i32, i32, i32) -> bool>,
    pub on_gamepad: Option<unsafe extern "C" fn(usize, u32, bool, *mut Pad) -> u32>,
    pub shutdown: Option<unsafe extern "C" fn(usize)>,
}

pub type ActionId = u32;
pub type ConfigId = u32;

/// Keyboard chord for a PengVIn Hotkeys action (`vk == 0` means unbound).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyChord {
    pub vk: u8,
    pub modifiers: u8,
}

impl KeyChord {
    pub const UNBOUND: Self = Self { vk: 0, modifiers: 0 };

    pub const fn key(vk: u8) -> Self {
        Self { vk, modifiers: 0 }
    }
}

/// Gamepad button chord for a PengVIn Hotkeys action (`buttons == 0` means unbound).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PadChord {
    pub buttons: u32,
}

impl PadChord {
    pub const UNBOUND: Self = Self { buttons: 0 };

    pub const fn new(buttons: u32) -> Self {
        Self { buttons }
    }
}

pub type ActionFn = unsafe extern "C" fn(usize, ActionId);
pub type ConfigBoolFn = unsafe extern "C" fn(usize, ConfigId, bool);
pub type ConfigIntFn = unsafe extern "C" fn(usize, ConfigId, i64);
pub type ConfigFloatFn = unsafe extern "C" fn(usize, ConfigId, f64);
pub type ConfigChoiceFn = unsafe extern "C" fn(usize, ConfigId, u32);
pub type ConfigButtonFn = unsafe extern "C" fn(usize, ConfigId);

/// Action descriptor passed to `Actions::register` during `pengvin_mod_entry`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ActionDesc {
    pub size: u32,
    pub id: Utf8,
    pub label: Utf8,
    pub description: Utf8,
    pub default_key: KeyChord,
    pub consume: bool,
    pub default_pad: PadChord,
    pub callback: Option<ActionFn>,
    pub user: usize,
}

impl Default for ActionDesc {
    fn default() -> Self {
        Self {
            size: size_of::<Self>() as u32,
            id: Utf8::new(""),
            label: Utf8::new(""),
            description: Utf8::new(""),
            default_key: KeyChord::UNBOUND,
            consume: true,
            default_pad: PadChord::UNBOUND,
            callback: None,
            user: 0,
        }
    }
}

/// ABI v1.0. Host-managed rebindable hotkeys.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Actions {
    pub ctx: usize,
    pub register: unsafe extern "C" fn(usize, *const ActionDesc) -> ActionId,
}

impl Actions {
    pub fn register(&self, desc: &ActionDesc) -> Option<ActionId> {
        // SAFETY: `desc` and its borrowed strings outlive the registration call.
        let id = unsafe { (self.register)(self.ctx, desc) };
        (id != 0).then_some(id)
    }
}

/// ABI v1.0. Host-managed typed settings persisted in `.pengvin/config/<mod-id>.toml`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Config {
    pub ctx: usize,
    pub register_bool:
        unsafe extern "C" fn(usize, Utf8, Utf8, Utf8, bool, Option<ConfigBoolFn>, usize) -> ConfigId,
    pub register_int: unsafe extern "C" fn(
        usize,
        Utf8,
        Utf8,
        Utf8,
        i64,
        i64,
        i64,
        i64,
        Option<ConfigIntFn>,
        usize,
    ) -> ConfigId,
    pub register_float: unsafe extern "C" fn(
        usize,
        Utf8,
        Utf8,
        Utf8,
        f64,
        f64,
        f64,
        f64,
        Option<ConfigFloatFn>,
        usize,
    ) -> ConfigId,
    pub register_choice: unsafe extern "C" fn(
        usize,
        Utf8,
        Utf8,
        Utf8,
        *const Utf8,
        usize,
        u32,
        Option<ConfigChoiceFn>,
        usize,
    ) -> ConfigId,
    pub register_button:
        unsafe extern "C" fn(usize, Utf8, Utf8, Utf8, Option<ConfigButtonFn>, usize) -> ConfigId,
    pub get_bool: unsafe extern "C" fn(usize, ConfigId) -> bool,
    pub set_bool: unsafe extern "C" fn(usize, ConfigId, bool) -> bool,
    pub get_int: unsafe extern "C" fn(usize, ConfigId) -> i64,
    pub set_int: unsafe extern "C" fn(usize, ConfigId, i64) -> bool,
    pub get_float: unsafe extern "C" fn(usize, ConfigId) -> f64,
    pub set_float: unsafe extern "C" fn(usize, ConfigId, f64) -> bool,
    pub get_choice: unsafe extern "C" fn(usize, ConfigId) -> u32,
    pub set_choice: unsafe extern "C" fn(usize, ConfigId, u32) -> bool,
}

impl Config {
    pub fn register_bool(
        &self,
        key: &str,
        label: &str,
        description: &str,
        default_val: bool,
        on_change: Option<ConfigBoolFn>,
        user: usize,
    ) -> Option<ConfigId> {
        // SAFETY: the strings are borrowed for the synchronous registration call.
        let id = unsafe {
            (self.register_bool)(
                self.ctx,
                Utf8::new(key),
                Utf8::new(label),
                Utf8::new(description),
                default_val,
                on_change,
                user,
            )
        };
        (id != 0).then_some(id)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn register_int(
        &self,
        key: &str,
        label: &str,
        description: &str,
        default_val: i64,
        min: i64,
        max: i64,
        step: i64,
        on_change: Option<ConfigIntFn>,
        user: usize,
    ) -> Option<ConfigId> {
        // SAFETY: the strings are borrowed for the synchronous registration call.
        let id = unsafe {
            (self.register_int)(
                self.ctx,
                Utf8::new(key),
                Utf8::new(label),
                Utf8::new(description),
                default_val,
                min,
                max,
                step,
                on_change,
                user,
            )
        };
        (id != 0).then_some(id)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn register_float(
        &self,
        key: &str,
        label: &str,
        description: &str,
        default_val: f64,
        min: f64,
        max: f64,
        step: f64,
        on_change: Option<ConfigFloatFn>,
        user: usize,
    ) -> Option<ConfigId> {
        // SAFETY: the strings are borrowed for the synchronous registration call.
        let id = unsafe {
            (self.register_float)(
                self.ctx,
                Utf8::new(key),
                Utf8::new(label),
                Utf8::new(description),
                default_val,
                min,
                max,
                step,
                on_change,
                user,
            )
        };
        (id != 0).then_some(id)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn register_choice(
        &self,
        key: &str,
        label: &str,
        description: &str,
        options: &[Utf8],
        default_index: u32,
        on_change: Option<ConfigChoiceFn>,
        user: usize,
    ) -> Option<ConfigId> {
        // SAFETY: the strings are borrowed for the synchronous registration call.
        let id = unsafe {
            (self.register_choice)(
                self.ctx,
                Utf8::new(key),
                Utf8::new(label),
                Utf8::new(description),
                options.as_ptr(),
                options.len(),
                default_index,
                on_change,
                user,
            )
        };
        (id != 0).then_some(id)
    }

    pub fn register_button(
        &self,
        key: &str,
        label: &str,
        description: &str,
        on_press: Option<ConfigButtonFn>,
        user: usize,
    ) -> Option<ConfigId> {
        // SAFETY: the strings are borrowed for the synchronous registration call.
        let id = unsafe {
            (self.register_button)(
                self.ctx,
                Utf8::new(key),
                Utf8::new(label),
                Utf8::new(description),
                on_press,
                user,
            )
        };
        (id != 0).then_some(id)
    }

    pub fn get_bool(&self, id: ConfigId) -> bool {
        // SAFETY: the id came from this host's registration table.
        unsafe { (self.get_bool)(self.ctx, id) }
    }

    pub fn set_bool(&self, id: ConfigId, value: bool) -> bool {
        // SAFETY: the id came from this host's registration table.
        unsafe { (self.set_bool)(self.ctx, id, value) }
    }

    pub fn get_int(&self, id: ConfigId) -> i64 {
        // SAFETY: the id came from this host's registration table.
        unsafe { (self.get_int)(self.ctx, id) }
    }

    pub fn set_int(&self, id: ConfigId, value: i64) -> bool {
        // SAFETY: the id came from this host's registration table.
        unsafe { (self.set_int)(self.ctx, id, value) }
    }

    pub fn get_float(&self, id: ConfigId) -> f64 {
        // SAFETY: the id came from this host's registration table.
        unsafe { (self.get_float)(self.ctx, id) }
    }

    pub fn set_float(&self, id: ConfigId, value: f64) -> bool {
        // SAFETY: the id came from this host's registration table.
        unsafe { (self.set_float)(self.ctx, id, value) }
    }

    pub fn get_choice(&self, id: ConfigId) -> u32 {
        // SAFETY: the id came from this host's registration table.
        unsafe { (self.get_choice)(self.ctx, id) }
    }

    pub fn set_choice(&self, id: ConfigId, index: u32) -> bool {
        // SAFETY: the id came from this host's registration table.
        unsafe { (self.set_choice)(self.ctx, id, index) }
    }
}

/// Offsets into `pengvin_host_api_t`.
pub mod at {
    pub const ABI_VERSION: usize = 0;
    pub const SIZE: usize = 4;
    pub const TITLE_BASE: usize = 8;
    pub const TITLE_IMAGE_SIZE: usize = 16;
    pub const TITLE_TIMESTAMP: usize = 20;
    pub const DATA_DIR: usize = 40;
    pub const CTX: usize = 56;
    pub const LOG: usize = 64;
    pub const TOAST: usize = 72;
    pub const ACTIONS: usize = 80;
    pub const CONFIG: usize = 96;
    pub const NATIVES: usize = 208;
    pub const MEMORY: usize = 248;
    pub const HOOKS: usize = 304;
    pub const INPUT: usize = 368;
    pub const MOD_DIR: usize = 704;
    pub const INPUT_EXT: usize = 1048;
    pub const PROGRAMS: usize = 1200;
    pub const INPUT_MORE: usize = 1392;
    pub const HTTP: usize = 1600;
}

/// What this mod keeps of the host's table.
#[derive(Clone)]
pub struct Host {
    pub title_base: usize,
    pub image_size: usize,
    pub timestamp: u32,
    pub mod_dir: String,
    pub data_dir: String,
    pub ctx: usize,
    pub log: LogFn,
    pub toast: Option<ToastFn>,
    pub actions: Option<Actions>,
    pub config: Option<Config>,
    pub natives: Natives,
    pub memory: Memory,
    pub hooks: Hooks,
    pub input: Input,
    pub input_ext: Option<InputExt>,
    pub programs: Option<Programs>,
    pub input_more: Option<InputMore>,
    pub http: Option<Http>,
}

impl Host {
    /// Copies what is needed out of the host's table. `None` when the host
    /// speaks another ABI or is too old to have the basic services.
    ///
    /// # Safety
    /// `raw` must be null or the table PengVIn passes to `pengvin_mod_entry`.
    pub unsafe fn from_raw(raw: *const c_void) -> Option<Self> {
        if raw.is_null() {
            return None;
        }
        let raw = raw.cast::<u8>();
        // SAFETY: every ABI version starts with these two fields.
        let (version, size) = unsafe {
            (raw.add(at::ABI_VERSION).cast::<u32>().read(), raw.add(at::SIZE).cast::<u32>().read() as usize)
        };
        if version != ABI_VERSION || size < at::INPUT + size_of::<Input>() {
            return None;
        }
        // SAFETY: only reads below `size`, and only plain values and nullable pointers.
        unsafe fn part<T: Copy>(raw: *const u8, size: usize, at: usize) -> Option<T> {
            (at + size_of::<T>() <= size).then(|| unsafe { raw.add(at).cast::<T>().read() })
        }
        unsafe {
            Some(Self {
                title_base: part(raw, size, at::TITLE_BASE)?,
                image_size: part::<u32>(raw, size, at::TITLE_IMAGE_SIZE)? as usize,
                timestamp: part(raw, size, at::TITLE_TIMESTAMP)?,
                mod_dir: part::<Utf8>(raw, size, at::MOD_DIR).map(|s| s.to_string()).unwrap_or_default(),
                data_dir: part::<Utf8>(raw, size, at::DATA_DIR)?.to_string(),
                ctx: part(raw, size, at::CTX)?,
                log: part::<Option<LogFn>>(raw, size, at::LOG)??,
                toast: part::<Option<ToastFn>>(raw, size, at::TOAST)?,
                // Check the raw function-pointer slots as integers before reading
                // them as function pointers (which must never be null in Rust).
                actions: ((at::ACTIONS + size_of::<Actions>() <= size)
                    && raw.add(at::ACTIONS + 8).cast::<usize>().read() != 0)
                    .then(|| part::<Actions>(raw, size, at::ACTIONS))
                    .flatten(),
                config: ((at::CONFIG + size_of::<Config>() <= size)
                    && raw.add(at::CONFIG + 8).cast::<usize>().read() != 0
                    && raw.add(at::CONFIG + 104).cast::<usize>().read() != 0)
                    .then(|| part::<Config>(raw, size, at::CONFIG))
                    .flatten(),
                natives: part(raw, size, at::NATIVES)?,
                memory: part(raw, size, at::MEMORY)?,
                hooks: part(raw, size, at::HOOKS)?,
                input: part(raw, size, at::INPUT)?,
                input_ext: part(raw, size, at::INPUT_EXT),
                programs: part(raw, size, at::PROGRAMS),
                input_more: part(raw, size, at::INPUT_MORE),
                http: part(raw, size, at::HTTP),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::offset_of;

    /// The same numbers as in `pengvin/tests/abi.c`, which checks them against PengVIn's header.
    #[test]
    fn layouts_match_the_header_check() {
        assert_eq!(size_of::<Utf8>(), 16);
        assert_eq!([offset_of!(Natives, exists), offset_of!(Natives, invoke), offset_of!(Natives, on_script_thread)], [8, 16, 24]);
        assert_eq!([offset_of!(Memory, write), offset_of!(Hooks, stage_entry)], [8, 16]);
        assert_eq!([size_of::<Pad>(), offset_of!(Pad, left_trigger), offset_of!(Pad, right_y)], [28, 4, 24]);
        assert_eq!([offset_of!(Input, pad_state), offset_of!(Input, pad_vendor), offset_of!(Input, window_focused)], [32, 40, 64]);
        assert_eq!(offset_of!(InputExt, inject_key), 16);
        assert_eq!([offset_of!(InputMore, pad_extras), offset_of!(InputMore, rumble)], [16, 32]);
        assert_eq!([offset_of!(Programs, run), size_of::<ProgramRun>(), offset_of!(ProgramRun, flags)], [8, 32, 24]);
        assert_eq!([size_of::<ProgramStarted>(), offset_of!(ProgramStarted, output)], [48, 8]);
        assert_eq!([offset_of!(Http, get), size_of::<HttpGet>(), offset_of!(HttpGet, body_cap), offset_of!(HttpGet, user)], [8, 72, 48, 64]);
        assert_eq!([size_of::<HttpAnswer>(), offset_of!(HttpAnswer, body)], [32, 16]);
        assert_eq!([offset_of!(Surface, width), offset_of!(Surface, rect), offset_of!(Surface, outline)], [16, 24, 32]);
        assert_eq!([offset_of!(Surface, text), offset_of!(Surface, measure)], [48, 56]);
        assert_eq!([size_of::<Callbacks>(), offset_of!(Callbacks, tick)], [64, 16]);
        assert_eq!([offset_of!(Callbacks, on_gamepad), offset_of!(Callbacks, shutdown)], [48, 56]);
        assert_eq!(
            [
                size_of::<Actions>(),
                offset_of!(ActionDesc, id),
                offset_of!(ActionDesc, default_key),
                offset_of!(ActionDesc, consume),
                offset_of!(ActionDesc, default_pad),
                offset_of!(ActionDesc, callback),
                size_of::<ActionDesc>(),
            ],
            [16, 8, 56, 58, 60, 64, 80]
        );
        assert_eq!(
            [size_of::<Config>(), offset_of!(Config, get_bool), offset_of!(Config, set_choice)],
            [112, 48, 104]
        );
    }
}
