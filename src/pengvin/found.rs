// SPDX-License-Identifier: GPL-3.0-or-later
//! Finds controllers with motion sensors by reading `/sys`, which needs no
//! permissions and does not open (or wake) any device.

use std::fs;
use std::path::{Path, PathBuf};

use crate::gyro::Sony;
use crate::trackpad_haptics::VALVE_VID;

const BUS_BLUETOOTH: u16 = 0x0005;
/// `hid-steam`'s virtual hidraw client group: opening its nodes bumps
/// `steam->client_opened` and unregisters the driver's evdev pad.
const HID_GROUP_STEAM: u32 = 0x0103;
const INPUT_PROP_ACCELEROMETER: u32 = 6;
const ABS_MT_POSITION_X: u32 = 0x35;
const ABS_MT_TRACKING_ID: u32 = 0x39;
/// X, Y, Z, RX, RY, RZ: accelerometer and gyro.
const SIX_AXES: u64 = 0b11_1111;

/// One controller and the device nodes that belong to it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// Same for every node of one controller: its serial (Bluetooth address) or port.
    pub key: String,
    pub name: String,
    pub vendor: u16,
    pub product: u16,
    pub bluetooth: bool,
    /// The kernel's motion sensor device.
    pub motion: Option<PathBuf>,
    /// The kernel's touchpad device.
    pub touchpad: Option<PathBuf>,
    /// The raw reports (only looked for on Sony pads and the 2026 Steam Controller).
    pub hidraw: Option<PathBuf>,
    /// A `hid-steam` client node: attach only while PengVIn itself holds it open.
    pub steam_client_group: bool,
}

impl Found {
    pub fn sony(&self) -> Option<Sony> {
        Sony::of(self.vendor, self.product)
    }

    pub fn steam(&self) -> bool {
        is_steam_controller(self.vendor, self.product)
    }

    /// Whether there is anything here to read motion from.
    fn usable(&self) -> bool {
        self.motion.is_some() || self.hidraw.is_some()
    }
}

/// The 2026 Steam Controller, by cable, Bluetooth or through its puck.
fn is_steam_controller(vendor: u16, product: u16) -> bool {
    vendor == VALVE_VID && matches!(product, 0x1302..=0x1305)
}

fn text(path: PathBuf) -> String {
    fs::read_to_string(path).map(|s| s.trim().to_string()).unwrap_or_default()
}

fn hex(path: PathBuf) -> Option<u16> {
    u16::from_str_radix(&text(path), 16).ok()
}

/// The lowest 64 bits of a sysfs bitmap (hex words, most significant first).
fn low_bits(map: &str) -> u64 {
    map.split_whitespace().last().and_then(|w| u64::from_str_radix(w, 16).ok()).unwrap_or(0)
}

fn nodes(class: PathBuf, prefix: &str) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = fs::read_dir(class)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path().join("device")))
        .filter(|(name, _)| name.starts_with(prefix))
        .collect();
    out.sort_by_key(|(name, _)| (name.len(), name.clone()));
    out
}

/// Whether an open fd in this process other than `exclude_fd` points to `dev_path`.
pub fn pengvin_holds_hidraw_excluding(dev_path: &Path, exclude_fd: Option<i32>) -> bool {
    match exclude_fd {
        Some(fd) => pengvin_holds_hidraw_excluding_any(dev_path, &[fd]),
        None => pengvin_holds_hidraw_excluding_any(dev_path, &[]),
    }
}

/// Whether an open fd in this process, other than `exclude_fds`, points to
/// `dev_path`. Used to tell PengVIn's own `hid-steam` client handle apart from
/// ours, so `client_opened` drops back to 0 on focus loss or idle puck slots.
pub fn pengvin_holds_hidraw_excluding_any(dev_path: &Path, exclude_fds: &[i32]) -> bool {
    let Ok(entries) = fs::read_dir("/proc/self/fd") else {
        return false;
    };
    for entry in entries.flatten() {
        let Ok(fd) = entry.file_name().to_string_lossy().parse::<i32>() else {
            continue;
        };
        if exclude_fds.contains(&fd) {
            continue;
        }
        if fs::read_link(entry.path()).is_ok_and(|link| link == dev_path) {
            return true;
        }
    }
    false
}

/// Whether this process already holds an open fd to `dev_path`.
pub fn pengvin_holds_hidraw(dev_path: &Path) -> bool {
    pengvin_holds_hidraw_excluding(dev_path, None)
}

/// Reads the USB `bInterfaceNumber` from an ancestor of a sysfs HID device node.
fn usb_interface_number(hid_dev: &Path) -> Option<u16> {
    let canon = fs::canonicalize(hid_dev).ok()?;
    for dir in canon.ancestors().take(6) {
        let text = text(dir.join("bInterfaceNumber"));
        if let Ok(n) = u16::from_str_radix(&text, 16) {
            return Some(n);
        }
    }
    None
}

/// The HID group in a device's `MODALIAS` (`hid:b0003g0103v000028DEp00001302`),
/// the only place the kernel's `uevent` gives it.
fn hid_group(modalias: &str) -> Option<u32> {
    let (_, rest) = modalias.strip_prefix("hid:b")?.split_once('g')?;
    u32::from_str_radix(rest.get(..4)?, 16).ok()
}

/// Every controller with a motion sensor, given the `/sys` and `/dev` folders.
pub fn discover(sys: &Path, dev: &Path) -> Vec<Found> {
    discover_with(sys, dev, pengvin_holds_hidraw)
}

pub fn discover_with(sys: &Path, dev: &Path, holds_hidraw: impl Fn(&Path) -> bool) -> Vec<Found> {
    let mut found: Vec<Found> = Vec::new();
    let mut slot = |key: String| -> usize {
        found.iter().position(|f| f.key == key).unwrap_or_else(|| {
            found.push(Found { key, ..Found::default() });
            found.len() - 1
        })
    };
    let mut parts: Vec<(usize, Found)> = Vec::new();

    for (node, device) in nodes(sys.join("class/input"), "event") {
        let (Some(vendor), Some(product)) = (hex(device.join("id/vendor")), hex(device.join("id/product"))) else {
            continue;
        };
        let props = low_bits(&text(device.join("properties")));
        let abs = low_bits(&text(device.join("capabilities/abs")));
        let motion = props & (1 << INPUT_PROP_ACCELEROMETER) != 0 && abs & SIX_AXES == SIX_AXES;
        let touchpad = !motion
            && Sony::of(vendor, product).is_some()
            && abs & (1 << ABS_MT_POSITION_X) != 0
            && abs & (1 << ABS_MT_TRACKING_ID) != 0;
        if !motion && !touchpad {
            continue;
        }
        let (uniq, phys) = (text(device.join("uniq")), text(device.join("phys")));
        let key = if uniq.is_empty() { phys } else { uniq }.to_ascii_lowercase();
        let path = Some(dev.join("input").join(node));
        parts.push((slot(key), Found {
            name: text(device.join("name")),
            vendor,
            product,
            bluetooth: hex(device.join("id/bustype")) == Some(BUS_BLUETOOTH),
            motion: path.clone().filter(|_| motion),
            touchpad: path.filter(|_| touchpad),
            ..Found::default()
        }));
    }

    for (node, device) in nodes(sys.join("class/hidraw"), "hidraw") {
        let uevent = text(device.join("uevent"));
        let field = |name: &str| uevent.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix('=')).unwrap_or("");
        let ids: Vec<u32> = field("HID_ID").split(':').filter_map(|v| u32::from_str_radix(v, 16).ok()).collect();
        let &[bus, vendor, product] = ids.as_slice() else {
            continue;
        };
        let (vendor, product) = (vendor as u16, product as u16);
        let steam = is_steam_controller(vendor, product);
        if !steam && Sony::of(vendor, product).is_none() {
            continue;
        }
        let dev_path = dev.join(&node);
        let mut steam_client_group = false;
        if steam {
            if hid_group(field("MODALIAS")) == Some(HID_GROUP_STEAM) {
                // Only attach to `hid-steam`'s virtual client hidraw while PengVIn
                // itself holds the node open; otherwise we would block desktop
                // restoration on focus loss and hold idle puck slots.
                if !holds_hidraw(&dev_path) {
                    continue;
                }
                steam_client_group = true;
            } else if matches!(product, 0x1304 | 0x1305)
                && usb_interface_number(&device).is_some_and(|iface| !(2..=5).contains(&iface))
            {
                // Under `hid-generic`, interfaces 2..=5 are the wireless slots.
                continue;
            }
        }
        let key = if steam {
            // The puck has one interface per paired controller, all with the same serial.
            format!("{node} {}", field("HID_PHYS"))
        } else if field("HID_UNIQ").is_empty() {
            field("HID_PHYS").to_ascii_lowercase()
        } else {
            field("HID_UNIQ").to_ascii_lowercase()
        };
        parts.push((slot(key), Found {
            name: field("HID_NAME").to_string(),
            vendor,
            product,
            bluetooth: bus == u32::from(BUS_BLUETOOTH),
            hidraw: Some(dev_path),
            steam_client_group,
            ..Found::default()
        }));
    }

    for (i, part) in parts {
        let f = &mut found[i];
        if f.vendor == 0 || part.hidraw.is_some() {
            (f.vendor, f.product, f.bluetooth) = (part.vendor, part.product, part.bluetooth);
            f.name = part.name;
        }
        f.motion = f.motion.take().or(part.motion);
        f.touchpad = f.touchpad.take().or(part.touchpad);
        f.hidraw = f.hidraw.take().or(part.hidraw);
        f.steam_client_group |= part.steam_client_group;
    }
    found.retain(Found::usable);
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, path: &str, value: &str) {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, format!("{value}\n")).unwrap();
    }

    fn event(root: &Path, n: u32, name: &str, (vendor, product): (&str, &str), uniq: &str, props: &str, abs: &str) {
        let at = format!("class/input/event{n}/device");
        for (file, value) in [
            ("name", name),
            ("id/vendor", vendor),
            ("id/product", product),
            ("id/bustype", "0005"),
            ("uniq", uniq),
            ("phys", "usb-1/input3"),
            ("properties", props),
            ("capabilities/abs", abs),
        ] {
            write(root, &format!("{at}/{file}"), value);
        }
    }

    #[test]
    fn groups_the_nodes_of_each_controller_and_skips_everything_else() {
        let root = std::env::temp_dir().join(format!("gyro-aim-sys-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let ds = ("054c", "0ce6");
        event(&root, 3, "Pad", ds, "AA:01", "0", "3003f");
        event(&root, 4, "Pad Motion Sensors", ds, "aa:01", "40", "3f");
        event(&root, 5, "Pad Touchpad", ds, "aa:01", "5", "260800000000003");
        // A laptop's accelerometer has no gyro axes.
        event(&root, 6, "Laptop", ("0000", "0000"), "", "40", "7");
        event(&root, 12, "Pro Controller IMU", ("057e", "2009"), "bb:02", "40", "3f");
        let raw = |n: u32, id: &str, uniq: &str| {
            write(&root, &format!("class/hidraw/hidraw{n}/device/uevent"), &format!("DRIVER=x\nHID_ID={id}\nHID_NAME=Raw\nHID_PHYS=usb-{n}\nHID_UNIQ={uniq}"));
        };
        raw(0, "0005:0000054C:00000CE6", "aa:01");
        raw(1, "0003:0000046D:0000C52B", "");
        raw(2, "0003:000028DE:00001304", "PUCK");
        raw(3, "0003:000028DE:00001304", "PUCK");

        let dev = Path::new("/dev");
        let all = discover(&root, dev);
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(all.len(), 4, "{all:?}");
        let pad = &all[0];
        assert_eq!(pad.sony(), Some(Sony::DualSense));
        assert!(pad.bluetooth);
        assert_eq!(pad.motion, Some(dev.join("input").join("event4")));
        assert_eq!(pad.touchpad, Some(dev.join("input").join("event5")));
        assert_eq!(pad.hidraw, Some(dev.join("hidraw0")));
        assert_eq!((all[1].vendor, all[1].touchpad.is_none()), (0x057e, true));
        assert!(all[2].steam() && all[3].steam() && all[2].hidraw != all[3].hidraw);
    }

    #[test]
    fn hid_steam_client_nodes_require_pengvin_to_hold_them() {
        let root = std::env::temp_dir().join(format!("gyro-aim-steam-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        write(
            &root,
            "class/hidraw/hidraw7/device/uevent",
            "DRIVER=hid-steam\nHID_ID=0003:000028DE:00001302\nHID_NAME=Steam Controller\nHID_PHYS=usb-1\nHID_UNIQ=CTRL\nMODALIAS=hid:b0003g0103v000028DEp00001302\n",
        );
        let dev = Path::new("/dev");
        let target = dev.join("hidraw7");
        assert!(discover(&root, dev).is_empty(), "no host fd held");
        let found = discover_with(&root, dev, |p| p == target);
        assert_eq!(found.len(), 1);
        assert!(found[0].steam_client_group);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_hid_group_comes_from_the_modalias() {
        assert_eq!(hid_group("hid:b0003g0103v000028DEp00001302"), Some(HID_GROUP_STEAM));
        assert_eq!(hid_group("hid:b0003g0001v000028DEp00001302"), Some(1));
        assert_eq!(hid_group("hid:b0003g01"), None);
        assert_eq!(hid_group(""), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn own_hidraw_fd_is_excluded_from_pengvin_hold_check() {
        use std::os::fd::AsRawFd;

        let path = std::env::temp_dir().join(format!("gyro-aim-fd-{}.hidraw", std::process::id()));
        fs::write(&path, b"test").unwrap();
        let canonical = fs::canonicalize(&path).unwrap();
        let file = fs::File::open(&canonical).unwrap();
        let our_fd = file.as_raw_fd();
        assert!(pengvin_holds_hidraw_excluding(&canonical, None), "our own fd is visible in /proc/self/fd");
        assert!(
            !pengvin_holds_hidraw_excluding(&canonical, Some(our_fd)),
            "excluding our own fd means PengVIn no longer holds the node"
        );
        let our_second_fd = fs::File::open(&canonical).unwrap();
        assert!(
            !pengvin_holds_hidraw_excluding_any(&canonical, &[our_fd, our_second_fd.as_raw_fd()]),
            "all of our own fds must be excluded"
        );
        drop(file);
        drop(our_second_fd);
        fs::remove_file(&path).unwrap();
        assert!(!pengvin_holds_hidraw(&canonical));
    }

    #[test]
    fn an_empty_system_has_no_controllers() {
        assert!(discover(Path::new("/nowhere"), Path::new("/dev")).is_empty());
    }
}
