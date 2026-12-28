// SPDX-License-Identifier: GPL-3.0-or-later
//! Raw reports of the 2026 Steam Controller: motion, grips and trackpads, which
//! PengVIn does not pass on. PengVIn itself handles its sticks and buttons.
//!
//! Button bits and report sizes match PengVIn's own reader; the trackpad and
//! motion offsets follow SDL's `SDL_hidapi_steam_triton.c`.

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

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Report {
    /// SDL button bits.
    pub buttons: u32,
    /// Finger positions on the left and right trackpad, 0..=1 from the top left.
    pub pads: [Option<(f32, f32)>; 2],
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
    Some(Report { buttons, pads: [pad(LEFT_PAD_TOUCH, 18), pad(RIGHT_PAD_TOUCH, 24)], imu })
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
        d[38..40].copy_from_slice(&16384i16.to_le_bytes()); // accel Z: 1 g, lying flat
        d[42..44].copy_from_slice(&(-16384i16).to_le_bytes()); // gyro Y
        let r = parse(&d).unwrap();
        assert_eq!(r.buttons, 1 << 16 | 1 << 21, "A is PengVIn's business");
        assert_eq!(r.pads, [None, Some((0.75, 0.25))]);
        assert_eq!(r.imu, Some(([0.0, 0.0, 1000.0], [0.0, 1.0, 0.0])));
    }

    #[test]
    fn sleeping_sensors_and_other_reports_give_no_motion() {
        let mut d = [0u8; 54];
        d[0] = 0x42;
        assert_eq!(parse(&d), Some(Report::default()));
        assert_eq!(parse(&d[..46]), None);
        assert_eq!(parse(&[0x79, 1]), None);
        assert_eq!(parse(&[]), None);
    }
}
