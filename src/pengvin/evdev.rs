// SPDX-License-Identifier: GPL-3.0-or-later
//! Decodes the kernel's input events: motion sensors and Sony touchpads.
//! No system calls here, so all of it can be tested anywhere.

use crate::touchpad::{TouchFrame, TouchPoint};

pub const EVENT_SIZE: usize = 24;
const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_ABS: u16 = 3;
const EV_MSC: u16 = 4;
const SYN_REPORT: u16 = 0;
const SYN_DROPPED: u16 = 3;
const MSC_TIMESTAMP: u16 = 5;
const BTN_LEFT: u16 = 0x110;
pub const ABS_MT_SLOT: u16 = 0x2f;
pub const ABS_MT_POSITION_X: u16 = 0x35;
pub const ABS_MT_POSITION_Y: u16 = 0x36;
const ABS_MT_TRACKING_ID: u16 = 0x39;

const NINTENDO: u16 = 0x057e;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    /// When the kernel got it, in microseconds.
    pub at_us: u64,
    pub kind: u16,
    pub code: u16,
    pub value: i32,
}

/// Splits what `read` returned into events.
pub fn events(bytes: &[u8]) -> impl Iterator<Item = Event> + '_ {
    bytes.chunks_exact(EVENT_SIZE).map(|e| {
        let long = |at: usize| i64::from_le_bytes(e[at..at + 8].try_into().unwrap());
        Event {
            at_us: (long(0).max(0) as u64).wrapping_mul(1_000_000).wrapping_add(long(8).max(0) as u64),
            kind: u16::from_le_bytes([e[16], e[17]]),
            code: u16::from_le_bytes([e[18], e[19]]),
            value: i32::from_le_bytes(e[20..24].try_into().unwrap()),
        }
    })
}

/// `struct input_absinfo`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct AbsInfo {
    pub value: i32,
    pub minimum: i32,
    pub maximum: i32,
    pub fuzz: i32,
    pub flat: i32,
    pub resolution: i32,
}

/// What an event completed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step<T> {
    None,
    Ready(T),
    /// Events were lost: ask the kernel for the current state again.
    Lost,
}

/// One motion report in SDL's axes: X right, Y up out of the pad, Z towards the player.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Imu {
    pub gyro_dps: [f32; 3],
    pub accel_g: [f32; 3],
    /// Never 0, only ever compared with the previous report's.
    pub sensor_ns: u64,
    /// Seconds since the previous report.
    pub dt_s: f32,
}

/// The six axes of a motion sensor node: units per g, then units per degree/s.
pub struct MotionNode {
    vendor: u16,
    value: [i32; 6],
    scale: [f32; 6],
    tick: Option<u32>,
    prev_tick: Option<u32>,
    prev_at: Option<u64>,
    clock_us: u64,
    lost: bool,
}

impl MotionNode {
    /// `None` when the kernel does not say what the numbers mean.
    pub fn new(vendor: u16, axes: [AbsInfo; 6]) -> Option<Self> {
        axes.iter().all(|a| a.resolution > 0).then(|| Self {
            vendor,
            value: axes.map(|a| a.value),
            scale: axes.map(|a| 1.0 / a.resolution as f32),
            tick: None,
            prev_tick: None,
            prev_at: None,
            clock_us: 1,
            lost: false,
        })
    }

    /// Takes over the axes' current values after lost events.
    pub fn resync(&mut self, axes: [AbsInfo; 6]) {
        self.value = axes.map(|a| a.value);
        self.tick = None;
        self.prev_tick = None;
        self.prev_at = None;
    }

    pub fn feed(&mut self, e: Event) -> Step<Imu> {
        if e.kind == EV_SYN && e.code == SYN_DROPPED {
            self.lost = true;
            return Step::None;
        }
        let report = e.kind == EV_SYN && e.code == SYN_REPORT;
        if self.lost {
            // The rest of this report is incomplete too.
            self.lost = !report;
            return if report { Step::Lost } else { Step::None };
        }
        match (e.kind, e.code) {
            (EV_ABS, 0..=5) => self.value[usize::from(e.code)] = e.value,
            (EV_MSC, MSC_TIMESTAMP) => self.tick = Some(e.value as u32),
            _ if report => return Step::Ready(self.finish(e.at_us)),
            _ => {}
        }
        Step::None
    }

    fn finish(&mut self, at_us: u64) -> Imu {
        // The sensor's own microsecond clock when there is one (it wraps), else the kernel's.
        let step = match (self.tick, self.prev_tick, self.prev_at) {
            (Some(now), Some(before), _) => u64::from(now.wrapping_sub(before)),
            (None, None, Some(before)) => at_us.saturating_sub(before),
            _ => 0,
        };
        self.prev_tick = self.tick;
        self.prev_at = Some(at_us);
        self.clock_us = self.clock_us.wrapping_add(step);
        let v: [f32; 6] = std::array::from_fn(|i| self.value[i] as f32 * self.scale[i]);
        Imu {
            accel_g: to_sdl_axes(self.vendor, [v[0], v[1], v[2]]),
            gyro_dps: to_sdl_axes(self.vendor, [v[3], v[4], v[5]]),
            sensor_ns: self.clock_us.wrapping_mul(1000),
            dt_s: step as f32 * 1e-6,
        }
    }
}

/// Sony's and Valve's kernel drivers already use SDL's axes. Nintendo's has X
/// towards the triggers, Y to the left and Z up.
fn to_sdl_axes(vendor: u16, [x, y, z]: [f32; 3]) -> [f32; 3] {
    if vendor == NINTENDO { [-y, z, -x] } else { [x, y, z] }
}

/// The fingers on a Sony touchpad.
pub struct TouchNode {
    slot: usize,
    fingers: [Finger; 2],
    size: (i32, i32),
    clicked: bool,
    lost: bool,
}

#[derive(Clone, Copy, Default)]
struct Finger {
    id: Option<u8>,
    x: i32,
    y: i32,
}

impl TouchNode {
    pub fn new(x: AbsInfo, y: AbsInfo) -> Self {
        Self {
            slot: 0,
            fingers: [Finger::default(); 2],
            size: (x.maximum.max(1), y.maximum.max(1)),
            clicked: false,
            lost: false,
        }
    }

    pub fn clicked(&self) -> bool {
        self.clicked
    }

    pub fn feed(&mut self, e: Event) -> Step<TouchFrame> {
        if e.kind == EV_SYN && e.code == SYN_DROPPED {
            self.lost = true;
            return Step::None;
        }
        let report = e.kind == EV_SYN && e.code == SYN_REPORT;
        if self.lost {
            if report {
                // Forget the fingers: they come back with their next movement.
                (self.lost, self.clicked, self.fingers) = (false, false, [Finger::default(); 2]);
                return Step::Ready(self.frame());
            }
            return Step::None;
        }
        match (e.kind, e.code) {
            (EV_ABS, ABS_MT_SLOT) => self.slot = e.value.max(0) as usize,
            (EV_ABS, code) => {
                if let Some(finger) = self.fingers.get_mut(self.slot) {
                    match code {
                        ABS_MT_TRACKING_ID => finger.id = (e.value >= 0).then_some((e.value & 0x7f) as u8),
                        ABS_MT_POSITION_X => finger.x = e.value,
                        ABS_MT_POSITION_Y => finger.y = e.value,
                        _ => {}
                    }
                }
            }
            (EV_KEY, BTN_LEFT) => self.clicked = e.value != 0,
            _ if report => return Step::Ready(self.frame()),
            _ => {}
        }
        Step::None
    }

    fn frame(&self) -> TouchFrame {
        let clamp = |v: i32| v.clamp(0, i32::from(u16::MAX)) as u16;
        TouchFrame {
            width: clamp(self.size.0),
            points: self.fingers.map(|f| f.id.map(|id| TouchPoint { id, x: clamp(f.x), y: clamp(f.y) })),
        }
    }

    pub fn height(&self) -> u16 {
        self.size.1.clamp(1, i32::from(u16::MAX)) as u16
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(kind: u16, code: u16, value: i32) -> Event {
        Event { at_us: 0, kind, code, value }
    }
    const SYN: Event = Event { at_us: 0, kind: EV_SYN, code: SYN_REPORT, value: 0 };

    fn axes() -> [AbsInfo; 6] {
        std::array::from_fn(|i| AbsInfo { resolution: if i < 3 { 8192 } else { 1024 }, ..AbsInfo::default() })
    }

    #[test]
    fn reads_raw_events() {
        let mut bytes = Vec::new();
        bytes.extend(2i64.to_le_bytes());
        bytes.extend(5i64.to_le_bytes());
        bytes.extend(3u16.to_le_bytes());
        bytes.extend(4u16.to_le_bytes());
        bytes.extend((-7i32).to_le_bytes());
        bytes.extend([0; 5]); // a cut-off event is ignored
        let all: Vec<Event> = events(&bytes).collect();
        assert_eq!(all, [Event { at_us: 2_000_005, kind: 3, code: 4, value: -7 }]);
    }

    #[test]
    fn motion_scales_keeps_unchanged_axes_and_follows_the_wrapping_clock() {
        let mut m = MotionNode::new(0x054c, axes()).unwrap();
        m.feed(ev(EV_ABS, 2, 8192));
        m.feed(ev(EV_ABS, 5, 90 * 1024));
        m.feed(ev(EV_MSC, MSC_TIMESTAMP, -2000));
        let Step::Ready(first) = m.feed(SYN) else { panic!() };
        assert_eq!((first.accel_g, first.gyro_dps, first.dt_s), ([0.0, 0.0, 1.0], [0.0, 0.0, 90.0], 0.0));
        m.feed(ev(EV_MSC, MSC_TIMESTAMP, 2000));
        let Step::Ready(next) = m.feed(SYN) else { panic!() };
        assert_eq!(next.gyro_dps, [0.0, 0.0, 90.0]);
        assert_eq!(next.sensor_ns - first.sensor_ns, 4_000_000);
        assert!((next.dt_s - 0.004).abs() < 1e-7);
    }

    #[test]
    fn motion_without_a_sensor_clock_uses_the_event_time() {
        let mut m = MotionNode::new(0x28de, axes()).unwrap();
        m.feed(Event { at_us: 1_000, ..SYN });
        let Step::Ready(next) = m.feed(Event { at_us: 5_000, ..SYN }) else { panic!() };
        assert!((next.dt_s - 0.004).abs() < 1e-7);
    }

    #[test]
    fn motion_asks_for_a_resync_after_lost_events() {
        let mut m = MotionNode::new(0x054c, axes()).unwrap();
        assert_eq!(m.feed(ev(EV_SYN, SYN_DROPPED, 0)), Step::None);
        assert_eq!(m.feed(ev(EV_ABS, 3, 5)), Step::None);
        assert_eq!(m.feed(SYN), Step::Lost);
        m.resync(axes());
        let Step::Ready(s) = m.feed(SYN) else { panic!() };
        assert_eq!((s.gyro_dps, s.dt_s), ([0.0; 3], 0.0));
    }

    #[test]
    fn unknown_units_are_refused_and_nintendo_axes_are_turned() {
        assert!(MotionNode::new(0x054c, [AbsInfo::default(); 6]).is_none());
        // Lying flat, gravity pushes back along "up": Z for Nintendo, Y for SDL.
        assert_eq!(to_sdl_axes(NINTENDO, [0.0, 0.0, 1.0]), [0.0, 1.0, 0.0]);
        assert_eq!(to_sdl_axes(NINTENDO, [1.0, 2.0, 3.0]), [-2.0, 3.0, -1.0]);
    }

    #[test]
    fn touchpad_follows_two_fingers_and_the_click() {
        let size = |m| AbsInfo { maximum: m, ..AbsInfo::default() };
        let mut t = TouchNode::new(size(1919), size(1079));
        for (code, value) in [(ABS_MT_SLOT, 0), (ABS_MT_TRACKING_ID, 300), (ABS_MT_POSITION_X, 960), (ABS_MT_POSITION_Y, 540)] {
            assert_eq!(t.feed(ev(EV_ABS, code, value)), Step::None);
        }
        t.feed(ev(EV_ABS, ABS_MT_SLOT, 1));
        t.feed(ev(EV_ABS, ABS_MT_TRACKING_ID, 301));
        t.feed(ev(EV_KEY, BTN_LEFT, 1));
        let Step::Ready(f) = t.feed(SYN) else { panic!() };
        assert_eq!(f.points[0], Some(TouchPoint { id: 300u16 as u8 & 0x7f, x: 960, y: 540 }));
        assert!(f.points[1].is_some() && t.clicked());
        t.feed(ev(EV_ABS, ABS_MT_TRACKING_ID, -1));
        let Step::Ready(f) = t.feed(SYN) else { panic!() };
        assert!(f.points[0].is_some() && f.points[1].is_none());
    }
}
