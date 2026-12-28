// SPDX-License-Identifier: GPL-3.0-or-later
//! Picks which layer to build for. `cfg(pengvin)` is the native Linux mod for
//! PengVIn, everything else is the Windows DLL for VODKA. The `pengvin` feature
//! forces the PengVIn code on Windows, only so its tests can run there too.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rustc-check-cfg=cfg(pengvin)");
    let linux = std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "linux");
    if linux || std::env::var_os("CARGO_FEATURE_PENGVIN").is_some() {
        println!("cargo::rustc-cfg=pengvin");
    }
}
