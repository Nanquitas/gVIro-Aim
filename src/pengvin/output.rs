// SPDX-License-Identifier: GPL-3.0-or-later
//! Keyboard keys and mouse for the remap rules. Keys go through PengVIn. It has
//! no way to move the mouse, so that is a virtual mouse of the kernel's, made
//! the first time a rule needs it.

use std::path::Path;
use std::sync::{Mutex, PoisonError};

use super::sys::{Access, Fd, ioc};
use super::with_host;

pub use super::window_focused as game_in_front;

/// `(set 1 scancode, extended)` to the Windows virtual key PengVIn takes.
fn virtual_key(scan: u16, extended: bool) -> Option<u8> {
    const ROWS: [(u16, &[u8]); 4] = [(2, b"1234567890"), (16, b"QWERTYUIOP"), (30, b"ASDFGHJKL"), (44, b"ZXCVBNM")];
    if extended {
        return match scan {
            72 => Some(0x26),
            75 => Some(0x25),
            77 => Some(0x27),
            80 => Some(0x28),
            _ => None,
        };
    }
    for (first, keys) in ROWS {
        // Letters and digits are their own virtual keys.
        if let Some(&key) = scan.checked_sub(first).and_then(|i| keys.get(usize::from(i))) {
            return Some(key);
        }
    }
    match scan {
        57 => Some(0x20),
        // PengVIn takes only the left / right versions of these three.
        42 => Some(0xA0),
        29 => Some(0xA2),
        56 => Some(0xA4),
        15 => Some(0x09),
        1 => Some(0x1B),
        28 => Some(0x0D),
        59..=68 => Some(0x70 + (scan - 59) as u8),
        87 | 88 => Some(0x7A + (scan - 87) as u8),
        _ => None,
    }
}

pub fn send_key(scan: u16, extended: bool, down: bool) {
    let Some(vk) = virtual_key(scan, extended) else {
        return;
    };
    with_host(|h| {
        if let Some(input) = h.input_ext
            && let Some(inject) = input.inject_key
        {
            // SAFETY: the host lends the function until shutdown.
            unsafe { inject(input.ctx, vk, down) };
        }
    });
}

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_REL: u16 = 2;
/// Left, right and middle button.
const BUTTONS: [u16; 3] = [0x110, 0x111, 0x112];

enum Mouse {
    Untried,
    Ready(Fd),
    Unavailable,
}

static MOUSE: Mutex<Mouse> = Mutex::new(Mouse::Untried);

/// `struct uinput_setup`.
#[repr(C)]
struct Setup {
    bus: u16,
    vendor: u16,
    product: u16,
    version: u16,
    name: [u8; 80],
    effects: u32,
}

fn create() -> std::io::Result<Fd> {
    let fd = Fd::open(Path::new("/dev/uinput"), Access::Write)?;
    let set = |nr: u8, value: u16| fd.ioctl_value(ioc(1, b'U', nr, 4), usize::from(value));
    set(100, EV_KEY)?;
    for button in BUTTONS {
        set(101, button)?;
    }
    set(100, EV_REL)?;
    set(102, 0)?;
    set(102, 1)?;
    let mut setup = Setup { bus: 0x06, vendor: 0, product: 0, version: 1, name: [0; 80], effects: 0 };
    let name = b"GyroAim trackpad mouse";
    setup.name[..name.len()].copy_from_slice(name);
    // SAFETY: the request carries the size of `Setup`.
    unsafe { fd.ioctl(ioc(1, b'U', 3, size_of::<Setup>()), &mut setup)? };
    fd.ioctl_value(ioc(0, b'U', 1, 0), 0)?;
    Ok(fd)
}

/// `struct input_event`s for `(type, code, value)`, ending with a report.
fn events(changes: &[(u16, u16, i32)]) -> Vec<u8> {
    let mut out = Vec::with_capacity((changes.len() + 1) * 24);
    for &(kind, code, value) in changes.iter().chain(&[(EV_SYN, 0, 0)]) {
        out.extend([0; 16]); // the kernel fills in the time
        out.extend(kind.to_le_bytes());
        out.extend(code.to_le_bytes());
        out.extend(value.to_le_bytes());
    }
    out
}

fn mouse(changes: &[(u16, u16, i32)]) {
    let mut mouse = MOUSE.lock().unwrap_or_else(PoisonError::into_inner);
    if matches!(*mouse, Mouse::Untried) {
        *mouse = match create() {
            Ok(fd) => {
                tracing::info!("GyroAim created a virtual mouse for the MOUSE / LMB / RMB / MMB rules");
                Mouse::Ready(fd)
            }
            Err(err) => {
                tracing::warn!(%err, "GyroAim can't use /dev/uinput, so MOUSE / LMB / RMB / MMB rules do nothing (see Troubleshooting in the README)");
                Mouse::Unavailable
            }
        };
    }
    if let Mouse::Ready(fd) = &*mouse {
        let _ = fd.write(&events(changes));
    }
}

pub fn send_mouse_button(which: u8, down: bool) {
    if let Some(&code) = BUTTONS.get(usize::from(which)) {
        mouse(&[(EV_KEY, code, i32::from(down))]);
    }
}

pub fn send_mouse_move(dx: i32, dy: i32) {
    mouse(&[(EV_REL, 0, dx), (EV_REL, 1, dy)]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scancodes_become_the_right_keys() {
        for (scan, extended, vk) in [
            (17, false, b'W'), (30, false, b'A'), (31, false, b'S'), (32, false, b'D'), (50, false, b'M'), (11, false, b'0'),
            (2, false, b'1'), (57, false, 0x20), (42, false, 0xA0), (62, false, 0x73), (68, false, 0x79), (87, false, 0x7A),
            (88, false, 0x7B), (72, true, 0x26), (80, true, 0x28),
        ] {
            assert_eq!(virtual_key(scan, extended), Some(vk), "scan {scan}");
        }
        assert_eq!(virtual_key(200, false), None);
    }

    #[test]
    fn every_key_a_rule_can_name_exists_here() {
        for (name, scan, extended) in crate::remap::KEYS {
            assert!(virtual_key(*scan, *extended).is_some(), "{name}");
        }
    }

    #[test]
    fn mouse_events_end_with_a_report() {
        assert_eq!(size_of::<Setup>(), 92);
        let bytes = events(&[(EV_REL, 0, -3)]);
        assert_eq!(bytes.len(), 48);
        assert_eq!(bytes[16..24], [2, 0, 0, 0, 0xfd, 0xff, 0xff, 0xff]);
        assert_eq!(bytes[40..48], [0; 8]);
    }
}
