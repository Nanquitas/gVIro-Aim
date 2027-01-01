// SPDX-License-Identifier: GPL-3.0-or-later
//! Illustrated help for the active steering mode on the VISE Settings page.

use std::ffi::{CStr, c_char, c_void};
use std::fs;
use std::mem::{offset_of, size_of};
use std::path::{Component, Path};
use std::ptr;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::core::w;

use crate::{config::SteeringMode, vodka};
use super::Handle;

type Draw = extern "C" fn(*mut c_void, *const Viewport);
pub(super) type Register = unsafe extern "C" fn(*mut c_void, Draw, *mut c_void, *mut Handle) -> i32;
type Image = unsafe extern "C" fn(*mut c_void, *const c_char, f32, f32, f32, f32, f32, f32, f32, f32) -> i32;

#[repr(C)]
pub(super) struct Viewport {
    size: u32,
    _ctx: *mut c_void,
    width: f32,
    height: f32,
}

#[repr(C)]
struct ImageBridge {
    size: u32,
    ctx: *mut c_void,
    earlier: [usize; 14],
    draw_image: Option<Image>,
}

const _: () = assert!(size_of::<Viewport>() == 24);
const _: () = assert!(offset_of!(ImageBridge, draw_image) == 128);

const DIRECTORY: &str = "gviro-aim-steering-help";
const WHEEL: &CStr = c"gviro-aim-steering-help/wheel.png";
const SIDE_TILT: &CStr = c"gviro-aim-steering-help/side-tilt.png";
const PICTURES: [(&CStr, &[u8]); 2] = [
    (WHEEL, include_bytes!("../assets/steering/wheel.png")),
    (SIDE_TILT, include_bytes!("../assets/steering/side-tilt.png")),
];

static IMAGE: OnceLock<(Image, usize)> = OnceLock::new();
static SHOWN: AtomicU8 = AtomicU8::new(0);
static DRAWN: AtomicU8 = AtomicU8::new(0);

pub(super) fn prepare() -> bool {
    if IMAGE.get().is_some() { return true }
    // SAFETY: the installed VISE core owns the export and supplies a size-tagged bridge.
    let core = unsafe { GetModuleHandleW(w!("vise_core.dll")) };
    if core.is_null() { return false }
    let Some(get) = (unsafe { GetProcAddress(core, c"vise_core_get_ui_bridge".as_ptr().cast()) }) else {
        return false;
    };
    let get = unsafe {
        std::mem::transmute::<_, unsafe extern "C" fn(*mut c_void, u32) -> i32>(get)
    };
    let mut bridge = ImageBridge { size: 0, ctx: ptr::null_mut(), earlier: [0; 14], draw_image: None };
    let size = size_of::<ImageBridge>() as u32;
    if unsafe { get(ptr::from_mut(&mut bridge).cast(), size) } == 0 || bridge.size < size { return false }
    let Some(draw) = bridge.draw_image else { return false };
    let root = std::env::var_os("VODKA_NATIVE_VISE_DIR").filter(|dir| !dir.is_empty()).map(std::path::PathBuf::from)
        .or_else(|| vodka::module_path(core)?.parent().map(Path::to_path_buf));
    let Some(root) = root else { return false };
    if let Err(error) = install_pictures(&root) {
        tracing::warn!(%error, "GyroAim could not prepare the steering help images");
        return false;
    }
    let _ = IMAGE.set((draw, bridge.ctx as usize));
    true
}

fn install_pictures(root: &Path) -> std::io::Result<()> {
    let ini = fs::read_to_string(root.join("vise.ini")).unwrap_or_default();
    let scripts = root.join(scripts_dir(&ini));
    fs::create_dir_all(scripts.join(DIRECTORY))?;
    for (name, image) in PICTURES {
        let path = scripts.join(name.to_str().expect("ASCII image path"));
        if fs::read(&path).as_deref().ok() != Some(image) {
            fs::write(path, image)?;
        }
    }
    Ok(())
}

fn scripts_dir(ini: &str) -> &Path {
    let mut in_vise = true;
    let mut scripts = Path::new("scripts");
    for line in ini.trim_start_matches('\u{feff}').lines() {
        let line = line.split(['#', ';']).next().unwrap_or("").trim();
        if let Some(section) = line.strip_prefix('[').and_then(|line| line.strip_suffix(']')) {
            in_vise = section.trim().eq_ignore_ascii_case("vise");
        } else if in_vise && let Some((key, value)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case("scripts_dir")
        {
            let value = value.trim();
            let path = Path::new(value);
            if !value.is_empty() && !value.contains(':')
                && path.components().all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
            {
                scripts = path;
            }
        }
    }
    scripts
}

pub(super) fn show(mode: Option<SteeringMode>) {
    SHOWN.store(mode.map_or(0, |mode| mode as u8 + 1), Ordering::Relaxed);
}

pub(super) extern "C" fn draw(_user: *mut c_void, viewport: *const Viewport) {
    let active = SHOWN.load(Ordering::Relaxed);
    if active == 0 || viewport.is_null() { return }
    if unsafe { *viewport.cast::<u32>() } < size_of::<Viewport>() as u32 { return }
    let Some(&(draw, ctx)) = IMAGE.get() else { return };
    // SAFETY: the HUD callback borrows the VISE draw table for this frame.
    let viewport = unsafe { &*viewport };
    let width = viewport.width.min(viewport.height * (16.0 / 9.0));
    if !width.is_finite() || width <= 0.0 || !viewport.height.is_finite() || viewport.height <= 0.0 { return }
    let mode = SteeringMode::from_index(i32::from(active) - 1);
    let left = (viewport.width - width) * 0.5 + 0.615 * width;
    let top = 0.424 * viewport.height;
    let picture_width = 0.34 * width;
    let picture_height = picture_width * (490.0 / 1440.0);
    let draw_at = |path: &CStr, x: f32| unsafe {
        draw(ctx as *mut c_void, path.as_ptr(), x, top, picture_width, picture_height, 1.0, 1.0, 1.0, 1.0) != 0
    };
    let drawn = match mode {
        SteeringMode::Wheel => draw_at(WHEEL, left),
        SteeringMode::SideTilt => draw_at(SIDE_TILT, left),
        SteeringMode::Auto => {
            // Overlap only the transparent margins to keep both dials at their original size.
            let spacing = 0.20 * picture_width;
            let side_tilt_drawn = draw_at(SIDE_TILT, left - spacing);
            let wheel_drawn = draw_at(WHEEL, left + spacing);
            side_tilt_drawn && wheel_drawn
        }
    };
    let mask = 1 << (active - 1);
    if drawn && DRAWN.fetch_or(mask, Ordering::Relaxed) & mask == 0 {
        tracing::info!(?mode, "GyroAim drew steering mode help");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_directory_matches_the_vise_setting_and_stays_inside_the_root() {
        assert_eq!(scripts_dir("[luau]\nscripts_dir = elsewhere"), Path::new("scripts"));
        assert_eq!(scripts_dir("\u{feff}[VISE]\nScripts_Dir = custom/scripts ; comment\n[luau]\nscripts_dir = ignored"),
            Path::new("custom/scripts"));
        assert_eq!(scripts_dir("scripts_dir = /outside\nscripts_dir = ../outside"), Path::new("scripts"));
    }
}
