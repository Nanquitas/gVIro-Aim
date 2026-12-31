// SPDX-License-Identifier: GPL-3.0-or-later
//! Raw reports of the 2026 Steam Controller: motion, grips and trackpads, which
//! PengVIn does not pass on. PengVIn itself handles its sticks and buttons.
//!
//! Button bits, report sizes and timestamps match PengVIn's own reader and
//! Linux `drivers/hid/hid-steam.c`; the trackpad and motion offsets follow
//! SDL's `SDL_hidapi_steam_triton.c`.

use std::time::Duration;

/// Feature report that turns the raw gyro and accelerometer on: "set settings",
/// setting 48 (IMU mode) = raw accelerometer (8) + raw gyro (16).
pub const ENABLE_IMU: [u8; 6] = [1, 0x87, 3, 48, 8 | 16, 0];

const FULL_SCALE_DPS: f32 = 2000.0;
const FULL_SCALE_G: f32 = 2.0;

/// `(report bit, SDL gamepad button)` of everything PengVIn leaves out.
const EXTRA_BUTTONS: [(u32, u32); 7] = [
    (4, 15),  // quick access
    (7, 16),  // R4
    (17, 17), // L4
    (8, 18),  // R5
    (18, 19), // L5
    (26, 20), // left trackpad click
    (22, 21), // right trackpad click
];
const LEFT_PAD_TOUCH: u32 = 1 << 25;
const RIGHT_PAD_TOUCH: u32 = 1 << 21;
const RIGHT_STICK_TOUCH: u32 = 1 << 20;

/// Hardware timestamp of a Triton state report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SteamTimestamp {
    /// `0x42` / `0x45`: wrapping 32-bit 1 us counter at offset 30.
    Us32(u32),
    /// `0x47`: wrapping 16-bit 32 us tick counter at offset 32.
    Ticks32Us16(u16),
}

impl SteamTimestamp {
    pub fn of(report: &[u8]) -> Option<Self> {
        match (*report.first()?, report.len()) {
            (0x42, 54..) | (0x45, 46..) => {
                Some(Self::Us32(u32::from_le_bytes([report[30], report[31], report[32], report[33]])))
            }
            (0x47, 46..) => Some(Self::Ticks32Us16(u16::from_le_bytes([report[32], report[33]]))),
            _ => None,
        }
    }
}

/// Converts Steam Controller 2 wrapping timestamps into monotonic nanoseconds
/// so each report integrates its own hardware interval.
#[derive(Default)]
pub struct SteamClock {
    last_us32: Option<u32>,
    last_tick16: Option<u16>,
    accum_ns: u64,
    last_delta_ns: Option<u64>,
}

impl SteamClock {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Interval between the two most recent reports, for tilt's gyro fusion.
    pub fn delta(&self) -> Option<Duration> {
        self.last_delta_ns.map(Duration::from_nanos)
    }

    /// Whether the last report repeated the previous hardware timestamp: the
    /// controller's motion clock is standing still. A Steam Controller whose
    /// IMU is off or asleep keeps sending its last sample and timestamp, so
    /// this is what gives a stopped IMU away.
    pub fn stalled(&self) -> bool {
        self.last_delta_ns == Some(0)
    }

    pub fn advance(&mut self, ts: SteamTimestamp) -> u64 {
        let delta_ns: Option<u64> = match ts {
            SteamTimestamp::Us32(raw) => {
                self.last_tick16 = None;
                let prev = self.last_us32.replace(raw);
                prev.map(|p| {
                    let dus = raw.wrapping_sub(p);
                    if dus <= 1_000_000 { u64::from(dus).saturating_mul(1_000) } else { 100_000_000 }
                })
            }
            SteamTimestamp::Ticks32Us16(raw) => {
                self.last_us32 = None;
                let prev = self.last_tick16.replace(raw);
                prev.map(|p| {
                    let dticks = raw.wrapping_sub(p);
                    let dus = u32::from(dticks).saturating_mul(32);
                    if dus <= 1_000_000 { u64::from(dus).saturating_mul(1_000) } else { 100_000_000 }
                })
            }
        };
        self.last_delta_ns = delta_ns;
        if let Some(dn) = delta_ns {
            self.accum_ns = self.accum_ns.saturating_add(dn);
        } else if self.accum_ns == 0 {
            self.accum_ns = 1_000_000;
        }
        self.accum_ns
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Report {
    /// SDL button bits.
    pub buttons: u32,
    /// Finger positions on the left and right trackpad, 0..=1 from the top left.
    pub pads: [Option<(f32, f32)>; 2],
    /// Right thumbstick capacitive touch, for ratcheting and steering recenter.
    pub touched: bool,
    /// Hardware timestamp of this report.
    pub ts: Option<SteamTimestamp>,
    /// `(gyro in degrees/s, acceleration in g)`; `None` while the sensors are off.
    pub imu: Option<([f32; 3], [f32; 3])>,
}

pub fn parse(data: &[u8]) -> Option<Report> {
    match (data.first()?, data.len()) {
        (0x42, 54) | (0x45 | 0x47, 46) => {}
        _ => return None,
    }
    let int = |at: usize| f32::from(i16::from_le_bytes([data[at], data[at + 1]]));
    let held = u32::from_le_bytes(data[2..6].try_into().ok()?);
    let buttons = EXTRA_BUTTONS.iter().filter(|(bit, _)| held & (1 << bit) != 0).fold(0, |all, (_, sdl)| all | 1 << sdl);
    let pad = |touch: u32, at: usize| {
        (held & touch != 0).then(|| ((int(at) / 65536.0 + 0.5).clamp(0.0, 1.0), (0.5 - int(at + 2) / 65536.0).clamp(0.0, 1.0)))
    };
    // X stays; the controller's Z is SDL's Y (up) and its Y points away from the player.
    let axes = |at: usize, scale: f32| [int(at), int(at + 4), -int(at + 2)].map(|v| v / 32768.0 * scale);
    let imu = data[34..46].iter().any(|&b| b != 0).then(|| (axes(40, FULL_SCALE_DPS), axes(34, FULL_SCALE_G)));
    Some(Report {
        buttons,
        pads: [pad(LEFT_PAD_TOUCH, 18), pad(RIGHT_PAD_TOUCH, 24)],
        touched: held & (RIGHT_STICK_TOUCH | RIGHT_PAD_TOUCH | LEFT_PAD_TOUCH) != 0,
        ts: SteamTimestamp::of(data),
        imu,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_grips_trackpads_and_motion() {
        let mut d = [0u8; 46];
        d[0] = 0x45;
        d[2..6].copy_from_slice(&((1u32 << 7) | (1 << 22) | RIGHT_PAD_TOUCH | 1).to_le_bytes());
        d[24..26].copy_from_slice(&16384i16.to_le_bytes());
        d[26..28].copy_from_slice(&16384i16.to_le_bytes());
        d[30..34].copy_from_slice(&4000u32.to_le_bytes());
        d[38..40].copy_from_slice(&16384i16.to_le_bytes()); // accel Z: 1 g, lying flat
        d[42..44].copy_from_slice(&(-16384i16).to_le_bytes()); // gyro Y
        let r = parse(&d).unwrap();
        assert_eq!(r.buttons, 1 << 16 | 1 << 21, "A is PengVIn's business");
        assert_eq!(r.pads, [None, Some((0.75, 0.25))]);
        assert!(r.touched);
        assert_eq!(r.ts, Some(SteamTimestamp::Us32(4000)));
        assert_eq!(r.imu, Some(([0.0, 0.0, 1000.0], [0.0, 1.0, 0.0])));
    }

    #[test]
    fn right_stick_touch_gates_ratcheting_without_trackpad_fingers() {
        let mut d = [0u8; 46];
        d[0] = 0x45;
        d[2..6].copy_from_slice(&RIGHT_STICK_TOUCH.to_le_bytes());
        let r = parse(&d).unwrap();
        assert!(r.touched, "right stick capacitive touch counts");
        assert_eq!(r.pads, [None, None]);
    }

    #[test]
    fn hardware_clock_advances_with_wrapping_timestamps() {
        let mut clock = SteamClock::default();
        assert_eq!(clock.delta(), None);
        assert_eq!(clock.advance(SteamTimestamp::Us32(1_000_000)), 1_000_000);
        assert_eq!(clock.delta(), None);
        assert_eq!(clock.advance(SteamTimestamp::Us32(1_004_000)), 5_000_000);
        assert_eq!(clock.delta(), Some(Duration::from_millis(4)));
        assert_eq!(clock.advance(SteamTimestamp::Ticks32Us16(u16::MAX - 9)), 5_000_000);
        assert_eq!(clock.delta(), None, "a clock switch gives no delta");
        assert_eq!(clock.advance(SteamTimestamp::Ticks32Us16(115)), 9_000_000);
        assert_eq!(clock.delta(), Some(Duration::from_millis(4)));
        assert_eq!(clock.advance(SteamTimestamp::Ticks32Us16(120)), 9_160_000);
        assert_eq!(clock.delta(), Some(Duration::from_micros(160)));
        clock.reset();
        assert_eq!(clock.delta(), None);
        assert_eq!(clock.advance(SteamTimestamp::Us32(0)), 1_000_000);
    }

    #[test]
    fn a_repeated_timestamp_is_a_stalled_clock() {
        let mut clock = SteamClock::default();
        clock.advance(SteamTimestamp::Us32(1000));
        assert!(!clock.stalled(), "the first report has nothing to compare with");
        clock.advance(SteamTimestamp::Us32(1004));
        assert!(!clock.stalled(), "the timestamp moved");
        clock.advance(SteamTimestamp::Us32(1004));
        assert!(clock.stalled(), "the same timestamp twice: the IMU is not running");
        clock.advance(SteamTimestamp::Us32(1008));
        assert!(!clock.stalled(), "the timestamp moved again");
        clock.advance(SteamTimestamp::Ticks32Us16(5));
        assert!(!clock.stalled(), "a clock switch says nothing");
    }

    #[test]
    fn sleeping_sensors_and_other_reports_give_no_motion() {
        let mut d = [0u8; 54];
        d[0] = 0x42;
        assert_eq!(parse(&d), Some(Report { ts: Some(SteamTimestamp::Us32(0)), ..Report::default() }));
        assert_eq!(parse(&d[..46]), None);
        assert_eq!(parse(&[0x79, 1]), None);
        assert_eq!(parse(&[]), None);
    }
}
