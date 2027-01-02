// SPDX-License-Identifier: GPL-3.0-or-later
//! Entry points for the standalone Windows DLL and the VISE ASI.

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(feature = "vise")]
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HMODULE};
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN, GetModuleFileNameW,
    GetModuleHandleExW,
};
use windows_sys::Win32::System::SystemServices::DLL_PROCESS_ATTACH;
use windows_sys::Win32::System::Threading::{CreateMutexW, GetCurrentProcessId};

use crate::{config, game, gyro, hid, hook, menu, remap, sdl, steering, update, xinput};

const NAME: &str = "GyroAim";
static STARTED: AtomicBool = AtomicBool::new(false);
#[cfg(feature = "vise")]
static MODULE: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn module_path(module: HMODULE) -> Option<PathBuf> {
    let mut buf = [0u16; 2048];
    let n = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() {
        return None;
    }
    use std::os::windows::ffi::OsStringExt;
    Some(PathBuf::from(std::ffi::OsString::from_wide(&buf[..n])))
}

fn settings_dir(module: HMODULE, vise: bool) -> Option<PathBuf> {
    if vise {
        // VISE loads the ASI from plugins, but the standalone mod's existing settings live in mods.
        return std::env::var_os("LARP_MODS_DIR")
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("VODKA_NATIVE_VISE_DIR").filter(|dir| !dir.is_empty()).map(|dir| PathBuf::from(dir).join("mods")))
            .or_else(|| std::env::var_os("VODKA_NATIVE_INSTALL_DIR").filter(|dir| !dir.is_empty()).map(|dir| PathBuf::from(dir).join("mods")))
            .or_else(|| module_path(module)?.parent()?.parent().map(|root| root.join("mods")));
    }
    Some(module_path(module)?.parent()?.to_path_buf())
}

fn init(module_raw: usize) {
    let vise = cfg!(feature = "vise");
    let dir = settings_dir(module_raw as HMODULE, vise).unwrap_or_else(|| PathBuf::from("."));
    #[cfg(feature = "vise")]
    crate::steering_capture::set_directory(dir.join("GyroAim-captures"));
    if let Ok(file) = std::fs::File::create(dir.join(format!("{NAME}.log"))) {
        let _ = tracing_subscriber::fmt()
            .with_writer(Mutex::new(file))
            .with_ansi(false)
            .with_target(false)
            .try_init();
    }
    let ini_path = dir.join(format!("{NAME}.ini"));
    let settings = config::Settings::load(&ini_path);
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        enabled = settings.enabled,
        activation = ?settings.activation,
        driving = ?settings.driving,
        space = ?settings.space,
        smoothing_ms = settings.smoothing_ms,
        tightening_dps = settings.tightening_dps,
        deadzone_dps = settings.deadzone_dps,
        accel = settings.accel_max,
        auto_calibrate = settings.auto_calibrate,
        touch_gate = ?settings.touch_gate,
        steering = settings.steering,
        plane = settings.plane.enabled,
        steering_output = if vise { "VISE" } else { "XInput" },
        menu_key = %config::format_vk(settings.menu_hotkey()),
        "{NAME} initialized"
    );
    let remap_path = dir.join("GyroRemap.ini");
    remap::load(&remap_path);
    {
        let (radio, probe) = remap::hud_settings();
        game::configure_hud(radio, probe);
    }
    menu::start();
    hid::start();
    sdl::start();
    remap::start_keyboard_output();
    update::start();
    if !settings.enabled {
        tracing::info!(
            "{NAME} started disabled (press {} or RB + D-pad down to enable live)",
            config::format_vk(settings.menu_hotkey())
        );
    }

    match hook::wait_and_install() {
        Ok(base) => {
            tracing::info!(base = format_args!("{base:#x}"), "{NAME} hooked look_pull (build 1.0.2.1)");
        }
        Err(err) => {
            hook::mark_failed();
            tracing::warn!(%err, "{NAME} could not install look_pull hook; gyro stays idle and only `any` remap rules apply");
            // The game can't be read, so the remap context stays unknown; keep
            // picking up edits to the rules.
            loop {
                std::thread::sleep(Duration::from_secs(2));
                remap::reload_if_changed(&remap_path);
            }
        }
    }

    // The game may load XInput after the camera hook is in: keep trying.
    let mut xinput_hooked = !vise && xinput::install_xinput_hook();
    let mut last_xinput_try = std::time::Instant::now();
    let mut vicehook_registered = vise || register_vicehook(module_raw as HMODULE);
    let mut last_vicehook_try = std::time::Instant::now();
    let mut last_remap_check = std::time::Instant::now();
    let mut driver_aim = game::DriverAim::default();
    let mut last_ctx: Option<(bool, bool, bool, bool, bool)> = None;
    let mut last_probe = std::time::Instant::now();
    let mut last_stats = std::time::Instant::now();

    loop {
        if !vise && !xinput_hooked && last_xinput_try.elapsed() >= Duration::from_secs(2) {
            last_xinput_try = std::time::Instant::now();
            xinput_hooked = xinput::install_xinput_hook();
        }
        if !vicehook_registered && last_vicehook_try.elapsed() >= Duration::from_secs(2) {
            last_vicehook_try = std::time::Instant::now();
            vicehook_registered = register_vicehook(module_raw as HMODULE);
        }
        if last_remap_check.elapsed() >= Duration::from_secs(2) {
            last_remap_check = std::time::Instant::now();
            remap::reload_if_changed(&remap_path);
            let (radio, probe) = remap::hud_settings();
            game::configure_hud(radio, probe);
        }
        let cur = config::current();
        let (driving, blocked) = game::refresh_context(&mut driver_aim, cur.enabled && cur.driver_aim_priority);
        let (radio, wheel) = {
            let gc = gyro::game_ctx();
            (gc.radio, gc.wheel)
        };
        let sniper = gyro::sniper_held();
        if last_ctx != Some((driving, blocked, radio, wheel, sniper)) {
            last_ctx = Some((driving, blocked, radio, wheel, sniper));
            tracing::info!(driving, blocked, radio, wheel, sniper, "GyroAim context changed");
        }
        if last_probe.elapsed() >= Duration::from_millis(250) {
            last_probe = std::time::Instant::now();
            game::probe_hud_changes();
        }
        if !vise && last_stats.elapsed() >= Duration::from_secs(15) {
            last_stats = std::time::Instant::now();
            tracing::info!(calls = ?xinput::xinput_call_counts(), "GyroAim XInputGetState calls per slot");
        }
        if !vise {
            steering::update_context(cur.steering, driving, blocked, std::time::Instant::now());
        }
        std::thread::sleep(Duration::from_millis(4));
    }
}

#[cfg(not(feature = "vise"))]
mod vicehook {
    use std::sync::OnceLock;

    use windows_sys::Win32::Foundation::HMODULE;
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows_sys::w;

    use crate::menu_guard;

    struct Api {
        script_register: unsafe extern "C" fn(HMODULE, extern "C" fn()),
        script_wait: unsafe extern "C" fn(u32),
        native_init: unsafe extern "C" fn(u64),
        native_push64: unsafe extern "C" fn(u64),
        native_call: unsafe extern "C" fn() -> *mut u64,
    }

    static API: OnceLock<Api> = OnceLock::new();

    fn load() -> Option<Api> {
        unsafe {
            let vh = GetModuleHandleW(w!("ViceHook.dll"));
            if vh.is_null() {
                return None;
            }
            Some(Api {
                script_register: std::mem::transmute(GetProcAddress(vh, c"scriptRegister".as_ptr().cast())?),
                script_wait: std::mem::transmute(GetProcAddress(vh, c"scriptWait".as_ptr().cast())?),
                native_init: std::mem::transmute(GetProcAddress(vh, c"nativeInit".as_ptr().cast())?),
                native_push64: std::mem::transmute(GetProcAddress(vh, c"nativePush64".as_ptr().cast())?),
                native_call: std::mem::transmute(GetProcAddress(vh, c"nativeCall".as_ptr().cast())?),
            })
        }
    }

    pub(super) fn register(module: HMODULE) -> bool {
        let Some(api) = load() else {
            return false;
        };
        let api = API.get_or_init(|| api);
        // SAFETY: all five exports resolved above, and `module` is pinned for the process lifetime.
        unsafe { (api.script_register)(module, script_main) };
        tracing::info!("GyroAim registered menu guard on ViceHook script thread");
        true
    }

    extern "C" fn script_main() {
        let Some(api) = API.get() else {
            return;
        };
        loop {
            let _ = std::panic::catch_unwind(|| {
                menu_guard::tick(|action| unsafe {
                    (api.native_init)(menu_guard::DISABLE_CONTROL_ACTION);
                    (api.native_push64)(0);
                    (api.native_push64)(u64::from(action));
                    (api.native_push64)(0);
                    let _ = (api.native_call)();
                });
            });
            // SAFETY: scriptWait yields the ViceHook fiber and must run outside catch_unwind.
            unsafe { (api.script_wait)(0) };
        }
    }
}

#[cfg(not(feature = "vise"))]
fn register_vicehook(module: HMODULE) -> bool {
    vicehook::register(module)
}

#[cfg(feature = "vise")]
fn register_vicehook(_module: HMODULE) -> bool {
    false
}

#[cfg(feature = "vise")]
pub(super) fn start_vise() -> bool {
    start(MODULE.load(Ordering::Acquire))
}

/// Claims this process for one copy of the mod. The standalone DLL and the VISE
/// ASI can both be installed, and two running copies would apply the gyro twice.
fn claim_process(name: &str) -> bool {
    let name: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    // SAFETY: the name is NUL-terminated. The handle stays open on purpose, so
    // the claim lasts as long as the process.
    unsafe { !CreateMutexW(std::ptr::null(), 0, name.as_ptr()).is_null() && GetLastError() != ERROR_ALREADY_EXISTS }
}

/// Releases before the claim existed only shipped as `GyroAim.dll`. One that is
/// loaded without holding the claim is such a release, already running.
#[cfg(feature = "vise")]
fn older_dll_loaded() -> bool {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    // SAFETY: a lookup by name that takes no reference to the module.
    unsafe { !GetModuleHandleW(windows_sys::w!("GyroAim.dll")).is_null() }
}

#[cfg(not(feature = "vise"))]
fn older_dll_loaded() -> bool {
    false
}

fn start(module: usize) -> bool {
    if module == 0 || STARTED.swap(true, Ordering::AcqRel) {
        return false;
    }
    // SAFETY: no arguments, and it cannot fail.
    let process = unsafe { GetCurrentProcessId() };
    if !claim_process(&format!("Local\\gVIroAim-{process}")) || older_dll_loaded() {
        return false;
    }
    // The camera hook and worker threads stay in place until the process exits.
    let mut pinned: HMODULE = std::ptr::null_mut();
    unsafe {
        let _ = GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN,
            module as *const u16,
            &mut pinned,
        );
    }
    std::thread::Builder::new()
        .name("gyro-aim-init".into())
        .spawn(move || init(module))
        .is_ok()
}

#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn DllMain(module: HMODULE, reason: u32, _reserved: *mut c_void) -> i32 {
    if reason == DLL_PROCESS_ATTACH {
        #[cfg(feature = "vise")]
        // VISE starts the ASI after registering the script callback.
        MODULE.store(module as usize, Ordering::Release);
        #[cfg(not(feature = "vise"))]
        if module_path(module).and_then(|path| path.extension()?.to_str().map(|ext| ext.eq_ignore_ascii_case("dll"))) == Some(true) {
            let _ = start(module as usize);
        }
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_first_copy_claims_the_process() {
        let name = format!("Local\\gVIroAim-test-{}", std::process::id());
        assert!(claim_process(&name));
        assert!(!claim_process(&name));
        assert!(claim_process(&format!("{name}-other")));
    }
}
