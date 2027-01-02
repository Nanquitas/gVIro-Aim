// SPDX-License-Identifier: GPL-3.0-or-later
//! The native Linux mod for PengVIn: `gyro-aim.so`, loaded through PengVIn's
//! C mod interface. Holds the entry point, the camera hook and the game state
//! that has to be asked for on the game's script thread.
//!
//! Which thread does what:
//! - the game's script thread runs [`tick`], the only place natives may be called;
//! - the game's camera code runs [`before`] / [`after`] around `look_pull`;
//! - our controller thread ([`device::run`]) reads pads, remaps and the overlay;
//! - our context thread ([`watch_game`]) follows the game's state.

pub mod abi;
pub mod device;
pub mod evdev;
pub mod found;
#[cfg(feature = "pengvin-update-check")]
pub mod net;
pub mod output;
pub mod pad;
pub mod steam;
pub mod sys;

use std::cell::RefCell;
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::{config, game, gyro, menu, remap, steering, update};
use abi::{Callbacks, Host, Natives};

const LOOK_PULL_RVA: usize = 0x00e4_e3d0;
const LOOK_PULL_PROLOGUE: [u8; 8] = [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53];
/// Turning older than this never reaches the camera.
const STALE: Duration = Duration::from_millis(100);
/// How long the game's answer about vehicles and aiming counts.
const SAMPLE_FOR: Duration = Duration::from_millis(50);

/// Set from the entry point until shutdown. The host's functions may only be
/// called through [`with_host`], so shutdown can wait for calls under way.
static HOST: RwLock<Option<Host>> = RwLock::new(None);
static STARTED: AtomicBool = AtomicBool::new(false);
static STOPPING: AtomicBool = AtomicBool::new(false);
static DISABLED: AtomicBool = AtomicBool::new(false);
static PLAYER_READY: AtomicBool = AtomicBool::new(false);
static HOOK_FIRED: AtomicBool = AtomicBool::new(false);
static CAMERA_MOVED: AtomicBool = AtomicBool::new(false);
static THREADS: Mutex<Vec<JoinHandle<()>>> = Mutex::new(Vec::new());
static REMAP_INI: Mutex<Option<PathBuf>> = Mutex::new(None);
static HOST_ACTIONS: AtomicBool = AtomicBool::new(false);
static ACTIONS: Mutex<Vec<Action>> = Mutex::new(Vec::new());

/// Actions registered with PengVIn's Hotkeys table, handled on the script tick.
#[derive(Clone, Copy)]
enum Action {
    ToggleOverlay,
    ToggleEnabled,
    RecenterSteering,
}

/// Whether PengVIn's Hotkeys table owns the menu chord (avoid double toggles).
pub fn actions_registered() -> bool {
    HOST_ACTIONS.load(Ordering::Acquire)
}

fn queue_action(action: Action) {
    ACTIONS.lock().unwrap_or_else(PoisonError::into_inner).push(action);
}

unsafe extern "C" fn on_toggle_overlay(_: usize, _: abi::ActionId) {
    let _ = catch_unwind(|| queue_action(Action::ToggleOverlay));
}

unsafe extern "C" fn on_toggle_enabled(_: usize, _: abi::ActionId) {
    let _ = catch_unwind(|| queue_action(Action::ToggleEnabled));
}

unsafe extern "C" fn on_recenter_steering(_: usize, _: abi::ActionId) {
    let _ = catch_unwind(|| queue_action(Action::RecenterSteering));
}

/// Registers the three rebindable Hotkeys actions. Only valid during `enter()`.
fn register_actions(host: &Host, settings: &config::Settings) {
    let Some(actions) = host.actions else {
        return;
    };
    // `menu_key = none` leaves the overlay without a key; the player can still bind one in PengVIn.
    let key = settings.menu_hotkey().map_or(abi::KeyChord::UNBOUND, |vk| abi::KeyChord::key(vk as u8));
    let pad = if settings.controller_menu {
        abi::PadChord::new(abi::PAD_RIGHT_SHOULDER | abi::PAD_DOWN)
    } else {
        abi::PadChord::UNBOUND
    };
    let menu_registered = actions
        .register(&abi::ActionDesc {
            id: abi::Utf8::new("toggle_overlay"),
            label: abi::Utf8::new("Toggle GyroAim Menu"),
            description: abi::Utf8::new("Open or close the live GyroAim settings overlay."),
            default_key: key,
            default_pad: pad,
            callback: Some(on_toggle_overlay),
            ..abi::ActionDesc::default()
        })
        .is_some();
    let _ = actions
        .register(&abi::ActionDesc {
            id: abi::Utf8::new("toggle_enabled"),
            label: abi::Utf8::new("Toggle GyroAim On/Off"),
            description: abi::Utf8::new("Quickly enable or disable gyro aiming."),
            callback: Some(on_toggle_enabled),
            ..abi::ActionDesc::default()
        });
    let _ = actions
        .register(&abi::ActionDesc {
            id: abi::Utf8::new("recenter_steering"),
            label: abi::Utf8::new("Recenter Tilt Steering"),
            description: abi::Utf8::new("Set the current controller angle as straight ahead for tilt steering."),
            callback: Some(on_recenter_steering),
            ..abi::ActionDesc::default()
        });
    HOST_ACTIONS.store(menu_registered, Ordering::Release);
}

fn handle_actions() {
    let actions = std::mem::take(&mut *ACTIONS.lock().unwrap_or_else(PoisonError::into_inner));
    for action in actions {
        match action {
            // Our controller thread drives the overlay. Opened before that runs, it would
            // keep all input from the game without reacting to any.
            Action::ToggleOverlay if !STARTED.load(Ordering::Acquire) => {
                with_host(|h| {
                    h.toast.map(|toast| unsafe { toast(h.ctx, abi::Utf8::new("GyroAim: the menu opens once you are in the game"), 1800) })
                });
            }
            Action::ToggleOverlay => menu::toggle(),
            Action::ToggleEnabled => {
                let before = config::current();
                let s = config::update_and_save(before, config::Settings { enabled: !before.enabled, ..before });
                let text = if s.enabled { "GyroAim: enabled" } else { "GyroAim: disabled" };
                with_host(|h| h.toast.map(|toast| unsafe { toast(h.ctx, abi::Utf8::new(text), 1800) }));
            }
            Action::RecenterSteering => {
                steering::request_recenter();
                with_host(|h| {
                    h.toast.map(|toast| unsafe { toast(h.ctx, abi::Utf8::new("GyroAim: tilt steering recentered"), 1800) })
                });
            }
        }
    }
}

/// Runs `f` with the host's functions, or returns `None` after shutdown.
/// `f` must not log, call natives or call `with_host` again.
pub fn with_host<R>(f: impl FnOnce(&Host) -> R) -> Option<R> {
    HOST.read().unwrap_or_else(PoisonError::into_inner).as_ref().map(f)
}

pub fn stopping() -> bool {
    STOPPING.load(Ordering::Acquire)
}

/// Whether the controller thread is running, so that keys can be acted on.
pub fn running() -> bool {
    STARTED.load(Ordering::Acquire) && !stopping()
}

pub fn window_focused() -> bool {
    // SAFETY: the host lends the function until shutdown.
    with_host(|h| h.input.window_focused.is_some_and(|f| unsafe { f() })).unwrap_or(false)
}

/// Copies `len` bytes of game memory to `out`, or returns `false`; never faults.
///
/// # Safety
/// `out` must be writable for `len` bytes.
pub unsafe fn copy_from_game(addr: u64, out: *mut u8, len: usize) -> bool {
    with_host(|h| h.memory.read.is_some_and(|read| unsafe { read(addr as usize, out, len) })).unwrap_or(false)
}

fn read_f32<const N: usize>(addr: u64) -> Option<[f32; N]> {
    let mut out = [0.0f32; N];
    // SAFETY: `out` holds exactly the bytes asked for.
    let ok = unsafe { copy_from_game(addr, out.as_mut_ptr().cast(), size_of_val(&out)) };
    (ok && out.iter().all(|v| v.is_finite())).then_some(out)
}

fn read_u32(addr: u64) -> Option<u32> {
    let mut out = 0u32;
    // SAFETY: as in `read_f32`.
    unsafe { copy_from_game(addr, (&raw mut out).cast(), size_of::<u32>()) }.then_some(out)
}

fn write_game(addr: u64, data: &[u8]) -> bool {
    // SAFETY: the host checks the address and copies `data`, which outlives the call.
    with_host(|h| h.memory.write.is_some_and(|write| unsafe { write(addr as usize, data.as_ptr(), data.len()) }))
        .unwrap_or(false)
}

pub fn status_label() -> &'static str {
    if DISABLED.load(Ordering::Acquire) {
        "Failed"
    } else if HOOK_FIRED.load(Ordering::Acquire) {
        "OK"
    } else {
        "Waiting..."
    }
}

// --- Logging ---

/// Sends `tracing` output to PengVIn's log, which adds time and mod name.
struct HostLog;

struct HostLine {
    level: u8,
    text: Vec<u8>,
}

impl std::io::Write for HostLine {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.text.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for HostLine {
    fn drop(&mut self) {
        let text = String::from_utf8_lossy(&self.text);
        let text = text.trim_end();
        if !text.is_empty() {
            // SAFETY: the host copies the text during the call.
            with_host(|h| unsafe { (h.log)(h.ctx, self.level, abi::Utf8::new(text)) });
        }
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for HostLog {
    type Writer = HostLine;

    fn make_writer(&'a self) -> HostLine {
        HostLine { level: abi::LOG_INFO, text: Vec::new() }
    }

    fn make_writer_for(&'a self, meta: &tracing::Metadata<'_>) -> HostLine {
        let level = match *meta.level() {
            tracing::Level::ERROR => abi::LOG_ERROR,
            tracing::Level::WARN => abi::LOG_WARN,
            tracing::Level::INFO => abi::LOG_INFO,
            _ => abi::LOG_DEBUG,
        };
        HostLine { level, text: Vec::new() }
    }
}

// --- What the game says about vehicles ---

const GET_PLAYER_PED: u64 = 0x6471_F11F_F69D_8A77;
const GET_VEHICLE: u64 = 0xE5D1_5782_9F6B_52FE;
const IS_DOING_DRIVEBY: u64 = 0xE407_0D40_4D3F_7933;
const IS_AIM_CAM_ACTIVE: u64 = 0x46F6_1F88_9670_BA90;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ride {
    /// The game could not be asked.
    Unknown,
    OnFoot,
    InVehicle { aiming: bool },
}

static VEHICLE_AIM: Mutex<Option<(Instant, bool)>> = Mutex::new(None);

/// Asks the game itself. Script thread only, and never with a lock held: a
/// native may run game code that comes back through our hook.
fn ask_game(n: Natives) -> Ride {
    let (Some(on_thread), Some(exists), Some(invoke)) = (n.on_script_thread, n.exists, n.invoke) else {
        return Ride::Unknown;
    };
    // Handles take two cells. SAFETY: the arrays outlive each call and their lengths are passed.
    unsafe {
        if !on_thread() || !exists(GET_PLAYER_PED) || !exists(GET_VEHICLE) {
            return Ride::Unknown;
        }
        let mut ped = [0u64; 3];
        if !invoke(GET_PLAYER_PED, ped.as_ptr(), 0, ped.as_mut_ptr(), 2) || ped[0] == 0 {
            return Ride::Unknown;
        }
        ped[2] = 0;
        let mut vehicle = [0u64; 2];
        if !invoke(GET_VEHICLE, ped.as_ptr(), 3, vehicle.as_mut_ptr(), 2) {
            return Ride::Unknown;
        }
        if vehicle[0] == 0 {
            return Ride::OnFoot;
        }
        // Only the low byte of a yes/no answer means anything.
        let yes = |hash: u64, args: usize| {
            let mut answer = 0u64;
            exists(hash) && invoke(hash, ped.as_ptr(), args, &mut answer, 1) && answer & 0xff != 0
        };
        Ride::InVehicle { aiming: yes(IS_DOING_DRIVEBY, 2) || yes(IS_AIM_CAM_ACTIVE, 0) }
    }
}

fn scope_view(n: Natives) -> bool {
    const AIM_THROUGH_SCOPE: u64 = 0xB491_3DED_09CE_CB3A;
    let (Some(on_thread), Some(exists), Some(invoke)) = (n.on_script_thread, n.exists, n.invoke) else {
        return false;
    };
    let mut result = 0u64;
    // SAFETY: this camera query takes no arguments and returns a single cell.
    unsafe {
        on_thread() && exists(AIM_THROUGH_SCOPE)
            && invoke(AIM_THROUGH_SCOPE, [0u64].as_ptr(), 0, &mut result, 1)
            && result & 0xff != 0
    }
}

fn sample_vehicle() {
    let Some(natives) = with_host(|h| h.natives) else {
        return;
    };
    let begin = Instant::now();
    let ride = ask_game(natives);
    match ride {
        Ride::InVehicle { .. } => game::set_native_vehicle(true),
        // A slow answer may be out of date: never take "on foot" from it.
        Ride::OnFoot if begin.elapsed() <= SAMPLE_FOR => game::set_native_vehicle(false),
        _ => {}
    }
    *VEHICLE_AIM.lock().unwrap_or_else(PoisonError::into_inner) =
        Some((begin, ride == Ride::InVehicle { aiming: true }));
}

fn vehicle_aim(now: Instant) -> bool {
    VEHICLE_AIM
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_some_and(|(at, aiming)| aiming && now.saturating_duration_since(at) <= SAMPLE_FOR)
}

// --- Callbacks ---

unsafe extern "C" fn tick(_user: usize, _frame: u32, _dt: f64, player_ready: bool) {
    let _ = catch_unwind(|| {
        if stopping() || DISABLED.load(Ordering::Acquire) {
            return;
        }
        handle_actions();
        if menu::is_open() {
            with_host(|h| {
                if let Some(block) = h.input.block_title {
                    // SAFETY: the host lends the function until shutdown, for the script thread.
                    unsafe { block(h.input.ctx, abi::BLOCK_KEYBOARD | abi::BLOCK_ALL_PAD) };
                }
            });
        }
        PLAYER_READY.store(player_ready, Ordering::Release);
        if player_ready && !STARTED.swap(true, Ordering::AcqRel) {
            start_threads();
        }
        let focused = player_ready && window_focused();
        let settings = config::current();
        gyro::set_scope_view(focused && settings.enabled && settings.r2_assist()
            && settings.r2_freeze_mode == config::FreezeMode::ScopedWeapons
            && !menu::is_open() && with_host(|h| h.natives).is_some_and(scope_view));
        if focused {
            sample_vehicle();
        }
    });
}

unsafe extern "C" fn on_key(_user: usize, vk: u8, down: bool, repeats: u16, modifiers: u8) -> bool {
    catch_unwind(|| running() && down && menu::on_key(vk, repeats, modifiers)).unwrap_or(false)
}

unsafe extern "C" fn on_gamepad(_user: usize, slot: u32, connected: bool, pad: *mut abi::Pad) -> u32 {
    if pad.is_null() || !running() {
        return 0;
    }
    // SAFETY: the host lends the pad for the call.
    let pad = unsafe { &mut *pad };
    catch_unwind(AssertUnwindSafe(|| pad::on_gamepad(slot, connected, pad))).unwrap_or(0)
}

unsafe extern "C" fn overlay(_user: usize, surface: *const abi::Surface) {
    if surface.is_null() || !running() {
        return;
    }
    // SAFETY: the host lends the surface for the call.
    let surface = unsafe { &*surface };
    if surface.size as usize >= size_of::<abi::Surface>() {
        let _ = catch_unwind(AssertUnwindSafe(|| menu::draw(surface)));
    }
}

unsafe extern "C" fn shutdown(_user: usize) {
    let _ = catch_unwind(|| {
        STOPPING.store(true, Ordering::Release);
        let threads = std::mem::take(&mut *THREADS.lock().unwrap_or_else(PoisonError::into_inner));
        for thread in threads {
            let _ = thread.join();
        }
        // The threads are gone; loading the mod again starts new ones.
        STARTED.store(false, Ordering::Release);
        HOST_ACTIONS.store(false, Ordering::Release);
        ACTIONS.lock().unwrap_or_else(PoisonError::into_inner).clear();
        config::clear_host_binding();
        // Waits for calls under way; nothing reaches the host after this.
        *HOST.write().unwrap_or_else(PoisonError::into_inner) = None;
    });
}

fn start_threads() {
    let mut threads = THREADS.lock().unwrap_or_else(PoisonError::into_inner);
    for (name, run) in [("gyro-aim-pads", device::run as fn()), ("gyro-aim-game", watch_game as fn())] {
        match std::thread::Builder::new().name(name.into()).spawn(run) {
            Ok(thread) => threads.push(thread),
            Err(err) => {
                DISABLED.store(true, Ordering::Release);
                tracing::error!(%err, "GyroAim could not start {name}; disabled for this run");
            }
        }
    }
    drop(threads);
    update::start();
    tracing::info!("GyroAim started");
}

/// Follows the game's state and picks up edits to the remap rules.
fn watch_game() {
    let remap_ini = REMAP_INI.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let mut last_check = Instant::now();
    let mut last_probe = Instant::now();
    let mut driver_aim = game::DriverAim::default();
    let mut last_seen = None;
    while !stopping() {
        let now = Instant::now();
        if last_check.elapsed() >= Duration::from_secs(2) {
            last_check = now;
            if let Some(path) = &remap_ini {
                remap::reload_if_changed(path);
            }
            let (radio, probe) = remap::hud_settings();
            game::configure_hud(radio, probe);
        }
        let aiming = vehicle_aim(now);
        gyro::set_vehicle_aim(aiming);
        let settings = config::current();
        let (driving, blocked) = game::refresh_context(&mut driver_aim, settings.enabled && settings.driver_aim_priority);
        let ctx = gyro::game_ctx();
        let sniper = gyro::sniper_held();
        let seen = (driving, blocked, ctx.radio, ctx.wheel, aiming, sniper);
        if last_seen.replace(seen) != Some(seen) {
            tracing::info!(
                driving,
                blocked,
                radio = ctx.radio,
                wheel = ctx.wheel,
                vehicle_aim = aiming,
                sniper,
                "GyroAim context changed"
            );
        }
        if last_probe.elapsed() >= Duration::from_millis(250) {
            last_probe = now;
            game::probe_hud_changes();
        }
        steering::update_context(settings.steering, driving, blocked, now);
        std::thread::sleep(Duration::from_millis(4));
    }
}

// --- The camera ---

thread_local! {
    /// The camera block of each `look_pull` call under way on this thread.
    static CALLS: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
}

unsafe extern "C" fn before(_user: usize, regs: *mut u8) {
    // SAFETY: the host lends the registers for the call. RCX is lost by the time `after` runs.
    let block = if regs.is_null() { 0 } else { unsafe { regs.add(abi::REGS_RCX).cast::<u64>().read_unaligned() } };
    let _ = catch_unwind(|| CALLS.with(|c| c.borrow_mut().push(block)));
}

unsafe extern "C" fn after(_user: usize, _regs: *mut u8) {
    let _ = catch_unwind(|| {
        let block = CALLS.with(|c| c.borrow_mut().pop());
        if let Some(block) = block
            && running()
            && !DISABLED.load(Ordering::Acquire)
        {
            turn_camera(block);
        }
    });
}

/// Several cameras may ask within one game tick; they all get the same turn.
struct Latch {
    block: u64,
    at: Option<Instant>,
    ms: u32,
    angle: [f32; 2],
}

static LATCH: Mutex<Latch> = Mutex::new(Latch { block: 0, at: None, ms: 0, angle: [0.0; 2] });

impl Latch {
    /// The turn for `block`, taking new motion with `take` unless this tick already did.
    fn turn(&mut self, block: u64, active: bool, now: Instant, ms: u32, take: impl FnOnce() -> [f32; 2]) -> [f32; 2] {
        let since = self.at.map_or(Duration::MAX, |at| now.saturating_duration_since(at));
        let same_tick =
            since < Duration::from_micros(1_500) || (ms != 0 && ms == self.ms && since < Duration::from_millis(50));
        if !(active && self.block != 0 && self.block != block && same_tick) {
            // Motion from before aiming (or from a long gap) is taken and thrown away.
            let fresh = take();
            self.angle = if active && self.block != 0 && since <= STALE { fresh } else { [0.0; 2] };
            self.block = if active { block } else { 0 };
            self.at = Some(now);
            self.ms = ms;
        }
        self.angle
    }
}

fn turn_camera(block: u64) {
    if !HOOK_FIRED.swap(true, Ordering::AcqRel) {
        tracing::info!("GyroAim look_pull hook fired (camera loop active)");
    }
    if !game::ptr_ok(block) {
        return;
    }
    let camera = (|| {
        let count = read_u32(block + 0x34c)?;
        let scale = read_f32::<2>(block + 0x20)?;
        let zoom = read_f32::<2>(block + 0x30)?;
        let angle = read_f32::<2>(block)?;
        (count != 0 && scale != [0.0; 2] && zoom != [0.0; 2]).then_some((zoom, angle))
    })();
    let ms = game::engine_time_ms();
    let active = camera.is_some() && PLAYER_READY.load(Ordering::Acquire) && game::camera_active();
    let now = Instant::now();
    let turn = LATCH.lock().unwrap_or_else(PoisonError::into_inner).turn(block, active, now, ms, device::take_gyro);
    let Some((zoom, [heading, pitch])) = camera else {
        return;
    };
    if turn == [0.0; 2] {
        return;
    }
    let zoom = zoom.map(|z| if (0.02..=2.0).contains(&z) { z } else { 1.0 });
    let angle = [heading - turn[0] * zoom[0], pitch + turn[1] * zoom[1]];
    if !angle.iter().all(|a| a.is_finite()) {
        return;
    }
    // Only the two angles, and the nine bytes that say the player is looking around.
    let mut angles = [0u8; 8];
    angles[..4].copy_from_slice(&angle[0].to_le_bytes());
    angles[4..].copy_from_slice(&angle[1].to_le_bytes());
    let mut activity = [0u8; 9];
    activity[..4].copy_from_slice(&1.0f32.to_le_bytes());
    activity[4..8].copy_from_slice(&ms.to_le_bytes());
    activity[8] = 1;
    if !write_game(block, &angles) || !write_game(block + 0x8c, &activity) {
        DISABLED.store(true, Ordering::Release);
        tracing::error!("GyroAim could not write to the camera; disabled for this run");
    } else if !CAMERA_MOVED.swap(true, Ordering::AcqRel) {
        tracing::info!("GyroAim first camera update");
    }
}

// --- Entry ---

/// `name` beside the mod when it exists there, else in the mod's data folder
/// (which updates of the mod leave alone).
fn ini_path(host: &Host, name: &str) -> PathBuf {
    let beside = Path::new(&host.mod_dir).join(name);
    if !host.mod_dir.is_empty() && beside.is_file() { beside } else { Path::new(&host.data_dir).join(name) }
}

fn supported(host: &Host) -> Result<(), &'static str> {
    let base = host.title_base;
    if host.timestamp != game::BUILD_TIMESTAMP || host.image_size < game::MIN_IMAGE_SIZE || !game::ptr_ok(base as u64) {
        return Err("this is not GTA VI build 1.0.2.1");
    }
    let (Some(read), Some(_), Some(_), Some(_)) =
        (host.memory.read, host.memory.write, host.input.pad_state, host.input.window_focused)
    else {
        return Err("PengVIn lacks a needed function");
    };
    let mut bytes = [0u8; LOOK_PULL_PROLOGUE.len()];
    // SAFETY: reads as many bytes as `bytes` has; the host checks the address.
    if !unsafe { read(base + LOOK_PULL_RVA, bytes.as_mut_ptr(), bytes.len()) } || bytes != LOOK_PULL_PROLOGUE {
        return Err("the camera function is not where it should be");
    }
    Ok(())
}

/// Called once by PengVIn before the game starts. `false` leaves the mod out.
///
/// # Safety
/// `host` and `callbacks` must be null or what PengVIn passes to a mod.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pengvin_mod_entry(host: *const c_void, callbacks: *mut Callbacks) -> bool {
    catch_unwind(|| unsafe { enter(host, callbacks) }).unwrap_or(false)
}

fn refuse(why: &str) -> bool {
    tracing::error!("GyroAim is not starting: {why}");
    *HOST.write().unwrap_or_else(PoisonError::into_inner) = None;
    false
}

unsafe fn enter(raw: *const c_void, callbacks: *mut Callbacks) -> bool {
    // SAFETY: the caller promises both are null or valid; the size field says how far they go.
    let Some(host) = (unsafe { Host::from_raw(raw) }) else {
        return false;
    };
    if callbacks.is_null() || (unsafe { (&raw const (*callbacks).size).read() } as usize) < size_of::<Callbacks>() {
        return false;
    }
    STOPPING.store(false, Ordering::Release);
    DISABLED.store(false, Ordering::Release);
    ACTIONS.lock().unwrap_or_else(PoisonError::into_inner).clear();
    *HOST.write().unwrap_or_else(PoisonError::into_inner) = Some(host.clone());
    let _ = tracing_subscriber::fmt()
        .with_writer(HostLog)
        .without_time()
        .with_level(false)
        .with_target(false)
        .with_ansi(false)
        .try_init();
    if let Err(why) = supported(&host) {
        return refuse(why);
    }
    let settings_ini = ini_path(&host, "GyroAim.ini");
    let (_, first_start) = config::Settings::load_ini(&settings_ini);
    let settings = config::register_pengvin(&host, first_start);
    register_actions(&host, &settings);
    let remap_ini = ini_path(&host, "GyroRemap.ini");
    remap::load(&remap_ini);
    let (radio, probe) = remap::hud_settings();
    game::configure_hud(radio, probe);
    *REMAP_INI.lock().unwrap_or_else(PoisonError::into_inner) = Some(remap_ini);

    // SAFETY: `before` / `after` follow the host's hook signature and never unwind.
    let staged = host.hooks.stage_entry.is_some_and(|stage| unsafe {
        stage(
            host.hooks.ctx,
            host.title_base + LOOK_PULL_RVA,
            LOOK_PULL_PROLOGUE.as_ptr(),
            LOOK_PULL_PROLOGUE.len(),
            Some(before),
            Some(after),
            0,
            std::ptr::null(),
        )
    });
    if !staged {
        return refuse("PengVIn refused the camera hook");
    }
    game::set_title_base(host.title_base);
    // SAFETY: checked above to be big enough.
    unsafe {
        (*callbacks).user = 0;
        (*callbacks).tick = Some(tick);
        (*callbacks).overlay = Some(overlay);
        (*callbacks).on_key = Some(on_key);
        (*callbacks).on_gamepad = Some(on_gamepad);
        (*callbacks).shutdown = Some(shutdown);
    }
    tracing::info!(
        enabled = settings.enabled,
        activation = ?settings.activation,
        driving = ?settings.driving,
        space = ?settings.space,
        steering = settings.steering,
        menu_key = %config::format_vk(settings.menu_hotkey()),
        settings = %settings_ini.display(),
        "GyroAim {} ready",
        update::CURRENT
    );
    true
}
