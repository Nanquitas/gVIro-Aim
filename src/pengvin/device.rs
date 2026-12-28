// SPDX-License-Identifier: GPL-3.0-or-later
//! The controller thread: reads motion and trackpads from every controller,
//! feeds aiming, tilt steering and the remap rules, and drives the overlay.

use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::evdev::{self, AbsInfo, Imu, MotionNode, Step, TouchNode};
use super::found::{self, Found};
use super::pad;
use super::steam;
use super::sys::{self, Access, Fd, PollFd};
use super::{stopping, with_host};
use crate::config::{self, Settings};
use crate::gyro::{ImuCalibration, Motion, SampleContext, Sony, Tracker};
use crate::remap::{self, MAX_TOUCHPADS};
use crate::steering::{self, Tilt};
use crate::touchpad::{self, TouchFrame, TouchPackets, TouchPoint};
use crate::{gyro, input, trackpad_haptics};

const SCAN_EVERY: Duration = Duration::from_secs(2);
const STEP_EVERY: Duration = Duration::from_micros(3_500);
const WAIT_MS: i32 = 4;
const QUIET: Duration = Duration::from_millis(250);
/// How often to ask a Steam Controller for motion while it sends none.
const ASK_FOR_MOTION_EVERY: Duration = Duration::from_secs(3);
const GRAVITY: f32 = 9.80665;
/// Width and height given to the Steam Controller's trackpads.
const STEAM_PAD: u16 = 1000;

const HIDIOCGFEATURE: u8 = 0x07;
const HIDIOCSFEATURE: u8 = 0x06;

/// What the camera hook takes from: one entry per controller that sends motion.
struct Slot {
    id: u64,
    vendor: u16,
    name: String,
    last: Instant,
    motion: Option<Motion>,
}

static SLOTS: LazyLock<Mutex<Vec<Slot>>> = LazyLock::new(Mutex::default);
/// Steam Controllers that take haptic reports.
static STEAM_OUT: Mutex<Vec<Arc<Fd>>> = Mutex::new(Vec::new());

fn slots() -> MutexGuard<'static, Vec<Slot>> {
    SLOTS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// PengVIn's glyph family of a controller (see `abi::Input::pad_vendor`).
fn family(vendor: u16) -> u8 {
    match vendor {
        0x054c => 2,
        0x057e => 3,
        _ => 0,
    }
}

/// The controller the player holds: with several sending motion (a handheld's own
/// sensor next to a separate pad), the one that looks like the game's pad 1.
fn active(slots: &[Slot], wanted: u8, now: Instant) -> Option<usize> {
    let live = |s: &Slot| now.saturating_duration_since(s.last) < QUIET;
    slots
        .iter()
        .position(|s| live(s) && family(s.vendor) == wanted)
        .or_else(|| slots.iter().position(live))
}

fn wanted_family() -> u8 {
    // SAFETY: the host lends the function until shutdown.
    with_host(|h| h.input.pad_vendor.map(|f| unsafe { f(0) })).flatten().unwrap_or(0)
}

/// Takes the turn since the last call, from the controller in use. The others are
/// emptied too, so switching never replays old motion.
pub fn take_gyro() -> [f32; 2] {
    let wanted = wanted_family();
    let now = Instant::now();
    let mut slots = slots();
    let chosen = active(&slots, wanted, now);
    let mut out = [0.0; 2];
    for (i, slot) in slots.iter_mut().enumerate() {
        if let Some(motion) = slot.motion.as_mut() {
            let angle = motion.drain(now);
            if Some(i) == chosen {
                out = angle;
            }
        }
    }
    out
}

/// Adds what one report turned to what the camera has not taken yet.
pub fn record(id: u64, vendor: u16, name: impl FnOnce() -> String, motion: Option<Motion>, now: Instant) {
    let mut slots = slots();
    let at = slots.iter().position(|s| s.id == id).unwrap_or_else(|| {
        slots.push(Slot { id, vendor, name: name(), last: now, motion: None });
        slots.len() - 1
    });
    slots[at].last = now;
    Motion::record(&mut slots[at].motion, motion);
}

/// Name of the controller in use, for the overlay.
pub fn connected_summary() -> String {
    let wanted = wanted_family();
    let slots = slots();
    active(&slots, wanted, Instant::now()).map_or_else(|| "None".into(), |i| slots[i].name.clone())
}

/// Sends a haptic report to every Steam Controller; `false` when none took it.
pub fn write_steam(report: &[u8]) -> bool {
    let out: Vec<Arc<Fd>> = STEAM_OUT.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let mut sent = false;
    for fd in out {
        sent |= fd.write(report).is_ok();
    }
    sent
}

enum Raw {
    Sony { kind: Sony, bluetooth: bool, dongle: bool },
    Steam { asked: Option<Instant>, last: Option<Instant> },
}

/// A finger as the remap rules want it: position from the top left, and which finger.
type Finger = Option<((f32, f32), u32)>;

struct Device {
    found: Found,
    id: u64,
    motion: Option<(Fd, MotionNode)>,
    touch: Option<(Fd, TouchNode)>,
    raw: Option<(Arc<Fd>, Raw)>,
    tracker: Tracker,
    tilt: Tilt,
    frame: TouchFrame,
    clicked: bool,
    /// Whether this controller's touchpad can be read at all.
    feels_touch: bool,
    /// Steam Controller buttons the game's pad has no room for.
    buttons: u32,
    fingers: [Finger; 2],
    seen: Option<Instant>,
    gone: bool,
}

const NO_TOUCH: TouchFrame = TouchFrame { width: 1, points: [None; 2] };

fn abs_info(fd: &Fd, axis: u16) -> Option<AbsInfo> {
    let mut info = AbsInfo::default();
    // SAFETY: EVIOCGABS fills one `input_absinfo`, which `info` is.
    unsafe { fd.ioctl(sys::ioc(2, b'E', 0x40 + axis as u8, size_of::<AbsInfo>()), &mut info) }.ok()?;
    Some(info)
}

fn motion_axes(fd: &Fd) -> Option<[AbsInfo; 6]> {
    let mut axes = [AbsInfo::default(); 6];
    for (i, axis) in axes.iter_mut().enumerate() {
        *axis = abs_info(fd, i as u16)?;
    }
    Some(axes)
}

fn feature(fd: &Fd, id: u8) -> Option<[u8; 64]> {
    let mut data = [0u8; 64];
    data[0] = id;
    // SAFETY: the request says how long `data` is.
    unsafe { fd.ioctl(sys::ioc(3, b'H', HIDIOCGFEATURE, data.len()), &mut data) }.ok()?;
    Some(data)
}

/// Opens a node and says why when that fails.
fn open(path: Option<&PathBuf>, access: Access, problems: &mut Vec<String>) -> Option<Fd> {
    let path = path?;
    match Fd::open(path, access) {
        Ok(fd) => Some(fd),
        Err(err) => {
            problems.push(format!("{}: {err}", path.display()));
            None
        }
    }
}

impl Device {
    fn open(found: Found, id: u64, settings: Settings, problems: &mut Vec<String>) -> Option<Self> {
        let mut calibration = ImuCalibration::default();
        let (mut motion, mut touch, mut raw) = (None, None, None);
        if found.steam() {
            let fd = open(found.hidraw.as_ref(), Access::Both, problems)?;
            raw = Some((Arc::new(fd), Raw::Steam { asked: None, last: None }));
        } else {
            motion = open(found.motion.as_ref(), Access::Read, problems).and_then(|fd| {
                let node = motion_axes(&fd).and_then(|axes| MotionNode::new(found.vendor, axes));
                if node.is_none() {
                    problems.push("the motion sensor does not say its units".into());
                }
                Some((fd, node?))
            });
            touch = open(found.touchpad.as_ref(), Access::Read, problems).and_then(|fd| {
                let (x, y) = (abs_info(&fd, evdev::ABS_MT_POSITION_X)?, abs_info(&fd, evdev::ABS_MT_POSITION_Y)?);
                Some((fd, TouchNode::new(x, y)))
            });
            // The kernel's nodes are enough when both open; the raw reports hold both too.
            if let Some(kind) = found.sony()
                && (motion.is_none() || touch.is_none())
                && let Some(fd) = open(found.hidraw.as_ref(), Access::Both, problems)
            {
                let dongle = found.product == 0x0ba0;
                let id = if kind == Sony::DualShock4 && found.bluetooth { 0x05 } else { kind.full_reports_feature() };
                if let Some(data) = feature(&fd, id) {
                    calibration = ImuCalibration::from_feature(kind, &data, found.bluetooth, dongle);
                }
                raw = Some((Arc::new(fd), Raw::Sony { kind, bluetooth: found.bluetooth, dongle }));
                problems.clear();
                (motion, touch) = (None, None);
            }
        }
        if motion.is_none() && raw.is_none() {
            return None;
        }
        Some(Self {
            feels_touch: touch.is_some() || matches!(raw, Some((_, Raw::Sony { .. }))),
            found,
            id,
            motion,
            touch,
            raw,
            tracker: Tracker::new(calibration, settings),
            tilt: Tilt::from_settings(settings),
            frame: NO_TOUCH,
            clicked: false,
            buttons: 0,
            fingers: [None; 2],
            seen: None,
            gone: false,
        })
    }

    fn name(&self) -> String {
        match (self.found.sony(), self.found.product) {
            (Some(_), 0x0df2) => "DualSense Edge".into(),
            (Some(kind), _) => kind.name().into(),
            _ if self.found.steam() => "Steam Controller".into(),
            _ => self.found.name.trim_end_matches(" Motion Sensors").trim_end_matches(" IMU").into(),
        }
    }

    fn fds(&self) -> impl Iterator<Item = i32> + use<> {
        [self.motion.as_ref().map(|m| m.0.raw()), self.touch.as_ref().map(|t| t.0.raw()), self.raw.as_ref().map(|r| r.0.raw())]
            .into_iter()
            .flatten()
    }

    /// Reads everything that has arrived.
    fn pump(&mut self, aim: (f32, bool), now: Instant) {
        self.pump_touch();
        self.pump_motion(aim, now);
        self.pump_raw(aim, now);
    }

    fn pump_touch(&mut self) {
        let Some((fd, mut node)) = self.touch.take() else {
            return;
        };
        let height = f32::from(node.height());
        self.gone |= !read_all(&fd, &mut [0; evdev::EVENT_SIZE * 64], |bytes| {
            for event in evdev::events(bytes) {
                if let Step::Ready(frame) = node.feed(event) {
                    self.touched(frame, height, node.clicked());
                }
            }
        });
        self.touch = Some((fd, node));
    }

    fn touched(&mut self, frame: TouchFrame, height: f32, clicked: bool) {
        self.frame = frame;
        self.clicked = clicked;
        let width = f32::from(frame.width.max(1));
        self.fingers[0] = frame.points.iter().flatten().next().map(|p| {
            (((f32::from(p.x) / width).min(1.0), (f32::from(p.y) / height).min(1.0)), u32::from(p.id))
        });
    }

    fn pump_motion(&mut self, aim: (f32, bool), now: Instant) {
        let Some((fd, mut node)) = self.motion.take() else {
            return;
        };
        self.gone |= !read_all(&fd, &mut [0; evdev::EVENT_SIZE * 64], |bytes| {
            for event in evdev::events(bytes) {
                match node.feed(event) {
                    Step::Ready(imu) => self.sample(imu, aim, now),
                    Step::Lost => {
                        if let Some(axes) = motion_axes(&fd) {
                            node.resync(axes);
                        }
                    }
                    Step::None => {}
                }
            }
        });
        self.motion = Some((fd, node));
    }

    fn sample(&mut self, imu: Imu, (l2, r3): (f32, bool), now: Instant) {
        // Without a touchpad to feel, "only while touching" would switch aiming off for good.
        let touched = !self.feels_touch || self.frame.points.iter().any(Option::is_some);
        let motion = self.tracker.sample_sdl_with_context(
            imu.gyro_dps.map(f32::to_radians),
            Some(imu.accel_g.map(|g| g * GRAVITY)),
            imu.sensor_ns,
            l2,
            r3,
            SampleContext::from_globals(touched),
            now,
        );
        let steady = self.tracker.without_drift(imu.gyro_dps);
        self.steer(steady, imu.accel_g, imu.dt_s, now);
        self.record(motion, now);
    }

    fn steer(&mut self, gyro_dps: [f32; 3], accel_g: [f32; 3], dt_s: f32, now: Instant) {
        self.tilt.update(self.id, gyro_dps, accel_g, dt_s, &TouchPackets::one(self.frame), self.clicked, now);
    }

    fn record(&mut self, motion: Option<Motion>, now: Instant) {
        self.seen = Some(now);
        record(self.id, self.found.vendor, || self.name(), motion, now);
    }

    fn pump_raw(&mut self, aim: (f32, bool), now: Instant) {
        let Some((fd, mut raw)) = self.raw.take() else {
            return;
        };
        // One read gives one report.
        self.gone |= !read_all(&fd, &mut [0; 256], |report| match &mut raw {
            Raw::Sony { kind, bluetooth, dongle } => self.sony_report(*kind, *bluetooth, *dongle, report, aim, now),
            Raw::Steam { asked, last } => {
                let Some(r) = steam::parse(report) else {
                    return;
                };
                self.steam_report(&r);
                if let Some((gyro_dps, accel_g)) = r.imu {
                    let dt_s = last.map_or(0.0, |t| now.saturating_duration_since(t).as_secs_f32());
                    *last = Some(now);
                    self.sample(Imu { gyro_dps, accel_g, sensor_ns: 0, dt_s }, aim, now);
                } else if asked.is_none_or(|t| now.saturating_duration_since(t) >= ASK_FOR_MOTION_EVERY) {
                    *asked = Some(now);
                    let mut data = [0u8; 64];
                    data[..steam::ENABLE_IMU.len()].copy_from_slice(&steam::ENABLE_IMU);
                    // SAFETY: the request says how long `data` is.
                    let _ = unsafe { fd.ioctl(sys::ioc(3, b'H', HIDIOCSFEATURE, data.len()), &mut data) };
                }
            }
        });
        self.raw = Some((fd, raw));
    }

    fn sony_report(&mut self, kind: Sony, bluetooth: bool, dongle: bool, report: &[u8], (l2, r3): (f32, bool), now: Instant) {
        if dongle && report.len() >= 64 && report[0] == 0x01 && report[31] & 0x04 != 0 {
            return; // the adapter is on, but no controller is connected to it
        }
        let (touch, clicked) = touchpad::parse_report(kind, report, bluetooth);
        if let Some(frame) = touch.as_slice().last() {
            self.touched(*frame, if kind == Sony::DualSense { 1080.0 } else { 943.0 }, clicked);
        }
        self.clicked = clicked;
        let (motion, imu) =
            self.tracker.sample_sony_full(kind, report, bluetooth, l2, r3, self.frame.points.iter().any(Option::is_some), now);
        if let Some((gyro_dps, accel_g, dt_s)) = imu {
            self.steer(gyro_dps, accel_g, dt_s, now);
            self.record(motion, now);
        }
    }

    fn steam_report(&mut self, r: &steam::Report) {
        self.seen = Some(Instant::now());
        self.buttons = r.buttons;
        for (finger, pad) in self.fingers.iter_mut().zip(r.pads) {
            *finger = pad.map(|at| (at, 0));
        }
        // A finger on each trackpad counts as two fingers, so tapping both recentres steering.
        let point = |id: u8, at: Option<(f32, f32)>| {
            at.map(|(x, y)| TouchPoint { id, x: (x * f32::from(STEAM_PAD)) as u16, y: (y * f32::from(STEAM_PAD)) as u16 })
        };
        self.frame = TouchFrame { width: STEAM_PAD, points: [point(0, r.pads[0]), point(1, r.pads[1])] };
        self.clicked = r.buttons & (1 << 20 | 1 << 21) != 0;
    }
}

/// Hands everything waiting in `fd` to `each`; `false` once the device is gone.
fn read_all(fd: &Fd, buf: &mut [u8], mut each: impl FnMut(&[u8])) -> bool {
    // Bounded, so one very busy device can't keep the thread to itself.
    for _ in 0..64 {
        match fd.read(buf) {
            Ok(0) => return false,
            Ok(n) => each(&buf[..n]),
            Err(err) => return sys::would_block(&err),
        }
    }
    true
}

fn forget(device: &Device) {
    steering::forget(device.id);
    slots().retain(|s| s.id != device.id);
    tracing::info!(pad = device.name(), "GyroAim controller disconnected");
}

#[derive(Default)]
struct Loop {
    devices: Vec<Device>,
    next_id: u64,
    /// Controllers already complained about.
    refused: Vec<String>,
    fingers: [Option<(u64, u32)>; 2],
    last_input: (u32, u32),
    revision: u64,
    /// A Steam Controller has sent something.
    steam_seen: bool,
}

impl Loop {
    fn rescan(&mut self) {
        let all = found::discover(Path::new("/sys"), Path::new("/dev"));
        self.devices.retain(|d| {
            let keep = !d.gone && all.contains(&d.found);
            if !keep {
                forget(d);
            }
            keep
        });
        self.refused.retain(|key| all.iter().any(|f| f.key == *key));
        for found in all {
            if self.devices.iter().any(|d| d.found.key == found.key) {
                continue;
            }
            self.next_id += 1;
            let mut problems = Vec::new();
            let (key, label) = (found.key.clone(), found.name.clone());
            let device = Device::open(found, self.next_id, config::current(), &mut problems);
            if !problems.is_empty() && !self.refused.contains(&key) {
                self.refused.push(key);
                tracing::warn!(pad = label, "GyroAim could not open everything: {} (see Troubleshooting in the README)", problems.join("; "));
            }
            if let Some(device) = device {
                tracing::info!(
                    pad = device.name(),
                    bluetooth = device.found.bluetooth,
                    raw = device.raw.is_some(),
                    touchpad = device.feels_touch || device.found.steam(),
                    "GyroAim connected controller"
                );
                self.devices.push(device);
            }
        }
        // Not for the puck alone: the default rule also hides a Sony touchpad's click.
        if !self.steam_seen && self.devices.iter().any(|d| d.found.steam() && d.seen.is_some()) {
            self.steam_seen = true;
            remap::steam_controller_connected();
        }
        *STEAM_OUT.lock().unwrap_or_else(PoisonError::into_inner) = self
            .devices
            .iter()
            .filter(|d| d.found.steam() && d.seen.is_some())
            .filter_map(|d| d.raw.as_ref().map(|r| r.0.clone()))
            .collect();
    }

    fn apply_settings(&mut self) {
        let revision = config::revision();
        if revision != self.revision {
            self.revision = revision;
            let settings = config::current();
            for d in &mut self.devices {
                d.tracker.set_settings(settings);
                d.tilt.set_settings(settings);
            }
        }
    }

    /// Everything that runs on a clock rather than per report.
    fn step(&mut self, held: Option<pad::Held>, now: Instant) {
        let held = held.unwrap_or_default();
        input::publish(input::Source::PengVIn, 0, held.menu_buttons());
        crate::menu::step(now);

        let mut buttons = held.sdl_buttons();
        let mut touch = 0u32;
        let mut xy = [(0.5f32, 0.5f32); MAX_TOUCHPADS as usize];
        let mut fingers = [None; 2];
        for d in self.devices.iter().filter(|d| d.seen.is_some_and(|t| now.saturating_duration_since(t) < QUIET)) {
            buttons |= d.buttons;
            for (i, finger) in d.fingers.iter().enumerate() {
                if let Some((at, which)) = *finger {
                    touch |= 1 << i;
                    xy[i] = at;
                    fingers[i] = Some((d.id, which));
                }
            }
        }
        if self.last_input != (buttons, touch) {
            self.last_input = (buttons, touch);
            tracing::info!(
                buttons = %remap::describe_bits(buttons),
                touch = %remap::describe_bits(touch),
                "GyroAim input changed (btnN / touchN names for GyroRemap.ini)"
            );
        }
        let switched = (0..2)
            .filter(|&i| self.fingers[i].is_some() && fingers[i].is_some() && self.fingers[i] != fingers[i])
            .fold(0, |all, i| all | 1 << i);
        self.fingers = fingers;
        remap::publish_sdl(buttons, touch, xy, switched);
        remap::mouse_step(gyro::game_ctx());
        play_haptics();
    }

    fn turn(&mut self, last_step: &mut Instant) {
        let mut fds: Vec<PollFd> = self
            .devices
            .iter()
            .flat_map(Device::fds)
            .map(|fd| PollFd { fd, events: sys::POLLIN, revents: 0 })
            .collect();
        if fds.is_empty() {
            std::thread::sleep(Duration::from_millis(WAIT_MS as u64));
        } else {
            sys::poll(&mut fds, WAIT_MS);
        }
        let gone: Vec<i32> = fds.iter().filter(|f| f.revents & sys::POLLGONE != 0).map(|f| f.fd).collect();
        self.apply_settings();
        let now = Instant::now();
        let held = pad::read();
        let aim = held.map_or((0.0, false), |h| h.aim(gyro::game_ctx()));
        for d in &mut self.devices {
            d.pump(aim, now);
            d.gone |= d.fds().any(|fd| gone.contains(&fd));
        }
        self.devices.retain(|d| {
            if d.gone {
                forget(d);
            }
            !d.gone
        });
        if now.saturating_duration_since(*last_step) >= STEP_EVERY {
            *last_step = now;
            self.step(held, now);
        }
    }
}

fn play_haptics() {
    for pulse in remap::take_haptic() {
        let mode = remap::haptic_mode();
        // 0 = trackpad actuators (rumble if they are not reachable), 1 = rumble, 2 = both.
        let sent = mode != 1 && trackpad_haptics::send(pulse.side, pulse.click, pulse.strength);
        if remap::wants_rumble(mode, pulse.click, sent && trackpad_haptics::working()) {
            let (low, high) = remap::rumble_levels(&pulse);
            with_host(|h| {
                if let Some(more) = h.input_more
                    && let Some(rumble) = more.rumble
                {
                    // SAFETY: the host lends the function until shutdown, for any thread.
                    unsafe { rumble(more.ctx, 0, low, high, pulse.ms) };
                }
            });
        }
    }
}

/// Runs until shutdown.
pub fn run() {
    let mut state = Loop::default();
    let mut last_scan: Option<Instant> = None;
    let mut last_step = Instant::now();
    while !stopping() {
        if last_scan.is_none_or(|t| t.elapsed() >= SCAN_EVERY) {
            last_scan = Some(Instant::now());
            state.rescan();
        }
        state.turn(&mut last_step);
    }
    STEAM_OUT.lock().unwrap_or_else(PoisonError::into_inner).clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motion_comes_from_the_pad_the_game_uses() {
        let now = Instant::now();
        let slot = |id, vendor, last| Slot { id, vendor, name: String::new(), last, motion: None };
        // A handheld's own sensor was found first; the player uses a DualSense.
        let mut slots = vec![slot(1, 0x28de, now), slot(2, 0x054c, now)];
        assert_eq!(active(&slots, 2, now), Some(1));
        assert_eq!(active(&slots, 0, now), Some(0));
        assert_eq!(active(&slots, 1, now), Some(0), "nothing matches: the first that sends");
        slots[1].last = now - Duration::from_secs(1);
        assert_eq!(active(&slots, 2, now), Some(0), "a silent pad is never chosen");
        assert_eq!(active(&[], 2, now), None);
    }
}
