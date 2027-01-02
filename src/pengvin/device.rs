// SPDX-License-Identifier: GPL-3.0-or-later
//! The controller thread: reads motion and trackpads from every controller,
//! feeds aiming, tilt steering and the remap rules, and drives the overlay.

use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::evdev::{self, AbsInfo, Imu, MotionNode, Step, TouchNode};
use super::found::{self, Found};
use super::pad;
use super::steam::{self, SteamClock};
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
/// How long a Steam Controller's hardware timestamp must stand still before asking for its IMU again.
const IMU_STALL_BEFORE_ASK: Duration = Duration::from_millis(64);
/// How often to ask again while the hardware timestamp stands still.
const REWAKE_IMU_EVERY: Duration = Duration::from_millis(250);
/// How often to verify PengVIn still holds a `hid-steam` client node.
const STEAM_HOST_CHECK_EVERY: Duration = Duration::from_millis(200);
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

/// Standard IEEE CRC-32 with Sony DualShock 4 Bluetooth input seed byte (`0xA1`).
fn ds4_bt_crc32(report_without_crc: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFF_u32;
    let step = |mut c: u32, byte: u8| {
        c ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (c & 1).wrapping_neg();
            c = (c >> 1) ^ (0xEDB8_8320 & mask);
        }
        c
    };
    crc = step(crc, 0xA1);
    for &b in report_without_crc {
        crc = step(crc, b);
    }
    !crc
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ds4BtPacketStatus {
    Accept,
    DropShortOrNoHid,
    DropBadCrc,
}

/// Adaptive DS4 Bluetooth `0x11` validator matching `SDL_hidapi_ps4.c`: once at
/// least 3 valid CRC packets have been seen, corrupt packets are dropped;
/// third-party pads that never transmit a real CRC continue to work.
#[derive(Default)]
struct Ds4BtCrcFilter {
    valid_packets: u16,
    dropped: u64,
}

impl Ds4BtCrcFilter {
    fn check(&mut self, report: &[u8]) -> Ds4BtPacketStatus {
        if report.len() < 78 || (report[1] & 0x80) == 0 {
            return Ds4BtPacketStatus::DropShortOrNoHid;
        }
        let expected = u32::from_le_bytes([report[74], report[75], report[76], report[77]]);
        if ds4_bt_crc32(&report[..74]) == expected {
            self.valid_packets = self.valid_packets.saturating_add(1);
            Ds4BtPacketStatus::Accept
        } else {
            self.valid_packets = self.valid_packets.saturating_sub(1);
            if self.valid_packets >= 3 {
                self.dropped = self.dropped.saturating_add(1);
                Ds4BtPacketStatus::DropBadCrc
            } else {
                Ds4BtPacketStatus::Accept
            }
        }
    }
}

/// Evenly spaces timestamps across `count` reports drained in one non-blocking
/// read burst so host-clock fallback never concentrates the entire elapsed time
/// onto the first report and ~5 us onto the rest.
fn batch_timestamp(prev_batch_end: Option<Instant>, now: Instant, idx: usize, count: usize) -> Instant {
    if count <= 1 {
        return now;
    }
    let Some(prev) = prev_batch_end else {
        return now;
    };
    let span = now.saturating_duration_since(prev);
    if span.is_zero() || span >= Duration::from_millis(50) {
        return now;
    }
    let frac_ns = (span.as_nanos() * (idx as u128 + 1)) / (count as u128);
    prev + Duration::from_nanos(frac_ns as u64)
}

enum Raw {
    Sony {
        kind: Sony,
        bluetooth: bool,
        dongle: bool,
        crc: Ds4BtCrcFilter,
        warned_crc_drop: bool,
        warned_ts_fallback: bool,
        last_short_retry: Option<Instant>,
    },
    Steam {
        clock: SteamClock,
        asked: Option<Instant>,
        /// When the hardware timestamp was first seen standing still, if it is.
        stalled_since: Option<Instant>,
        warned_ts_fallback: bool,
        prev_imu: Option<Instant>,
    },
}

/// Which node last fed the tracker's timing state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum MotionSource {
    #[default]
    None,
    Raw,
    Evdev,
}

/// A finger as the remap rules want it: position from the top left, and which finger.
type Finger = Option<((f32, f32), u32)>;

struct Device {
    found: Found,
    id: u64,
    motion: Option<(Fd, MotionNode)>,
    touch: Option<(Fd, TouchNode)>,
    raw: Option<(Arc<Fd>, Raw)>,
    /// End of the last evdev/raw read burst, for even timestamp spacing.
    batch_ends: [Option<Instant>; 3],
    /// Last accepted raw HID motion report, for evdev suppression / fallback.
    last_raw_motion: Option<Instant>,
    motion_source: MotionSource,
    tracker: Tracker,
    tilt: Tilt,
    frame: TouchFrame,
    clicked: bool,
    /// Whether this controller's touchpad / thumbstick touch can be read at all.
    feels_touch: bool,
    /// Last check that PengVIn still holds a `hid-steam` client node.
    last_steam_host_check: Option<Instant>,
    /// Right thumbstick capacitive touch (Steam Controller).
    steam_touched: bool,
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
            if found.steam_client_group
                && !found.hidraw.as_deref().is_some_and(|path| {
                    // Exclude our own fd; only PengVIn holding the node keeps it attached.
                    found::pengvin_holds_hidraw_excluding(path, Some(fd.raw()))
                })
            {
                // PengVIn dropped the `hid-steam` client node between discovery
                // and open; releasing our fd lets hid-steam restore desktop mode.
                return None;
            }
            raw = Some((
                Arc::new(fd),
                Raw::Steam {
                    clock: SteamClock::default(),
                    asked: None,
                    stalled_since: None,
                    warned_ts_fallback: false,
                    prev_imu: None,
                },
            ));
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
            // Sony hidraw is opened read-only (`O_RDONLY`); raw reports are
            // preferred when streaming, with the kernel's evdev nodes kept as a
            // fallback when `/dev/hidraw*` is unavailable or silent.
            if let Some(kind) = found.sony()
                && let Some(fd) = open(found.hidraw.as_ref(), Access::Read, problems)
            {
                let dongle = found.product == 0x0ba0;
                let id = if kind == Sony::DualShock4 && found.bluetooth { 0x05 } else { kind.full_reports_feature() };
                if let Some(data) = feature(&fd, id) {
                    calibration = ImuCalibration::from_feature(kind, &data, found.bluetooth, dongle);
                }
                raw = Some((
                    Arc::new(fd),
                    Raw::Sony {
                        kind,
                        bluetooth: found.bluetooth,
                        dongle,
                        crc: Ds4BtCrcFilter::default(),
                        warned_crc_drop: false,
                        warned_ts_fallback: false,
                        last_short_retry: None,
                    },
                ));
                problems.clear();
            }
        }
        if motion.is_none() && raw.is_none() {
            return None;
        }
        Some(Self {
            feels_touch: touch.is_some() || matches!(raw, Some((_, Raw::Sony { .. } | Raw::Steam { .. }))),
            steam_touched: false,
            found,
            id,
            motion,
            touch,
            raw,
            batch_ends: [None; 3],
            last_raw_motion: None,
            motion_source: MotionSource::None,
            last_steam_host_check: None,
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

    /// Whether raw HID has delivered motion recently enough to own the pipeline.
    fn raw_streaming(&self, now: Instant) -> bool {
        self.last_raw_motion.is_some_and(|t| now.saturating_duration_since(t) < QUIET)
    }

    /// Resets sensor timing when switching between hidraw and evdev so their
    /// incompatible clocks and hardware ticks are never interleaved.
    fn begin_motion(&mut self, source: MotionSource) {
        if self.motion_source != source {
            self.tracker.reset_timing();
            self.motion_source = source;
        }
    }

    /// Drains kernel events without feeding them while raw HID owns motion.
    fn drain_evdev(&mut self) {
        let mut buf = [0u8; evdev::EVENT_SIZE * 64];
        if let Some((fd, _)) = self.motion.as_ref() {
            let ok = drain_evdev_fd(fd, &mut buf);
            self.gone |= !ok;
        }
        if let Some((fd, _)) = self.touch.as_ref() {
            let ok = drain_evdev_fd(fd, &mut buf);
            self.gone |= !ok;
        }
    }

    /// Reads everything that has arrived. Raw HID wins while it streams; the
    /// kernel's evdev nodes are drained (discarded) then, and only fed after raw
    /// has been silent past the grace window.
    fn pump(&mut self, aim: (f32, bool, f32), now: Instant) {
        self.pump_raw(aim, now);
        if self.raw_streaming(now) {
            self.drain_evdev();
        } else {
            self.pump_touch(now);
            self.pump_motion(aim, now);
        }
    }

    fn pump_touch(&mut self, now: Instant) {
        let Some((fd, mut node)) = self.touch.take() else {
            return;
        };
        let height = f32::from(node.height());
        let mut prev = self.batch_ends[0];
        self.gone |= !read_all(&fd, &mut [0; evdev::EVENT_SIZE * 64], &mut prev, now, |bytes, _| {
            for event in evdev::events(bytes) {
                if let Step::Ready(frame) = node.feed(event) {
                    self.touched(frame, height, node.clicked());
                }
            }
        });
        self.batch_ends[0] = prev;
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

    fn pump_motion(&mut self, aim: (f32, bool, f32), now: Instant) {
        let Some((fd, mut node)) = self.motion.take() else {
            return;
        };
        let mut prev = self.batch_ends[1];
        let Some(reports) = read_reports(&fd, &mut [0; evdev::EVENT_SIZE * 64]) else {
            self.gone = true;
            self.motion = Some((fd, node));
            return;
        };
        let mut events = Vec::new();
        for report in &reports {
            events.extend(evdev::events(report));
        }
        let newest_at = events.iter().map(|e| e.at_us).max().unwrap_or(0);
        let mut samples: Vec<(Imu, Instant)> = Vec::new();
        for event in events {
            match node.feed(event) {
                Step::Ready(imu) => {
                    // Space timestamps per completed SYN_REPORT sample, not per
                    // read(): hid-nintendo packs 3 IMU samples into one read().
                    let at = if newest_at > 0 && newest_at >= event.at_us {
                        let lag_us = newest_at - event.at_us;
                        if lag_us < 50_000 { now.checked_sub(Duration::from_micros(lag_us)).unwrap_or(now) } else { now }
                    } else {
                        now
                    };
                    samples.push((imu, at));
                }
                Step::Lost => {
                    if let Some(axes) = motion_axes(&fd) {
                        node.resync(axes);
                    }
                }
                Step::None => {}
            }
        }
        let count = samples.len();
        if count > 0 {
            let kernel_clock = samples.iter().any(|(_, at)| *at != now);
            let mut last = prev.unwrap_or(samples[0].1);
            for (idx, (imu, at)) in samples.into_iter().enumerate() {
                let sample_now = if kernel_clock { at.max(last) } else { batch_timestamp(prev, now, idx, count) };
                last = sample_now;
                self.begin_motion(MotionSource::Evdev);
                self.sample(imu, aim, sample_now);
            }
            prev = Some(now);
        }
        self.batch_ends[1] = prev;
        self.motion = Some((fd, node));
    }

    fn sample(&mut self, imu: Imu, (l2, r3, r2): (f32, bool, f32), now: Instant) {
        // Without a touch sensor to feel, "only while touching" would switch aiming off for good.
        let touched = !self.feels_touch || self.steam_touched || self.frame.points.iter().any(Option::is_some);
        let motion = self.tracker.sample_sdl_with_context(
            imu.gyro_dps.map(f32::to_radians),
            Some(imu.accel_g.map(|g| g * GRAVITY)),
            imu.sensor_ns,
            l2,
            r3,
            SampleContext { r2, ..SampleContext::from_globals(touched) },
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

    /// Returns `true` when this device produced at least one accepted motion report.
    fn pump_raw(&mut self, aim: (f32, bool, f32), now: Instant) -> bool {
        let Some((fd, mut raw)) = self.raw.take() else {
            return false;
        };
        let mut prev = self.batch_ends[2];
        let mut active = false;
        self.gone |= !read_all(&fd, &mut [0; 256], &mut prev, now, |report, sample_now| match &mut raw {
            Raw::Sony {
                kind,
                bluetooth,
                dongle,
                crc,
                warned_crc_drop,
                warned_ts_fallback,
                last_short_retry,
            } => {
                if *dongle && report.len() >= 64 && report[0] == 0x01 && report[31] & 0x04 != 0 {
                    return; // the adapter is on, but no controller is connected to it
                }
                // Retry switching Bluetooth pads to full sensor reports if they still send short 0x01.
                if *bluetooth && report.first() == Some(&0x01) {
                    if last_short_retry.is_none_or(|t| sample_now.saturating_duration_since(t) >= Duration::from_secs(2))
                    {
                        *last_short_retry = Some(sample_now);
                        let id = if *kind == Sony::DualShock4 { 0x05 } else { kind.full_reports_feature() };
                        let mut data = [0u8; 64];
                        data[0] = id;
                        // SAFETY: the request says how long `data` is.
                        let _ = unsafe { fd.ioctl(sys::ioc(3, b'H', HIDIOCGFEATURE, data.len()), &mut data) };
                        self.tracker.reset_timing();
                    }
                    return;
                }
                if *kind == Sony::DualShock4 && *bluetooth && report.first() == Some(&0x11) {
                    match crc.check(report) {
                        Ds4BtPacketStatus::Accept => {}
                        Ds4BtPacketStatus::DropBadCrc => {
                            if !*warned_crc_drop && crc.dropped > 0 {
                                *warned_crc_drop = true;
                                tracing::warn!(
                                    pad = %self.name(),
                                    dropped = crc.dropped,
                                    "GyroAim dropped corrupt DualShock 4 Bluetooth reports (CRC-32 mismatch)"
                                );
                            }
                            return;
                        }
                        Ds4BtPacketStatus::DropShortOrNoHid => return,
                    }
                }
                if self.sony_report(*kind, *bluetooth, report, aim, sample_now) {
                    active = true;
                }
                if !*warned_ts_fallback
                    && let Some(warn) = self.tracker.take_ts_fallback_warning()
                {
                    *warned_ts_fallback = true;
                    tracing::warn!(pad = %self.name(), "{warn}");
                }
            }
            Raw::Steam { clock, asked, stalled_since, warned_ts_fallback, prev_imu } => {
                let Some(r) = steam::parse(report) else {
                    return;
                };
                self.steam_report(&r);
                if let Some((gyro_dps, accel_g)) = r.imu {
                    let sensor_ns = r.ts.map_or(0, |ts| clock.advance(ts));
                    let dt_s = steam_dt_s(clock.delta(), prev_imu.map(|t| sample_now.saturating_duration_since(t)));
                    *prev_imu = Some(sample_now);
                    active = true;
                    self.begin_motion(MotionSource::Raw);
                    self.sample(Imu { gyro_dps, accel_g, sensor_ns, dt_s }, aim, sample_now);
                    if !*warned_ts_fallback
                        && let Some(warn) = self.tracker.take_ts_fallback_warning()
                    {
                        *warned_ts_fallback = true;
                        tracing::warn!(pad = %self.name(), "{warn}");
                    }
                    // With the IMU off, the controller keeps sending its last sample and timestamp:
                    // non-zero bytes, so `r.imu` is `Some` and the enable below never runs. A
                    // timestamp standing still gives it away; ask for the IMU again until it runs.
                    if r.ts.is_some() && clock.stalled() {
                        let since = *stalled_since.get_or_insert(sample_now);
                        if sample_now.saturating_duration_since(since) >= IMU_STALL_BEFORE_ASK {
                            ask_steam_imu(&fd, asked, sample_now, REWAKE_IMU_EVERY);
                        }
                    } else {
                        *stalled_since = None;
                    }
                } else {
                    ask_steam_imu(&fd, asked, sample_now, ASK_FOR_MOTION_EVERY);
                }
            }
        });
        self.batch_ends[2] = prev;
        self.raw = Some((fd, raw));
        if active {
            self.last_raw_motion = Some(now);
        }
        active
    }

    /// Returns `true` when this report fed motion into the tracker.
    fn sony_report(&mut self, kind: Sony, bluetooth: bool, report: &[u8], (l2, r3, _): (f32, bool, f32), now: Instant) -> bool {
        let (touch, clicked) = touchpad::parse_report(kind, report, bluetooth);
        if let Some(frame) = touch.as_slice().last() {
            self.touched(*frame, if kind == Sony::DualSense { 1080.0 } else { 943.0 }, clicked);
        }
        self.clicked = clicked;
        if gyro::has_sony_sensor_layout(kind, report, bluetooth) {
            self.begin_motion(MotionSource::Raw);
        }
        let (motion, imu) =
            self.tracker.sample_sony_full(kind, report, bluetooth, l2, r3, self.frame.points.iter().any(Option::is_some), now);
        if let Some((gyro_dps, accel_g, dt_s)) = imu {
            self.steer(gyro_dps, accel_g, dt_s, now);
            self.record(motion, now);
            true
        } else {
            false
        }
    }

    fn steam_report(&mut self, r: &steam::Report) {
        self.seen = Some(Instant::now());
        self.steam_touched = r.touched;
        self.buttons = r.buttons;
        for (finger, pad) in self.fingers.iter_mut().zip(r.pads) {
            *finger = pad.map(|at| (at, 0));
        }
        // A contact on each trackpad counts as two fingers for the recenter gesture.
        let point = |id: u8, at: Option<(f32, f32)>| {
            at.map(|(x, y)| TouchPoint { id, x: (x * f32::from(STEAM_PAD)) as u16, y: (y * f32::from(STEAM_PAD)) as u16 })
        };
        self.frame = TouchFrame { width: STEAM_PAD, points: [point(0, r.pads[0]), point(1, r.pads[1])] };
        self.clicked = r.buttons & (1 << 20 | 1 << 21) != 0;
    }
}

/// Reads everything waiting in `fd`, bounded so one busy device can't keep the
/// thread to itself; `None` once the device is gone.
fn read_reports(fd: &Fd, buf: &mut [u8]) -> Option<Vec<Vec<u8>>> {
    let mut reports: Vec<Vec<u8>> = Vec::new();
    for _ in 0..64 {
        match fd.read(buf) {
            Ok(0) if reports.is_empty() => return None,
            Ok(0) => break,
            Ok(n) => reports.push(buf[..n].to_vec()),
            Err(err) if !sys::would_block(&err) => {
                if reports.is_empty() {
                    return None;
                }
                break;
            }
            Err(_) => break,
        }
    }
    Some(reports)
}

/// Hands everything waiting in `fd` to `each`, spacing timestamps evenly across
/// the batch; `false` once the device is gone.
fn read_all(
    fd: &Fd,
    buf: &mut [u8],
    prev_batch_end: &mut Option<Instant>,
    now: Instant,
    mut each: impl FnMut(&[u8], Instant),
) -> bool {
    let Some(reports) = read_reports(fd, buf) else {
        return false;
    };
    let count = reports.len();
    if count == 0 {
        return true;
    }
    for (idx, report) in reports.iter().enumerate() {
        each(report, batch_timestamp(*prev_batch_end, now, idx, count));
    }
    *prev_batch_end = Some(now);
    true
}

/// Discards everything waiting in `fd`; `false` once the device is gone.
fn drain_evdev_fd(fd: &Fd, buf: &mut [u8]) -> bool {
    loop {
        match fd.read(buf) {
            Ok(0) => return false,
            Ok(_) => {}
            Err(err) if sys::would_block(&err) => return true,
            Err(_) => return false,
        }
    }
}

/// Per-report interval for Steam Controller tilt fusion, from the hardware
/// clock when available and clamped like Sony's sensor deltas.
fn steam_dt_s(hw: Option<Duration>, host: Option<Duration>) -> f32 {
    hw.or(host).unwrap_or_default().min(gyro::MAX_STEP).as_secs_f32()
}

/// Asks a Steam Controller to turn its IMU on (setting 48 = raw accelerometer
/// and gyro), at most once per `every`.
fn ask_steam_imu(fd: &Fd, asked: &mut Option<Instant>, now: Instant, every: Duration) -> bool {
    if asked.is_some_and(|at| now.saturating_duration_since(at) < every) {
        return false;
    }
    *asked = Some(now);
    let mut data = [0u8; 64];
    data[..steam::ENABLE_IMU.len()].copy_from_slice(&steam::ENABLE_IMU);
    // SAFETY: the request says how long `data` is.
    let _ = unsafe { fd.ioctl(sys::ioc(3, b'H', HIDIOCSFEATURE, data.len()), &mut data) };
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
    /// Drops departing devices' `STEAM_OUT` clones before `/proc/self/fd` is
    /// scanned for `hid-steam` client nodes.
    fn sync_steam_out(&self) {
        *STEAM_OUT.lock().unwrap_or_else(PoisonError::into_inner) = self
            .devices
            .iter()
            .filter(|d| d.found.steam() && d.seen.is_some())
            .filter_map(|d| d.raw.as_ref().map(|r| r.0.clone()))
            .collect();
    }

    fn rescan(&mut self) {
        self.devices.retain(|d| !d.gone);
        self.sync_steam_out();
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
        self.sync_steam_out();
    }

    /// Detaches `hid-steam` virtual client nodes once PengVIn lets go of them,
    /// excluding every fd GyroAim holds (device nodes and `STEAM_OUT` clones).
    fn check_steam_host_fds(&mut self, now: Instant) {
        let mut ours: Vec<i32> = self.devices.iter().flat_map(Device::fds).collect();
        ours.extend(STEAM_OUT.lock().unwrap_or_else(PoisonError::into_inner).iter().map(|fd| fd.raw()));
        for d in &mut self.devices {
            if !d.found.steam_client_group
                || d.last_steam_host_check.is_some_and(|t| now.saturating_duration_since(t) < STEAM_HOST_CHECK_EVERY)
            {
                continue;
            }
            d.last_steam_host_check = Some(now);
            if let Some(path) = d.found.hidraw.as_deref()
                && !found::pengvin_holds_hidraw_excluding_any(path, &ours)
            {
                d.gone = true;
            }
        }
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
            tracing::debug!(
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
        let aim = held.map_or((0.0, false, 0.0), |h| h.aim(gyro::game_ctx()));
        self.check_steam_host_fds(now);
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
        self.sync_steam_out();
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

    #[test]
    fn ds4_bt_crc_filter_drops_corrupt_packets_after_valid_stream_and_allows_clones() {
        let make_pkt = |seq: u8, valid_crc: bool| {
            let mut pkt = [0u8; 78];
            pkt[0] = 0x11;
            pkt[1] = 0x80;
            pkt[3] = seq;
            let crc = ds4_bt_crc32(&pkt[..74]);
            let stored = if valid_crc { crc } else { crc ^ 0xDEAD_BEEF };
            pkt[74..78].copy_from_slice(&stored.to_le_bytes());
            pkt
        };
        // Genuine / CRC-capable pad: after >=3 valid packets, corrupt packet is dropped.
        let mut f = Ds4BtCrcFilter::default();
        for seq in 1..=4 {
            assert_eq!(f.check(&make_pkt(seq, true)), Ds4BtPacketStatus::Accept);
        }
        assert_eq!(f.check(&make_pkt(5, false)), Ds4BtPacketStatus::DropBadCrc);
        assert_eq!(f.dropped, 1);

        // Clone that never computes real CRCs still passes as long as HID flag bit is set.
        let mut clone_f = Ds4BtCrcFilter::default();
        for seq in 1..=8 {
            assert_eq!(clone_f.check(&make_pkt(seq, false)), Ds4BtPacketStatus::Accept);
        }
        assert_eq!(clone_f.dropped, 0);

        // Short / non-HID Bluetooth packets are ignored.
        let mut short = [0u8; 78];
        short[0] = 0x11;
        short[1] = 0x00;
        assert_eq!(f.check(&short), Ds4BtPacketStatus::DropShortOrNoHid);
        assert_eq!(f.check(&short[..40]), Ds4BtPacketStatus::DropShortOrNoHid);
    }

    #[test]
    fn batch_timestamp_interpolates_evenly() {
        let t0 = Instant::now();
        let t1 = t0 + Duration::from_millis(8);
        assert_eq!(batch_timestamp(Some(t0), t1, 0, 4), t0 + Duration::from_millis(2));
        assert_eq!(batch_timestamp(Some(t0), t1, 1, 4), t0 + Duration::from_millis(4));
        assert_eq!(batch_timestamp(Some(t0), t1, 2, 4), t0 + Duration::from_millis(6));
        assert_eq!(batch_timestamp(Some(t0), t1, 3, 4), t1);
        assert_eq!(batch_timestamp(None, t1, 0, 4), t1);
        assert_eq!(batch_timestamp(Some(t0), t0 + Duration::from_secs(1), 0, 4), t0 + Duration::from_secs(1));
    }

    #[cfg(target_os = "linux")]
    fn test_device() -> Device {
        Device {
            found: Found::default(),
            id: 1,
            motion: None,
            touch: None,
            raw: None,
            batch_ends: [None; 3],
            last_raw_motion: None,
            motion_source: MotionSource::None,
            last_steam_host_check: None,
            tracker: Tracker::new(ImuCalibration::default(), Settings::default()),
            tilt: Tilt::from_settings(Settings::default()),
            frame: NO_TOUCH,
            clicked: false,
            feels_touch: true,
            steam_touched: false,
            buttons: 0,
            fingers: [None; 2],
            seen: None,
            gone: false,
        }
    }

    #[cfg(target_os = "linux")]
    fn evdev_bytes(at_us: u64, value: i32) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(evdev::EVENT_SIZE * 2);
        for (kind, code, val, ts) in [(3u16, 5u16, value, at_us), (0u16, 0u16, 0, at_us + 4000)] {
            bytes.extend(0u64.to_le_bytes());
            bytes.extend(ts.to_le_bytes());
            bytes.extend(kind.to_le_bytes());
            bytes.extend(code.to_le_bytes());
            bytes.extend(val.to_le_bytes());
        }
        bytes
    }

    #[cfg(target_os = "linux")]
    fn motion_node() -> MotionNode {
        let axes = std::array::from_fn(|i| AbsInfo { resolution: if i < 3 { 8192 } else { 1024 }, ..AbsInfo::default() });
        MotionNode::new(0x054c, axes).unwrap()
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn raw_active_suppresses_evdev_and_silent_raw_falls_back_with_timing_reset() {
        let path = std::env::temp_dir().join(format!("gyro-aim-evdev-{}.bin", std::process::id()));
        let now = Instant::now();

        let mut d = test_device();
        d.last_raw_motion = Some(now);
        d.motion_source = MotionSource::Raw;
        assert!(d.raw_streaming(now + QUIET - Duration::from_millis(1)));
        assert!(!d.raw_streaming(now + QUIET));

        // While raw HID is streaming, unread evdev events are drained and never
        // fed into the shared tracker (which would double-integrate motion).
        std::fs::write(&path, evdev_bytes(1000, 90 * 1024)).unwrap();
        d.motion = Some((Fd::open(&path, Access::Read).unwrap(), motion_node()));
        d.pump((0.0, false, 0.0), now);
        assert!(!d.tracker.timing_initialized(), "evdev must be discarded");
        assert_eq!(d.motion_source, MotionSource::Raw);
        let mut buf = [0u8; evdev::EVENT_SIZE * 4];
        assert_eq!(d.motion.as_ref().unwrap().0.read(&mut buf).unwrap(), 0, "evdev must be drained while raw is active");

        // After raw goes silent past the grace window, evdev takes over and the
        // tracker's sensor timing is reset before its first sample.
        d.gone = false;
        d.last_raw_motion = Some(now - QUIET - Duration::from_millis(1));
        d.motion = Some((Fd::open(&path, Access::Read).unwrap(), motion_node()));
        d.pump((0.0, false, 0.0), now);
        assert!(d.tracker.timing_initialized(), "evdev fallback must feed motion");
        assert_eq!(d.motion_source, MotionSource::Evdev);
        std::fs::remove_file(&path).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn sync_steam_out_drops_departing_client_handles() {
        let path = std::env::temp_dir().join(format!("gyro-aim-steam-out-{}.bin", std::process::id()));
        std::fs::write(&path, b"steam").unwrap();
        let fd1 = Arc::new(Fd::open(&path, Access::Read).unwrap());
        let fd2 = Arc::new(Fd::open(&path, Access::Read).unwrap());
        let now = Instant::now();
        let mut state = Loop::default();
        for (id, fd) in [(1, fd1.clone()), (2, fd2.clone())] {
            let mut d = test_device();
            d.id = id;
            d.found = Found {
                vendor: 0x28de,
                product: 0x1302,
                hidraw: Some(path.clone()),
                steam_client_group: true,
                ..Found::default()
            };
            d.raw = Some((
                fd,
                Raw::Steam {
                    clock: SteamClock::default(),
                    asked: None,
                    stalled_since: None,
                    warned_ts_fallback: false,
                    prev_imu: None,
                },
            ));
            d.seen = Some(now);
            state.devices.push(d);
        }
        state.sync_steam_out();
        assert_eq!(STEAM_OUT.lock().unwrap().len(), 2);
        assert_eq!(Arc::strong_count(&fd1), 3);

        state.devices[0].gone = true;
        state.devices.retain(|d| !d.gone);
        state.sync_steam_out();
        assert_eq!(STEAM_OUT.lock().unwrap().len(), 1);
        assert_eq!(Arc::strong_count(&fd1), 1, "the departing device's STEAM_OUT clone must be dropped before rescan");
        STEAM_OUT.lock().unwrap().clear();
        std::fs::remove_file(&path).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn steam_client_node_detaches_when_only_our_own_fd_remains() {
        let path = std::env::temp_dir().join(format!("gyro-aim-steam-detach-{}.hidraw", std::process::id()));
        std::fs::write(&path, b"steam").unwrap();
        let canonical = std::fs::canonicalize(&path).unwrap();
        let host_fd = Fd::open(&canonical, Access::Read).unwrap();
        let our_fd = Arc::new(Fd::open(&canonical, Access::Read).unwrap());
        let now = Instant::now();
        let mut state = Loop::default();
        let mut d = test_device();
        d.found = Found {
            vendor: 0x28de,
            product: 0x1302,
            hidraw: Some(canonical.clone()),
            steam_client_group: true,
            ..Found::default()
        };
        d.raw = Some((
            our_fd.clone(),
            Raw::Steam {
                clock: SteamClock::default(),
                asked: None,
                stalled_since: None,
                warned_ts_fallback: false,
                prev_imu: None,
            },
        ));
        state.devices.push(d);
        state.sync_steam_out();

        // With PengVIn's fd still open, the client node stays attached.
        state.check_steam_host_fds(now);
        assert!(!state.devices[0].gone, "host still holds the node");

        // Once PengVIn closes its fd, only our device and STEAM_OUT fds remain;
        // excluding all of them must detach the node.
        drop(host_fd);
        state.check_steam_host_fds(now + STEAM_HOST_CHECK_EVERY);
        assert!(state.devices[0].gone, "PengVIn dropped the client node");
        state.devices.retain(|d| !d.gone);
        state.sync_steam_out();
        assert_eq!(Arc::strong_count(&our_fd), 1);
        std::fs::remove_file(&canonical).unwrap();
    }

    #[test]
    fn steam_tilt_dt_uses_hardware_or_host_and_stays_clamped() {
        assert_eq!(steam_dt_s(Some(Duration::from_millis(4)), Some(Duration::from_millis(8))), 0.004);
        assert_eq!(steam_dt_s(None, Some(Duration::from_millis(8))), 0.008);
        assert_eq!(steam_dt_s(Some(Duration::from_millis(200)), None), gyro::MAX_STEP.as_secs_f32());
        assert_eq!(steam_dt_s(None, None), 0.0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn steam_imu_requests_are_throttled() {
        let path = std::env::temp_dir().join(format!("gyro-aim-steam-ask-{}.bin", std::process::id()));
        std::fs::write(&path, b"steam").unwrap();
        let fd = Fd::open(&path, Access::Both).unwrap();
        let now = Instant::now();
        let mut asked = None;
        assert!(ask_steam_imu(&fd, &mut asked, now, REWAKE_IMU_EVERY));
        assert!(!ask_steam_imu(&fd, &mut asked, now + Duration::from_millis(249), REWAKE_IMU_EVERY));
        assert!(ask_steam_imu(&fd, &mut asked, now + Duration::from_millis(250), REWAKE_IMU_EVERY));
        assert!(!ask_steam_imu(&fd, &mut asked, now + Duration::from_millis(499), REWAKE_IMU_EVERY));
        std::fs::remove_file(&path).unwrap();
    }

    /// A Steam Controller whose IMU is off keeps sending its last sample and
    /// timestamp: non-zero bytes, so `r.imu` is `Some`, and a timestamp that
    /// never moves. The raw reader must notice and ask for the IMU again.
    #[cfg(target_os = "linux")]
    #[test]
    fn steam_imu_with_a_frozen_timestamp_is_asked_for_again() {
        use std::io::Write as _;
        let path = std::env::temp_dir().join(format!("gyro-aim-steam-stall-{}.bin", std::process::id()));
        std::fs::write(&path, b"").unwrap();
        let t0 = Instant::now();
        let mut d = test_device();
        d.found = Found { vendor: 0x28de, product: 0x1302, hidraw: Some(path.clone()), ..Found::default() };
        d.raw = Some((
            Arc::new(Fd::open(&path, Access::Both).unwrap()),
            Raw::Steam {
                clock: SteamClock::default(),
                asked: None,
                stalled_since: None,
                warned_ts_fallback: false,
                prev_imu: None,
            },
        ));
        let mut send = |d: &mut Device, ts: u32, at: Instant| {
            let mut report = [0u8; 54];
            report[0] = 0x42;
            report[30..34].copy_from_slice(&ts.to_le_bytes());
            report[38..40].copy_from_slice(&16384i16.to_le_bytes()); // 1 g on Z: a non-zero IMU sample
            report[40..42].copy_from_slice(&100i16.to_le_bytes());
            std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(&report).unwrap();
            d.pump_raw((0.0, false, 0.0), at);
        };
        let asked = |d: &Device| match &d.raw.as_ref().unwrap().1 {
            Raw::Steam { asked, .. } => *asked,
            _ => unreachable!(),
        };

        // The timestamp moves: the IMU is running, nothing is asked.
        send(&mut d, 1_000, t0);
        send(&mut d, 1_004, t0 + Duration::from_millis(4));
        assert_eq!(asked(&d), None);

        // The timestamp stops: the IMU is off and keeps sending its last sample.
        send(&mut d, 1_004, t0 + Duration::from_millis(10));
        send(&mut d, 1_004, t0 + Duration::from_millis(73));
        assert_eq!(asked(&d), None, "not before the timestamp stood still for the whole window");
        send(&mut d, 1_004, t0 + Duration::from_millis(74));
        assert_eq!(asked(&d), Some(t0 + Duration::from_millis(74)), "asked once the timestamp stood still");
        send(&mut d, 1_004, t0 + Duration::from_millis(174));
        assert_eq!(asked(&d), Some(t0 + Duration::from_millis(74)), "not again before the interval");
        send(&mut d, 1_004, t0 + Duration::from_millis(324));
        assert_eq!(asked(&d), Some(t0 + Duration::from_millis(324)), "asked again while it stays still");

        // The timestamp runs again: no more asks, and a later stall starts over.
        send(&mut d, 1_200, t0 + Duration::from_millis(334));
        send(&mut d, 1_204, t0 + Duration::from_millis(338));
        assert_eq!(asked(&d), Some(t0 + Duration::from_millis(324)));
        send(&mut d, 1_204, t0 + Duration::from_millis(340));
        assert_eq!(asked(&d), Some(t0 + Duration::from_millis(324)), "the stall restarted, the window is fresh");
        assert!(!d.gone);
        std::fs::remove_file(&path).unwrap();
    }
}
