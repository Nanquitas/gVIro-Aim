// SPDX-License-Identifier: GPL-3.0-or-later
//! Pure-Rust 6-DOF gyro aiming for GTA VI, built for two layers:
//!
//! - **VODKA** (Windows): `mods/GyroAim.dll`, see [`vodka`]. No VODKA fork or
//!   ViceHook installation is required. When ViceHook is loaded, its
//!   `getGameBase` / `getGameVersion` helpers are used as a fast path.
//! - **PengVIn** (Linux): `gyro-aim.so`, see [`pengvin`].
//!
//! Settings, gyro maths, steering, remapping and game state are shared; only
//! device access, hooks and drawing differ.
#![allow(non_snake_case)]

pub mod config;
pub mod game;
pub mod gyro;
pub mod input;
pub mod panel;
pub mod remap;
pub mod steering;
pub mod touchpad;
pub mod trackpad_haptics;
pub mod update;

#[cfg(not(pengvin))]
pub mod hid;
#[cfg(not(pengvin))]
pub mod hook;
#[cfg(not(pengvin))]
pub mod menu;
#[cfg(not(pengvin))]
pub mod sdl;
#[cfg(not(pengvin))]
mod steering_capture;
#[cfg(not(pengvin))]
mod vise;
#[cfg(not(pengvin))]
pub mod vodka;
#[cfg(not(pengvin))]
pub mod xinput;

#[cfg(pengvin)]
#[path = "pengvin/overlay.rs"]
pub mod menu;
#[cfg(pengvin)]
pub mod pengvin;
