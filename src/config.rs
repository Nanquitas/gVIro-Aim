// SPDX-License-Identifier: GPL-3.0-or-later
//! Configuration loaded from `GyroAim.ini` beside `GyroAim.dll`, with
//! optional `LARP_DS_GYRO_*` environment-variable overrides.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, RwLock};

pub const DEFAULT_MENU_KEY: &str = "F4";
pub const DEFAULT_MENU_VK: u32 = 0x73; // VK_F4

pub const DEFAULT_SMOOTHING_MS: f32 = 10.0;
pub const DEFAULT_TIGHTENING_DPS: f32 = 3.0;
pub const DEFAULT_DEADZONE_DPS: f32 = 0.5;
pub const DEFAULT_ACCEL_MAX: f32 = 1.0;
pub const DEFAULT_ACCEL_MIN_DPS: f32 = 5.0;
pub const DEFAULT_ACCEL_MAX_DPS: f32 = 75.0;
pub const DEFAULT_STEERING_SENS: f32 = 1.0;
pub const DEFAULT_STEERING_DEADZONE_DEG: f32 = 1.5;
pub const DEFAULT_STEERING_LOCK_DEG: f32 = 45.0;
const DEFAULT_PLANE_DEADZONE_DEG: f32 = 2.0;
const DEFAULT_PLANE_ROLL_LOCK_DEG: f32 = 35.0;
const DEFAULT_PLANE_PITCH_LOCK_DEG: f32 = 25.0;

pub const DEFAULT_INI: &str = include_str!("../GyroAim.ini.example");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActivationMode {
    #[default]
    L2Hold,
    WeaponHeld,
    L2OrWeapon,
    AlwaysOn,
}

impl ActivationMode {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "weapon" | "weapon_held" | "armed" => Self::WeaponHeld,
            "l2_or_weapon" | "l2_weapon" | "weapon_or_l2" | "aim_or_weapon" => Self::L2OrWeapon,
            "always" | "always_on" | "on" => Self::AlwaysOn,
            _ => Self::L2Hold,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::L2Hold => "l2_hold",
            Self::WeaponHeld => "weapon",
            Self::L2OrWeapon => "l2_or_weapon",
            Self::AlwaysOn => "always",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::L2Hold => "Hold L2",
            Self::WeaponHeld => "Weapon Held",
            Self::L2OrWeapon => "L2 or Weapon",
            Self::AlwaysOn => "Always On",
        }
    }

    pub const fn cycle(self, dir: i32) -> Self {
        const ALL: [ActivationMode; 4] = [
            ActivationMode::L2Hold,
            ActivationMode::WeaponHeld,
            ActivationMode::L2OrWeapon,
            ActivationMode::AlwaysOn,
        ];
        let idx = match self {
            Self::L2Hold => 0,
            Self::WeaponHeld => 1,
            Self::L2OrWeapon => 2,
            Self::AlwaysOn => 3,
        };
        ALL[(idx + dir.rem_euclid(4) as usize) % 4]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GyroSpace {
    #[default]
    Player,
    World,
    Local,
}

impl GyroSpace {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "world" => Self::World,
            "local" => Self::Local,
            _ => Self::Player,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Player => "player",
            Self::World => "world",
            Self::Local => "local",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Player => "Player Space",
            Self::World => "World Space",
            Self::Local => "Local Pad",
        }
    }

    pub const fn cycle(self, dir: i32) -> Self {
        const ALL: [GyroSpace; 3] = [GyroSpace::Player, GyroSpace::World, GyroSpace::Local];
        let idx = match self {
            Self::Player => 0,
            Self::World => 1,
            Self::Local => 2,
        };
        ALL[(idx + dir.rem_euclid(3) as usize) % 3]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DrivingMode {
    #[default]
    R3Toggle,
    L2Hold,
    Off,
}

impl DrivingMode {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "l2_hold" | "same" | "hold" => Self::L2Hold,
            "off" | "disabled" => Self::Off,
            _ => Self::R3Toggle,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::R3Toggle => "r3_toggle",
            Self::L2Hold => "l2_hold",
            Self::Off => "off",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::R3Toggle => "R3 Toggle",
            Self::L2Hold => "L2 Hold",
            Self::Off => "Off",
        }
    }

    pub const fn cycle(self, dir: i32) -> Self {
        const ALL: [DrivingMode; 3] = [DrivingMode::R3Toggle, DrivingMode::L2Hold, DrivingMode::Off];
        let idx = match self {
            Self::R3Toggle => 0,
            Self::L2Hold => 1,
            Self::Off => 2,
        };
        ALL[(idx + dir.rem_euclid(3) as usize) % 3]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TouchGate {
    #[default]
    Off,
    WhileTouched,
    PauseWhileTouched,
}

impl TouchGate {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "while_touched" => Self::WhileTouched,
            "pause_while_touched" => Self::PauseWhileTouched,
            value if parse_bool(value) == Some(true) => Self::WhileTouched,
            _ => Self::Off,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "false",
            Self::WhileTouched => "true",
            Self::PauseWhileTouched => "pause_while_touched",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::WhileTouched => "Enable on Touch",
            Self::PauseWhileTouched => "Pause on Touch",
        }
    }

    pub fn cycle(self, direction: i32) -> Self {
        const MODES: [TouchGate; 3] = [TouchGate::Off, TouchGate::WhileTouched, TouchGate::PauseWhileTouched];
        MODES[(self as usize + direction.rem_euclid(3) as usize) % MODES.len()]
    }

    pub fn allows(self, touched: bool) -> bool {
        match self {
            Self::Off => true,
            Self::WhileTouched => touched,
            Self::PauseWhileTouched => !touched,
        }
    }
}

impl From<bool> for TouchGate {
    fn from(enabled: bool) -> Self {
        if enabled { Self::WhileTouched } else { Self::Off }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SteeringMode {
    Wheel,
    SideTilt,
    #[default]
    Auto,
}

impl SteeringMode {
    const ALL: [Self; 3] = [Self::Wheel, Self::SideTilt, Self::Auto];

    pub fn from_index(index: i32) -> Self {
        Self::ALL.get(index as usize).copied().unwrap_or_default()
    }

    fn key(self) -> &'static str {
        match self {
            Self::Wheel => "wheel",
            Self::SideTilt => "side_tilt",
            Self::Auto => "auto",
        }
    }

    fn parse(value: &str) -> Self {
        Self::ALL.into_iter().find(|mode| value.eq_ignore_ascii_case(mode.key())).unwrap_or_default()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SteeringProfile {
    // INIs without a selected profile store their tuning in the Custom sliders.
    // New files select a profile explicitly for each vehicle type.
    #[default]
    Custom,
    Responsive,
    Balanced,
    Comfort,
}

impl SteeringProfile {
    const ALL: [Self; 4] = [Self::Custom, Self::Responsive, Self::Balanced, Self::Comfort];

    pub fn from_index(index: i32) -> Self {
        Self::ALL.get(index as usize).copied().unwrap_or_default()
    }

    fn key(self) -> &'static str {
        match self {
            Self::Custom => "custom",
            Self::Responsive => "responsive",
            Self::Balanced => "balanced",
            Self::Comfort => "comfort",
        }
    }

    fn tuning(self) -> SteeringTuning {
        let (sensitivity, deadzone_deg, lock_deg, expo, smoothing_ms, speed_softening) = match self {
            Self::Custom => (DEFAULT_STEERING_SENS, DEFAULT_STEERING_DEADZONE_DEG, DEFAULT_STEERING_LOCK_DEG, 0.0, 20.0, 0.0),
            Self::Responsive => (1.1, 1.0, 40.0, 0.25, 10.0, 0.10),
            Self::Balanced => (1.0, 1.5, 45.0, 0.55, 20.0, 0.25),
            Self::Comfort => (1.0, 2.0, 50.0, 0.65, 30.0, 0.40),
        };
        SteeringTuning { sensitivity, deadzone_deg, lock_deg, expo, smoothing_ms, speed_softening }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SteeringTuning {
    pub sensitivity: f32,
    pub deadzone_deg: f32,
    pub lock_deg: f32,
    pub expo: f32,
    pub smoothing_ms: f32,
    pub speed_softening: f32,
}

macro_rules! tuning_keys {
    ($base:literal, $profile:literal) => {[
        concat!($base, $profile, "_sensitivity"),
        concat!($base, $profile, "_deadzone_deg"),
        concat!($base, $profile, "_lock_deg"),
        concat!($base, $profile, "_expo"),
        concat!($base, $profile, "_smoothing_ms"),
        concat!($base, $profile, "_speed_softening"),
    ]};
    ($base:literal) => {[
        tuning_keys!($base, ""),
        tuning_keys!($base, "_responsive"),
        tuning_keys!($base, "_balanced"),
        tuning_keys!($base, "_comfort"),
    ]};
}

const STEERING_KEYS: [[&str; 6]; 4] = tuning_keys!("steering");
const STEERING_ENV: [&str; 6] = [
    "LARP_DS_GYRO_STEERING_SENS", "LARP_DS_GYRO_STEERING_DEADZONE", "LARP_DS_GYRO_STEERING_LOCK",
    "LARP_DS_GYRO_STEERING_EXPO", "LARP_DS_GYRO_STEERING_SMOOTHING", "LARP_DS_GYRO_STEERING_SPEED_SOFTENING",
];
const STEERING_RANGES: [(f32, f32); 6] = [(0.2, 5.0), (0.0, 15.0), (10.0, 90.0), (0.0, 1.0), (0.0, 100.0), (0.0, 0.8)];

impl SteeringTuning {
    fn values(self) -> [f32; 6] {
        [self.sensitivity, self.deadzone_deg, self.lock_deg, self.expo, self.smoothing_ms, self.speed_softening]
    }

    fn from_values([sensitivity, deadzone_deg, lock_deg, expo, smoothing_ms, speed_softening]: [f32; 6]) -> Self {
        Self { sensitivity, deadzone_deg, lock_deg, expo, smoothing_ms, speed_softening }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LateralSettings {
    pub enabled: bool,
    pub mode: SteeringMode,
    pub invert: bool,
    pub touch_gate: TouchGate,
    pub profile: SteeringProfile,
    profiles: [SteeringTuning; 4],
}

impl LateralSettings {
    fn new(profile: SteeringProfile) -> Self {
        Self {
            enabled: false,
            mode: SteeringMode::Auto,
            invert: false,
            touch_gate: TouchGate::Off,
            profile,
            profiles: SteeringProfile::ALL.map(SteeringProfile::tuning),
        }
    }

    pub(crate) fn tuning(&self) -> &SteeringTuning {
        &self.profiles[self.profile as usize]
    }

    pub(crate) fn tuning_mut(&mut self) -> &mut SteeringTuning {
        &mut self.profiles[self.profile as usize]
    }

    pub(crate) fn reset_profile(&mut self) {
        *self.tuning_mut() = self.profile.tuning();
    }

    fn read(map: &HashMap<String, String>, keys: &LateralKeys) -> Self {
        let get = |key| map.get(key).map(String::as_str).unwrap_or_default();
        let profile = SteeringProfile::ALL.into_iter()
            .find(|profile| get(keys.profile).eq_ignore_ascii_case(profile.key()))
            .unwrap_or_default();
        let profiles = SteeringProfile::ALL.map(|profile| {
            let defaults = profile.tuning().values();
            SteeringTuning::from_values(std::array::from_fn(|i| {
                let (min, max) = STEERING_RANGES[i];
                get(keys.tuning[profile as usize][i]).parse::<f32>().ok()
                    .filter(|value| value.is_finite())
                    .unwrap_or(defaults[i])
                    .clamp(min, max)
            }))
        });
        Self {
            enabled: parse_bool(get(keys.enabled)).unwrap_or(false),
            mode: SteeringMode::parse(get(keys.mode)),
            invert: parse_bool(get(keys.invert)).unwrap_or(false),
            touch_gate: TouchGate::parse(get(keys.touch_gate)),
            profile,
            profiles,
        }
    }

    fn write(self, values: &mut Vec<(&'static str, String)>, keys: &LateralKeys) {
        values.extend([
            (keys.enabled, self.enabled.to_string()),
            (keys.mode, self.mode.key().into()),
            (keys.invert, self.invert.to_string()),
            (keys.touch_gate, self.touch_gate.as_str().into()),
            (keys.profile, self.profile.key().into()),
        ]);
        for (fields, tuning) in keys.tuning.into_iter().zip(self.profiles) {
            values.extend(fields.into_iter().zip(tuning.values().map(|value| format!("{value:.2}"))));
        }
    }
}

struct LateralKeys {
    enabled: &'static str,
    mode: &'static str,
    invert: &'static str,
    touch_gate: &'static str,
    profile: &'static str,
    tuning: [[&'static str; 6]; 4],
}

macro_rules! lateral_keys {
    ($prefix:literal) => { LateralKeys {
        enabled: $prefix,
        mode: concat!($prefix, "_mode"),
        invert: concat!($prefix, "_invert"),
        touch_gate: concat!($prefix, "_touch_gate"),
        profile: concat!($prefix, "_profile"),
        tuning: tuning_keys!($prefix),
    } };
}

const MOTORCYCLE_KEYS: LateralKeys = lateral_keys!("motorcycle");
const BOAT_KEYS: LateralKeys = lateral_keys!("boat");

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub enabled: bool,
    pub gain_x: f32,
    pub gain_y: f32,
    /// Gains while aiming a sniper rifle. Always positive: the signs of `gain_x` and
    /// `gain_y` (`invert_x`, `invert_y`) apply to them too, see [`Settings::gains`].
    pub sniper_gain_x: f32,
    pub sniper_gain_y: f32,
    pub smoothing_ms: f32,
    pub tightening_dps: f32,
    pub deadzone_dps: f32,
    pub accel_max: f32,
    pub accel_min_dps: f32,
    pub accel_max_dps: f32,
    pub activation: ActivationMode,
    pub space: GyroSpace,
    pub driving: DrivingMode,
    pub auto_calibrate: bool,
    pub touch_gate: TouchGate,
    pub shoulder_clutch: bool,
    /// Tilt-based gyro steering wheel while driving (auto-recenters on entry & 2-finger tap).
    pub steering: bool,
    pub steering_mode: SteeringMode,
    pub steering_profile: SteeringProfile,
    pub steering_profiles: [SteeringTuning; 4],
    pub steering_invert: bool,
    pub steering_touch_gate: TouchGate,
    pub plane: PlaneSettings,
    pub helicopter: PlaneSettings,
    pub motorcycle: LateralSettings,
    pub boat: LateralSettings,
    /// Virtual-key code to toggle the live settings menu (`None` = disabled). Default: `VK_F4` (`0x73`).
    pub menu_vk: Option<u32>,
    /// Leave the configured key intact when its shortcut is switched off.
    pub keyboard_menu: bool,
    /// Allow the standalone overlay's bumper and D-pad shortcut.
    pub controller_menu: bool,
    /// Register a native Settings page when the VISE host supports it.
    pub native_menu: bool,
    /// Check GitHub once per session for a newer GyroAim release.
    pub check_updates: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlaneSettings {
    pub enabled: bool,
    pub roll_sensitivity: f32,
    pub pitch_sensitivity: f32,
    pub deadzone_deg: f32,
    pub roll_lock_deg: f32,
    pub pitch_lock_deg: f32,
    pub invert_roll: bool,
    pub invert_pitch: bool,
    pub touch_gate: TouchGate,
}

impl Default for PlaneSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            roll_sensitivity: 1.0,
            pitch_sensitivity: 1.0,
            deadzone_deg: DEFAULT_PLANE_DEADZONE_DEG,
            roll_lock_deg: DEFAULT_PLANE_ROLL_LOCK_DEG,
            pitch_lock_deg: DEFAULT_PLANE_PITCH_LOCK_DEG,
            invert_roll: false,
            invert_pitch: false,
            touch_gate: TouchGate::Off,
        }
    }
}

static LIVE_SETTINGS: LazyLock<RwLock<Settings>> = LazyLock::new(|| RwLock::new(Settings::default()));
static SETTINGS_REV: AtomicU64 = AtomicU64::new(1);
static INI_PATH: LazyLock<RwLock<Option<PathBuf>>> = LazyLock::new(RwLock::default);

pub fn current() -> Settings {
    *LIVE_SETTINGS.read().unwrap_or_else(|e| e.into_inner())
}

pub fn revision() -> u64 {
    SETTINGS_REV.load(Ordering::Acquire)
}

pub fn set_live(settings: Settings) {
    *LIVE_SETTINGS.write().unwrap_or_else(|e| e.into_inner()) = settings;
    SETTINGS_REV.fetch_add(1, Ordering::Release);
}

#[cfg(pengvin)]
fn mutate_live(f: impl FnOnce(&mut Settings)) {
    let mut guard = LIVE_SETTINGS.write().unwrap_or_else(|e| e.into_inner());
    f(&mut guard);
    SETTINGS_REV.fetch_add(1, Ordering::Release);
}

pub fn update_and_save(settings: Settings) {
    set_live(settings);
    if let Some(path) = INI_PATH.read().unwrap_or_else(|e| e.into_inner()).clone() {
        let existing = std::fs::read_to_string(&path).unwrap_or_else(|_| DEFAULT_INI.to_string());
        #[cfg(pengvin)]
        {
            let file = Settings::parse_with_env(&existing, |_| None);
            sync_changed_to_host(settings, file);
        }
        if let Err(err) = save_text(&path, &settings.render_ini(&existing, |k| std::env::var(k).ok())) {
            tracing::warn!(%err, path = %path.display(), "GyroAim failed to save INI");
        }
    }
}

pub fn reload_from_disk() -> Settings {
    let path = INI_PATH.read().unwrap_or_else(|e| e.into_inner()).clone();
    let next = match path {
        Some(p) => {
            let s = Settings::load(&p);
            #[cfg(pengvin)]
            {
                let text = std::fs::read_to_string(&p).unwrap_or_default();
                sync_to_host(Settings::parse_with_env(&text, |_| None));
            }
            s
        }
        None => current(),
    };
    set_live(next);
    next
}

/// Writes `text` to `path` by replacing a temporary file, so a failed write
/// never truncates the user's existing configuration.
fn save_text(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "config.ini".into());
    let tmp = path.with_file_name(format!(".{name}.tmp-{}", std::process::id()));
    let result = (|| -> std::io::Result<()> {
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

pub fn parse_vk(raw: &str) -> Option<u32> {
    let s = raw.trim().to_ascii_uppercase();
    if s.is_empty() || matches!(s.as_str(), "NONE" | "OFF" | "0" | "DISABLED") {
        return None;
    }
    if let Some(hex) = s.strip_prefix("0X") {
        return u32::from_str_radix(hex, 16).ok().filter(|&v| v > 0 && v < 256);
    }
    match s.as_str() {
        "F1" => Some(0x70),
        "F2" => Some(0x71),
        "F3" => Some(0x72),
        "F4" => Some(0x73),
        "F5" => Some(0x74),
        "F6" => Some(0x75),
        "F7" => Some(0x76),
        "F8" => Some(0x77),
        "F9" => Some(0x78),
        "F10" => Some(0x79),
        "F11" => Some(0x7A),
        "F12" => Some(0x7B),
        "INSERT" | "INS" => Some(0x2D),
        "DELETE" | "DEL" => Some(0x2E),
        "HOME" => Some(0x24),
        "END" => Some(0x23),
        "PGUP" | "PAGEUP" | "PAGE_UP" => Some(0x21),
        "PGDN" | "PAGEDOWN" | "PAGE_DOWN" => Some(0x22),
        "SCROLLLOCK" | "SCROLL_LOCK" => Some(0x91),
        "PAUSE" => Some(0x13),
        _ => None,
    }
}

pub fn format_vk(vk: Option<u32>) -> String {
    match vk {
        None => "none".into(),
        Some(0x70..=0x7B) => format!("F{}", vk.unwrap() - 0x6F),
        Some(0x2D) => "Insert".into(),
        Some(0x2E) => "Delete".into(),
        Some(0x24) => "Home".into(),
        Some(0x23) => "End".into(),
        Some(0x21) => "PgUp".into(),
        Some(0x22) => "PgDn".into(),
        Some(0x91) => "ScrollLock".into(),
        Some(0x13) => "Pause".into(),
        Some(v) => format!("0x{v:02X}"),
    }
}

impl Settings {
    pub fn menu_hotkey(self) -> Option<u32> {
        self.menu_vk.filter(|_| self.keyboard_menu)
    }

    pub fn set_keyboard_menu(&mut self, enabled: bool) {
        self.keyboard_menu = enabled;
        if enabled && self.menu_vk.is_none() {
            self.menu_vk = Some(DEFAULT_MENU_VK);
        }
    }
}

#[test]
fn steering_mode_round_trips_independently_of_the_tuning_profile() {
    let text = "steering_profile = balanced\nsteering_balanced_smoothing_ms = 31\n";
    let mut settings = Settings::parse_with_env(text, |_| None);
    let tuning = settings.steering_tuning();
    assert_eq!(settings.steering_mode, SteeringMode::Auto);
    for mode in [SteeringMode::Wheel, SteeringMode::SideTilt, SteeringMode::Auto] {
        settings.steering_mode = mode;
        let rendered = settings.render_ini(text, |_| None);
        let loaded = Settings::parse_with_env(&rendered, |_| None);
        assert_eq!(loaded.steering_mode, mode);
        assert_eq!(loaded.steering_profile, SteeringProfile::Balanced);
        assert_eq!(loaded.steering_tuning(), tuning);
    }
}

#[test]
fn touch_gates_round_trip_independently_and_accept_legacy_booleans() {
    let old = Settings::parse_with_env("touch_gate = true\n", |_| None);
    assert_eq!(old.touch_gate, TouchGate::WhileTouched);
    assert_eq!(old.steering_touch_gate, TouchGate::Off);
    let explicitly_off = Settings::parse_with_env("steering_touch_gate = false\n", |_| None);
    assert_eq!(explicitly_off.steering_touch_gate, TouchGate::Off);
    assert_eq!(old.plane.touch_gate, TouchGate::Off);
    let settings = Settings::parse_with_env(
        "touch_gate = true\nsteering_touch_gate = pause_while_touched\nplane_touch_gate = false\n",
        |_| None,
    );
    assert!(settings.touch_gate.allows(true));
    assert!(!settings.touch_gate.allows(false));
    assert!(!settings.steering_touch_gate.allows(true));
    assert!(settings.steering_touch_gate.allows(false));
    let saved = settings.render_ini("touch_gate = true\n", |_| None);
    assert_eq!(Settings::parse_with_env(&saved, |_| None), settings);
}

#[test]
fn profiles_preserve_legacy_custom_edits_and_restore_only_the_selected_profile() {
    let existing = "steering_expo = 0.30\nsteering_sensitivity = 1.40\nsteering_touch_gate = pause_while_touched\n";
    let mut settings = Settings::parse_with_env(existing, |_| None);
    assert_eq!(settings.steering_profile, SteeringProfile::Custom);
    assert_eq!(settings.steering_tuning().sensitivity, 1.4);
    settings.steering_profile = SteeringProfile::Responsive;
    settings.steering_tuning_mut().smoothing_ms = 25.0;
    settings.steering_profile = SteeringProfile::Comfort;
    settings.steering_tuning_mut().speed_softening = 0.55;

    let saved = settings.render_ini(existing, |_| None);
    let mut loaded = Settings::parse_with_env(&saved, |_| None);
    assert_eq!(loaded.steering_profile, SteeringProfile::Comfort);
    assert_eq!(loaded.steering_tuning().speed_softening, 0.55);
    loaded.reset_steering_profile();
    assert_eq!(loaded.steering_tuning(), SteeringProfile::Comfort.tuning());
    loaded.steering_profile = SteeringProfile::Responsive;
    assert_eq!(loaded.steering_tuning().smoothing_ms, 25.0);
    loaded.steering_profile = SteeringProfile::Custom;
    assert_eq!(loaded.steering_tuning().sensitivity, 1.4);
    assert_eq!(loaded.steering_tuning().expo, 0.3);
    assert_eq!(loaded.steering_touch_gate, TouchGate::PauseWhileTouched);
}

#[test]
fn changing_profile_does_not_save_a_temporary_tuning_override() {
    let existing = "steering_profile = balanced\nsteering_balanced_smoothing_ms = 30\n";
    let env = |key: &str| (key == "LARP_DS_GYRO_STEERING_SMOOTHING").then(|| "65".into());
    let mut settings = Settings::parse_with_env(existing, env);
    assert_eq!(settings.steering_tuning().smoothing_ms, 65.0);
    settings.steering_profile = SteeringProfile::Comfort;
    let saved = settings.render_ini(existing, env);
    let mut restored = Settings::parse_with_env(&saved, |_| None);
    assert_eq!(restored.steering_profile, SteeringProfile::Comfort);
    restored.steering_profile = SteeringProfile::Balanced;
    assert_eq!(restored.steering_tuning().smoothing_ms, 30.0);
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: true,
            gain_x: 1.0,
            gain_y: 1.0,
            sniper_gain_x: 1.0,
            sniper_gain_y: 1.0,
            smoothing_ms: DEFAULT_SMOOTHING_MS,
            tightening_dps: DEFAULT_TIGHTENING_DPS,
            deadzone_dps: DEFAULT_DEADZONE_DPS,
            accel_max: DEFAULT_ACCEL_MAX,
            accel_min_dps: DEFAULT_ACCEL_MIN_DPS,
            accel_max_dps: DEFAULT_ACCEL_MAX_DPS,
            activation: ActivationMode::L2Hold,
            space: GyroSpace::Player,
            driving: DrivingMode::R3Toggle,
            auto_calibrate: true,
            touch_gate: TouchGate::Off,
            shoulder_clutch: false,
            steering: false,
            steering_mode: SteeringMode::default(),
            steering_profile: SteeringProfile::Balanced,
            steering_profiles: SteeringProfile::ALL.map(SteeringProfile::tuning),
            steering_invert: false,
            steering_touch_gate: TouchGate::Off,
            plane: PlaneSettings::default(),
            helicopter: PlaneSettings::default(),
            motorcycle: LateralSettings::new(SteeringProfile::Balanced),
            boat: LateralSettings::new(SteeringProfile::Comfort),
            menu_vk: Some(DEFAULT_MENU_VK),
            keyboard_menu: true,
            controller_menu: true,
            native_menu: true,
            check_updates: true,
        }
    }
}

impl Settings {
    pub fn steering_tuning(&self) -> SteeringTuning {
        self.steering_profiles[self.steering_profile as usize]
    }

    pub fn steering_tuning_mut(&mut self) -> &mut SteeringTuning {
        &mut self.steering_profiles[self.steering_profile as usize]
    }

    pub fn reset_steering_profile(&mut self) {
        *self.steering_tuning_mut() = self.steering_profile.tuning();
    }

    pub fn load(ini_path: &Path) -> Self {
        *INI_PATH.write().unwrap_or_else(|e| e.into_inner()) = Some(ini_path.to_path_buf());
        if !ini_path.exists() {
            let _ = save_text(ini_path, DEFAULT_INI);
        }
        let text = std::fs::read_to_string(ini_path).unwrap_or_default();
        let loaded = Self::parse_with_env(&text, |k| std::env::var(k).ok());
        set_live(loaded);
        loaded
    }

    /// Saves to `GyroAim.ini`, editing the existing file in place.
    pub fn save(&self, ini_path: &Path) -> std::io::Result<()> {
        let existing = std::fs::read_to_string(ini_path).unwrap_or_else(|_| DEFAULT_INI.to_string());
        save_text(ini_path, &self.render_ini(&existing, |k| std::env::var(k).ok()))
    }

    /// Writes these settings into `existing` INI text. Values are replaced in
    /// place, so comments, ordering and unknown keys survive; missing keys are
    /// appended. A setting that only differs from the file because a
    /// `LARP_DS_GYRO_*` environment variable overrides it keeps the file's
    /// value, so a temporary override never gets saved permanently.
    pub fn render_ini(&self, existing: &str, env: impl Fn(&str) -> Option<String>) -> String {
        let file = Self::parse_with_env(existing, |_| None);
        let loaded = Self::parse_with_env(existing, env);
        let mut out = *self;
        macro_rules! keep_file_value {
            ($($($field:ident).+),* $(,)?) => {$(
                if self.$($field).+ == loaded.$($field).+ && loaded.$($field).+ != file.$($field).+ {
                    out.$($field).+ = file.$($field).+;
                }
            )*};
        }
        keep_file_value!(
            enabled, gain_x, gain_y, sniper_gain_x, sniper_gain_y, smoothing_ms, tightening_dps,
            deadzone_dps, accel_max,
            accel_min_dps, accel_max_dps, activation, space, driving, auto_calibrate, touch_gate, shoulder_clutch,
            steering, steering_invert, steering_touch_gate, steering_profile,
            plane.enabled, plane.roll_sensitivity, plane.pitch_sensitivity, plane.deadzone_deg,
            plane.roll_lock_deg, plane.pitch_lock_deg, plane.invert_roll, plane.invert_pitch, plane.touch_gate, menu_vk,
            keyboard_menu, controller_menu, native_menu, check_updates,
        );
        for index in 0..SteeringProfile::ALL.len() {
            let file = file.steering_profiles[index].values();
            let loaded = loaded.steering_profiles[index].values();
            let current = out.steering_profiles[index].values();
            out.steering_profiles[index] = SteeringTuning::from_values(std::array::from_fn(|i| {
                if current[i] == loaded[i] { file[i] } else { current[i] }
            }));
        }

        let values = out.ini_values();
        let mut written = vec![false; values.len()];
        let mut text = String::with_capacity(existing.len() + 256);
        for line in existing.lines() {
            let trimmed = line.trim_start();
            let entry = (!trimmed.starts_with(['#', ';', '['])).then(|| trimmed.split_once('=')).flatten();
            let known = entry.and_then(|(key, rest)| {
                let key = key.trim().to_ascii_lowercase();
                values.iter().position(|(name, _)| *name == key).map(|i| (i, rest))
            });
            match known {
                Some((i, rest)) => {
                    let indent = &line[..line.len() - trimmed.len()];
                    let comment = rest.find('#').map(|at| format!("  {}", &rest[at..])).unwrap_or_default();
                    text.push_str(&format!("{indent}{} = {}{comment}\n", values[i].0, values[i].1));
                    written[i] = true;
                }
                None => {
                    text.push_str(line);
                    text.push('\n');
                }
            }
        }
        for ((name, value), done) in values.iter().zip(&written) {
            if !done {
                text.push_str(&format!("{name} = {value}\n"));
            }
        }
        text
    }

    fn ini_values(&self) -> Vec<(&'static str, String)> {
        let mut values = vec![
            ("enabled", self.enabled.to_string()),
            ("menu_key", format_vk(self.menu_vk)),
            ("keyboard_menu", self.keyboard_menu.to_string()),
            ("controller_menu", self.controller_menu.to_string()),
            ("menu_ui", if self.native_menu { "auto" } else { "standalone" }.into()),
            ("check_updates", self.check_updates.to_string()),
            ("sensitivity_x", ((self.gain_x.abs() * 100.0).round() as i32).to_string()),
            ("sensitivity_y", ((self.gain_y.abs() * 100.0).round() as i32).to_string()),
            ("sniper_sensitivity_x", ((self.sniper_gain_x * 100.0).round() as i32).to_string()),
            ("sniper_sensitivity_y", ((self.sniper_gain_y * 100.0).round() as i32).to_string()),
            ("invert_x", (self.gain_x < 0.0).to_string()),
            ("invert_y", (self.gain_y < 0.0).to_string()),
            ("activation", self.activation.as_str().to_string()),
            ("driving", self.driving.as_str().to_string()),
            ("space", self.space.as_str().to_string()),
            ("smoothing_ms", format!("{:.1}", self.smoothing_ms)),
            ("tightening_dps", format!("{:.1}", self.tightening_dps)),
            ("deadzone_dps", format!("{:.1}", self.deadzone_dps)),
            ("accel", format!("{:.2}", self.accel_max)),
            ("accel_min_dps", format!("{:.1}", self.accel_min_dps)),
            ("accel_max_dps", format!("{:.1}", self.accel_max_dps)),
            ("auto_calibrate", self.auto_calibrate.to_string()),
            ("touch_gate", self.touch_gate.as_str().into()),
            ("shoulder_clutch", self.shoulder_clutch.to_string()),
            ("steering", self.steering.to_string()),
            ("steering_mode", self.steering_mode.key().into()),
            ("steering_profile", self.steering_profile.key().into()),
            ("steering_invert", self.steering_invert.to_string()),
            ("steering_touch_gate", self.steering_touch_gate.as_str().into()),
        ];
        macro_rules! flight_values {
            ($field:ident, $prefix:literal) => {[
                ($prefix, self.$field.enabled.to_string()),
                (concat!($prefix, "_roll_sensitivity"), format!("{:.2}", self.$field.roll_sensitivity)),
                (concat!($prefix, "_pitch_sensitivity"), format!("{:.2}", self.$field.pitch_sensitivity)),
                (concat!($prefix, "_deadzone_deg"), format!("{:.1}", self.$field.deadzone_deg)),
                (concat!($prefix, "_roll_lock_deg"), format!("{:.1}", self.$field.roll_lock_deg)),
                (concat!($prefix, "_pitch_lock_deg"), format!("{:.1}", self.$field.pitch_lock_deg)),
                (concat!($prefix, "_invert_roll"), self.$field.invert_roll.to_string()),
                (concat!($prefix, "_invert_pitch"), self.$field.invert_pitch.to_string()),
                (concat!($prefix, "_touch_gate"), self.$field.touch_gate.as_str().into()),
            ]};
        }
        values.extend(flight_values!(plane, "plane"));
        values.extend(flight_values!(helicopter, "helicopter"));
        for (keys, tuning) in STEERING_KEYS.into_iter().zip(self.steering_profiles) {
            values.extend(keys.into_iter().zip(tuning.values().map(|value| format!("{value:.2}"))));
        }
        self.motorcycle.write(&mut values, &MOTORCYCLE_KEYS);
        self.boat.write(&mut values, &BOAT_KEYS);
        values
    }

    pub fn parse_with_env(ini: &str, env: impl Fn(&str) -> Option<String>) -> Self {
        let map = parse_ini(ini);
        let get = |ini_key: &str, env_key: &str| -> Option<String> {
            (!env_key.is_empty()).then(|| env(env_key)).flatten()
                .filter(|v| !v.trim().is_empty())
                .or_else(|| map.get(ini_key).cloned())
        };
        let get_bool = |ini_key: &str, env_key: &str, default: bool| -> bool {
            get(ini_key, env_key)
                .and_then(|v| parse_bool(&v))
                .unwrap_or(default)
        };
        let get_f32 = |ini_key: &str, env_key: &str, default: f32, min: f32, max: f32| -> f32 {
            get(ini_key, env_key)
                .and_then(|v| v.trim().parse::<f32>().ok())
                .filter(|v| v.is_finite())
                .unwrap_or(default)
                .clamp(min, max)
        };
        let get_gain = |ini_key: &str, env_key: &str, default: f32| -> f32 {
            get(ini_key, env_key)
                .and_then(|v| v.trim().parse::<i32>().ok())
                .map_or(default, |pct| pct.clamp(1, 300) as f32 / 100.0)
        };

        let enabled = get_bool("enabled", "LARP_DS_GYRO", true);
        let invert_x = get_bool("invert_x", "LARP_DS_GYRO_INVERT_X", false);
        let invert_y = get_bool("invert_y", "LARP_DS_GYRO_INVERT_Y", false);
        let gain_x = get_gain("sensitivity_x", "LARP_DS_GYRO_X", 1.0);
        let gain_y = get_gain("sensitivity_y", "LARP_DS_GYRO_Y", 1.0);
        // Files from before these settings keep aiming snipers as they did.
        let sniper_gain_x = get_gain("sniper_sensitivity_x", "LARP_DS_GYRO_SNIPER_X", gain_x);
        let sniper_gain_y = get_gain("sniper_sensitivity_y", "LARP_DS_GYRO_SNIPER_Y", gain_y);
        let gain_x = if invert_x { -gain_x } else { gain_x };
        let gain_y = if invert_y { -gain_y } else { gain_y };
        let smoothing_ms = parse_smoothing_ms(get("smoothing_ms", "LARP_DS_GYRO_SMOOTHING").as_deref());
        let tightening_dps = get_f32("tightening_dps", "LARP_DS_GYRO_TIGHTENING", DEFAULT_TIGHTENING_DPS, 0.0, 20.0);
        let deadzone_dps = get_f32("deadzone_dps", "LARP_DS_GYRO_DEADZONE", DEFAULT_DEADZONE_DPS, 0.0, 5.0);
        let accel_max = get_f32("accel", "LARP_DS_GYRO_ACCEL", DEFAULT_ACCEL_MAX, 1.0, 4.0);
        let accel_min_dps = get_f32("accel_min_dps", "LARP_DS_GYRO_ACCEL_MIN", DEFAULT_ACCEL_MIN_DPS, 0.0, 100.0);
        let accel_max_dps = get_f32("accel_max_dps", "LARP_DS_GYRO_ACCEL_MAX", DEFAULT_ACCEL_MAX_DPS, 0.0, 300.0);
        let activation = get("activation", "LARP_DS_GYRO_ACTIVATION")
            .map(|v| ActivationMode::parse(&v))
            .unwrap_or_default();
        let space = get("space", "LARP_DS_GYRO_SPACE")
            .map(|v| GyroSpace::parse(&v))
            .unwrap_or_default();
        let driving = get("driving", "LARP_DS_GYRO_DRIVING")
            .map(|v| DrivingMode::parse(&v))
            .unwrap_or_default();
        let auto_calibrate = get_bool("auto_calibrate", "LARP_DS_GYRO_AUTOCAL", true);
        let get_touch_gate = |key, env_key| get(key, env_key).map_or_else(TouchGate::default, |value| TouchGate::parse(&value));
        let touch_gate = get_touch_gate("touch_gate", "LARP_DS_GYRO_TOUCH");
        let shoulder_clutch = get_bool("shoulder_clutch", "LARP_DS_GYRO_SHOULDER_CLUTCH", false);
        let steering = get_bool("steering", "LARP_DS_GYRO_STEERING", false);
        let steering_mode = map.get("steering_mode").map_or_else(SteeringMode::default, |value| SteeringMode::parse(value));
        let steering_profile = map.get("steering_profile").and_then(|value| {
            SteeringProfile::ALL.into_iter().find(|profile| value.eq_ignore_ascii_case(profile.key()))
        }).unwrap_or_default();
        let steering_profiles = SteeringProfile::ALL.map(|profile| {
            let defaults = profile.tuning().values();
            SteeringTuning::from_values(std::array::from_fn(|i| {
                let key = STEERING_KEYS[profile as usize][i];
                let value = if profile == steering_profile { get(key, STEERING_ENV[i]) } else { map.get(key).cloned() };
                let (min, max) = STEERING_RANGES[i];
                value.and_then(|v| v.trim().parse::<f32>().ok())
                    .filter(|number| number.is_finite())
                    .unwrap_or(defaults[i])
                    .clamp(min, max)
            }))
        });
        let steering_invert = get_bool("steering_invert", "LARP_DS_GYRO_STEERING_INVERT", false);
        let steering_touch_gate = get_touch_gate("steering_touch_gate", "LARP_DS_GYRO_STEERING_TOUCH");
        let plane = PlaneSettings {
            enabled: get_bool("plane", "LARP_DS_GYRO_PLANE", false),
            roll_sensitivity: get_f32("plane_roll_sensitivity", "LARP_DS_GYRO_PLANE_ROLL_SENS", 1.0, 0.2, 5.0),
            pitch_sensitivity: get_f32("plane_pitch_sensitivity", "LARP_DS_GYRO_PLANE_PITCH_SENS", 1.0, 0.2, 5.0),
            deadzone_deg: get_f32("plane_deadzone_deg", "LARP_DS_GYRO_PLANE_DEADZONE", DEFAULT_PLANE_DEADZONE_DEG, 0.0, 15.0),
            roll_lock_deg: get_f32("plane_roll_lock_deg", "LARP_DS_GYRO_PLANE_ROLL_LOCK", DEFAULT_PLANE_ROLL_LOCK_DEG, 10.0, 90.0),
            pitch_lock_deg: get_f32("plane_pitch_lock_deg", "LARP_DS_GYRO_PLANE_PITCH_LOCK", DEFAULT_PLANE_PITCH_LOCK_DEG, 10.0, 90.0),
            invert_roll: get_bool("plane_invert_roll", "LARP_DS_GYRO_PLANE_INVERT_ROLL", false),
            invert_pitch: get_bool("plane_invert_pitch", "LARP_DS_GYRO_PLANE_INVERT_PITCH", false),
            touch_gate: get_touch_gate("plane_touch_gate", "LARP_DS_GYRO_PLANE_TOUCH"),
        };
        let helicopter = PlaneSettings {
            enabled: get_bool("helicopter", "", false),
            roll_sensitivity: get_f32("helicopter_roll_sensitivity", "", 1.0, 0.2, 5.0),
            pitch_sensitivity: get_f32("helicopter_pitch_sensitivity", "", 1.0, 0.2, 5.0),
            deadzone_deg: get_f32("helicopter_deadzone_deg", "", DEFAULT_PLANE_DEADZONE_DEG, 0.0, 15.0),
            roll_lock_deg: get_f32("helicopter_roll_lock_deg", "", DEFAULT_PLANE_ROLL_LOCK_DEG, 10.0, 90.0),
            pitch_lock_deg: get_f32("helicopter_pitch_lock_deg", "", DEFAULT_PLANE_PITCH_LOCK_DEG, 10.0, 90.0),
            invert_roll: get_bool("helicopter_invert_roll", "", false),
            invert_pitch: get_bool("helicopter_invert_pitch", "", false),
            touch_gate: get_touch_gate("helicopter_touch_gate", ""),
        };
        let menu_vk = get("menu_key", "LARP_DS_GYRO_MENU_KEY")
            .map(|v| parse_vk(&v))
            .unwrap_or(Some(DEFAULT_MENU_VK));
        let keyboard_menu = get_bool("keyboard_menu", "LARP_DS_GYRO_KEYBOARD_MENU", true);
        let controller_menu = get_bool("controller_menu", "LARP_DS_GYRO_CONTROLLER_MENU", true);
        let check_updates = get_bool("check_updates", "LARP_DS_GYRO_UPDATES", true);
        let native_menu = get("menu_ui", "LARP_DS_GYRO_MENU_UI")
            .is_none_or(|value| !value.eq_ignore_ascii_case("standalone"));

        Self {
            enabled,
            gain_x,
            gain_y,
            sniper_gain_x,
            sniper_gain_y,
            smoothing_ms,
            tightening_dps,
            deadzone_dps,
            accel_max,
            accel_min_dps,
            accel_max_dps,
            activation,
            space,
            driving,
            auto_calibrate,
            touch_gate,
            shoulder_clutch,
            steering,
            steering_mode,
            steering_profile,
            steering_profiles,
            steering_invert,
            steering_touch_gate,
            plane,
            helicopter,
            motorcycle: LateralSettings::read(&map, &MOTORCYCLE_KEYS),
            boat: LateralSettings::read(&map, &BOAT_KEYS),
            menu_vk,
            keyboard_menu,
            controller_menu,
            native_menu,
            check_updates,
        }
    }

    /// Horizontal and vertical gain, negative where inverted.
    #[inline]
    pub fn gains(self, sniper: bool) -> [f32; 2] {
        if sniper {
            [self.sniper_gain_x.copysign(self.gain_x), self.sniper_gain_y.copysign(self.gain_y)]
        } else {
            [self.gain_x, self.gain_y]
        }
    }

    #[inline]
    pub fn accel_scale(self, speed_dps: f32) -> f32 {
        if !speed_dps.is_finite() || self.accel_max <= 1.0 || speed_dps <= self.accel_min_dps {
            return 1.0;
        }
        let span = self.accel_max_dps - self.accel_min_dps;
        if span <= 1e-3 {
            return self.accel_max;
        }
        let t = ((speed_dps - self.accel_min_dps) / span).clamp(0.0, 1.0);
        1.0 + t * (self.accel_max - 1.0)
    }
}

#[cfg(pengvin)]
mod host_config {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::{LazyLock, RwLock};

    use crate::pengvin::abi::{self, Config, ConfigId, Utf8};

    use super::{ActivationMode, DrivingMode, GyroSpace, Settings, SteeringTuning, TouchGate, mutate_live, update_and_save};

    const ACTIVATION_OPTIONS: [Utf8; 4] = [
        Utf8::new("Hold L2"),
        Utf8::new("Weapon Held"),
        Utf8::new("L2 or Weapon"),
        Utf8::new("Always On"),
    ];
    const DRIVING_OPTIONS: [Utf8; 3] = [
        Utf8::new("R3 Toggle"),
        Utf8::new("L2 Hold"),
        Utf8::new("Off"),
    ];
    const SPACE_OPTIONS: [Utf8; 3] = [
        Utf8::new("Player Space"),
        Utf8::new("World Space"),
        Utf8::new("Local Pad"),
    ];

    #[derive(Clone, Copy, Default)]
    pub struct ConfigIds {
        pub enabled: Option<ConfigId>,
        pub sensitivity_x: Option<ConfigId>,
        pub sensitivity_y: Option<ConfigId>,
        pub sniper_sensitivity_x: Option<ConfigId>,
        pub sniper_sensitivity_y: Option<ConfigId>,
        pub invert_x: Option<ConfigId>,
        pub invert_y: Option<ConfigId>,
        pub activation: Option<ConfigId>,
        pub driving: Option<ConfigId>,
        pub space: Option<ConfigId>,
        pub smoothing_ms: Option<ConfigId>,
        pub tightening_dps: Option<ConfigId>,
        pub deadzone_dps: Option<ConfigId>,
        pub accel: Option<ConfigId>,
        pub accel_min_dps: Option<ConfigId>,
        pub accel_max_dps: Option<ConfigId>,
        pub auto_calibrate: Option<ConfigId>,
        pub touch_gate: Option<ConfigId>,
        pub steering: Option<ConfigId>,
        pub steering_sensitivity: Option<ConfigId>,
        pub steering_deadzone_deg: Option<ConfigId>,
        pub steering_lock_deg: Option<ConfigId>,
    }

    static BINDING: LazyLock<RwLock<Option<(Config, ConfigIds)>>> = LazyLock::new(RwLock::default);

    pub fn clear_binding() {
        *BINDING.write().unwrap_or_else(|e| e.into_inner()) = None;
    }

    fn binding() -> Option<(Config, ConfigIds)> {
        *BINDING.read().unwrap_or_else(|e| e.into_inner())
    }

    impl ActivationMode {
        pub const fn from_index(idx: u32) -> Self {
            match idx {
                1 => Self::WeaponHeld,
                2 => Self::L2OrWeapon,
                3 => Self::AlwaysOn,
                _ => Self::L2Hold,
            }
        }
        pub const fn index(self) -> u32 {
            match self {
                Self::L2Hold => 0,
                Self::WeaponHeld => 1,
                Self::L2OrWeapon => 2,
                Self::AlwaysOn => 3,
            }
        }
    }

    impl DrivingMode {
        pub const fn from_index(idx: u32) -> Self {
            match idx {
                1 => Self::L2Hold,
                2 => Self::Off,
                _ => Self::R3Toggle,
            }
        }
        pub const fn index(self) -> u32 {
            match self {
                Self::R3Toggle => 0,
                Self::L2Hold => 1,
                Self::Off => 2,
            }
        }
    }

    impl GyroSpace {
        pub const fn from_index(idx: u32) -> Self {
            match idx {
                1 => Self::World,
                2 => Self::Local,
                _ => Self::Player,
            }
        }
        pub const fn index(self) -> u32 {
            match self {
                Self::Player => 0,
                Self::World => 1,
                Self::Local => 2,
            }
        }
    }

    impl Settings {
        fn sens_x_pct(self) -> i32 {
            (self.gain_x.abs() * 100.0).round().clamp(1.0, 300.0) as i32
        }
        fn sens_y_pct(self) -> i32 {
            (self.gain_y.abs() * 100.0).round().clamp(1.0, 300.0) as i32
        }
        fn sniper_sens_x_pct(self) -> i32 {
            (self.sniper_gain_x * 100.0).round().clamp(1.0, 300.0) as i32
        }
        fn sniper_sens_y_pct(self) -> i32 {
            (self.sniper_gain_y * 100.0).round().clamp(1.0, 300.0) as i32
        }
        fn invert_x(self) -> bool {
            self.gain_x < 0.0
        }
        fn invert_y(self) -> bool {
            self.gain_y < 0.0
        }
        fn set_sens_x_pct(&mut self, pct: i32) {
            let sign = if self.gain_x < 0.0 { -1.0 } else { 1.0 };
            self.gain_x = (pct.clamp(1, 300) as f32 / 100.0) * sign;
        }
        fn set_sens_y_pct(&mut self, pct: i32) {
            let sign = if self.gain_y < 0.0 { -1.0 } else { 1.0 };
            self.gain_y = (pct.clamp(1, 300) as f32 / 100.0) * sign;
        }
        fn set_sniper_sens_x_pct(&mut self, pct: i32) {
            self.sniper_gain_x = pct.clamp(1, 300) as f32 / 100.0;
        }
        fn set_sniper_sens_y_pct(&mut self, pct: i32) {
            self.sniper_gain_y = pct.clamp(1, 300) as f32 / 100.0;
        }
        fn set_invert_x(&mut self, invert: bool) {
            let mag = self.gain_x.abs().clamp(0.01, 3.0);
            self.gain_x = if invert { -mag } else { mag };
        }
        fn set_invert_y(&mut self, invert: bool) {
            let mag = self.gain_y.abs().clamp(0.01, 3.0);
            self.gain_y = if invert { -mag } else { mag };
        }
    }

    fn guard(f: impl FnOnce()) {
        let _ = catch_unwind(AssertUnwindSafe(f));
    }

    unsafe extern "C" fn on_enabled(_: usize, _: ConfigId, v: bool) {
        guard(|| mutate_and_persist(|s| s.enabled = v));
    }
    unsafe extern "C" fn on_sens_x(_: usize, _: ConfigId, v: i64) {
        guard(|| mutate_and_persist(|s| s.set_sens_x_pct(v.clamp(1, 300) as i32)));
    }
    unsafe extern "C" fn on_sens_y(_: usize, _: ConfigId, v: i64) {
        guard(|| mutate_and_persist(|s| s.set_sens_y_pct(v.clamp(1, 300) as i32)));
    }
    unsafe extern "C" fn on_sniper_sens_x(_: usize, _: ConfigId, v: i64) {
        guard(|| mutate_and_persist(|s| s.set_sniper_sens_x_pct(v.clamp(1, 300) as i32)));
    }
    unsafe extern "C" fn on_sniper_sens_y(_: usize, _: ConfigId, v: i64) {
        guard(|| mutate_and_persist(|s| s.set_sniper_sens_y_pct(v.clamp(1, 300) as i32)));
    }
    unsafe extern "C" fn on_invert_x(_: usize, _: ConfigId, v: bool) {
        guard(|| mutate_and_persist(|s| s.set_invert_x(v)));
    }
    unsafe extern "C" fn on_invert_y(_: usize, _: ConfigId, v: bool) {
        guard(|| mutate_and_persist(|s| s.set_invert_y(v)));
    }
    unsafe extern "C" fn on_activation(_: usize, _: ConfigId, v: u32) {
        guard(|| mutate_and_persist(|s| s.activation = ActivationMode::from_index(v)));
    }
    unsafe extern "C" fn on_driving(_: usize, _: ConfigId, v: u32) {
        guard(|| mutate_and_persist(|s| s.driving = DrivingMode::from_index(v)));
    }
    unsafe extern "C" fn on_space(_: usize, _: ConfigId, v: u32) {
        guard(|| mutate_and_persist(|s| s.space = GyroSpace::from_index(v)));
    }
    unsafe extern "C" fn on_smoothing(_: usize, _: ConfigId, v: f64) {
        guard(|| mutate_and_persist(|s| s.smoothing_ms = (v as f32).clamp(0.0, 50.0)));
    }
    unsafe extern "C" fn on_tightening(_: usize, _: ConfigId, v: f64) {
        guard(|| mutate_and_persist(|s| s.tightening_dps = (v as f32).clamp(0.0, 20.0)));
    }
    unsafe extern "C" fn on_deadzone(_: usize, _: ConfigId, v: f64) {
        guard(|| mutate_and_persist(|s| s.deadzone_dps = (v as f32).clamp(0.0, 5.0)));
    }
    unsafe extern "C" fn on_accel(_: usize, _: ConfigId, v: f64) {
        guard(|| mutate_and_persist(|s| s.accel_max = (v as f32).clamp(1.0, 4.0)));
    }
    unsafe extern "C" fn on_accel_min(_: usize, _: ConfigId, v: f64) {
        guard(|| mutate_and_persist(|s| s.accel_min_dps = (v as f32).clamp(0.0, 100.0)));
    }
    unsafe extern "C" fn on_accel_max(_: usize, _: ConfigId, v: f64) {
        guard(|| mutate_and_persist(|s| s.accel_max_dps = (v as f32).clamp(0.0, 300.0)));
    }
    unsafe extern "C" fn on_auto_calibrate(_: usize, _: ConfigId, v: bool) {
        guard(|| mutate_and_persist(|s| s.auto_calibrate = v));
    }
    unsafe extern "C" fn on_touch_gate(_: usize, _: ConfigId, v: bool) {
        guard(|| mutate_and_persist(|s| s.touch_gate = v.into()));
    }
    unsafe extern "C" fn on_steering(_: usize, _: ConfigId, v: bool) {
        guard(|| mutate_and_persist(|s| s.steering = v));
    }
    unsafe extern "C" fn on_steering_sens(_: usize, _: ConfigId, v: f64) {
        guard(|| mutate_and_persist(|s| s.steering_tuning_mut().sensitivity = (v as f32).clamp(0.2, 5.0)));
    }
    unsafe extern "C" fn on_steering_dz(_: usize, _: ConfigId, v: f64) {
        guard(|| mutate_and_persist(|s| s.steering_tuning_mut().deadzone_deg = (v as f32).clamp(0.0, 15.0)));
    }
    unsafe extern "C" fn on_steering_lock(_: usize, _: ConfigId, v: f64) {
        guard(|| mutate_and_persist(|s| s.steering_tuning_mut().lock_deg = (v as f32).clamp(10.0, 90.0)));
    }
    unsafe extern "C" fn on_recenter_button(_: usize, _: ConfigId) {
        guard(crate::steering::request_recenter);
    }
    unsafe extern "C" fn on_reset_button(_: usize, _: ConfigId) {
        guard(|| update_and_save(Settings::default()));
    }

    fn mutate_and_persist(f: impl FnOnce(&mut Settings)) {
        mutate_live(f);
        let s = super::current();
        if let Some(path) = super::ini_path_clone() {
            let _ = s.save(&path);
        }
    }

    /// Registers GyroAim settings with PengVIn's `ConfigApi` so they appear in
    /// Pause -> Settings -> PengVIn -> Mods -> GyroAim and stay in sync with
    /// `GyroAim.ini`. `first_start`: that file did not exist before this start.
    /// Returns the settings to use live.
    pub fn register(host: &abi::Host, first_start: bool) -> Settings {
        let Some(cfg) = host.config else {
            return super::current();
        };
        let d = Settings::default();
        let tuning = d.steering_tuning();
        let ids = ConfigIds {
            enabled: cfg.register_bool(
                "enabled",
                "Enable GyroAim",
                "Enable or disable 6-DOF gyro aiming.",
                d.enabled,
                Some(on_enabled),
                0,
            ),
            sensitivity_x: cfg.register_int(
                "sensitivity_x",
                "Horizontal Sensitivity (%)",
                "Horizontal gyro sensitivity multiplier in percent (1-300).",
                i64::from(d.sens_x_pct()),
                1,
                300,
                5,
                Some(on_sens_x),
                0,
            ),
            sensitivity_y: cfg.register_int(
                "sensitivity_y",
                "Vertical Sensitivity (%)",
                "Vertical gyro sensitivity multiplier in percent (1-300).",
                i64::from(d.sens_y_pct()),
                1,
                300,
                5,
                Some(on_sens_y),
                0,
            ),
            sniper_sensitivity_x: cfg.register_int(
                "sniper_sensitivity_x",
                "Sniper Horizontal Sensitivity (%)",
                "Horizontal gyro sensitivity while aiming a sniper rifle (1-300).",
                i64::from(d.sniper_sens_x_pct()),
                1,
                300,
                5,
                Some(on_sniper_sens_x),
                0,
            ),
            sniper_sensitivity_y: cfg.register_int(
                "sniper_sensitivity_y",
                "Sniper Vertical Sensitivity (%)",
                "Vertical gyro sensitivity while aiming a sniper rifle (1-300).",
                i64::from(d.sniper_sens_y_pct()),
                1,
                300,
                5,
                Some(on_sniper_sens_y),
                0,
            ),
            invert_x: cfg.register_bool(
                "invert_x",
                "Invert Horizontal Axis",
                "Invert horizontal gyro yaw movement.",
                d.invert_x(),
                Some(on_invert_x),
                0,
            ),
            invert_y: cfg.register_bool(
                "invert_y",
                "Invert Vertical Axis",
                "Invert vertical gyro pitch movement.",
                d.invert_y(),
                Some(on_invert_y),
                0,
            ),
            activation: cfg.register_choice(
                "activation",
                "On-Foot Activation",
                "When gyro aiming activates on foot and in passenger seats.",
                &ACTIVATION_OPTIONS,
                d.activation.index(),
                Some(on_activation),
                0,
            ),
            driving: cfg.register_choice(
                "driving",
                "Driving Mode",
                "When gyro aiming activates in a driver or pilot seat.",
                &DRIVING_OPTIONS,
                d.driving.index(),
                Some(on_driving),
                0,
            ),
            space: cfg.register_choice(
                "space",
                "Gyro Space",
                "Coordinate projection space for gyro yaw and pitch.",
                &SPACE_OPTIONS,
                d.space.index(),
                Some(on_space),
                0,
            ),
            smoothing_ms: cfg.register_float(
                "smoothing_ms",
                "Smoothing (ms)",
                "Low-pass smoothing window in milliseconds (0 disables smoothing).",
                f64::from(d.smoothing_ms),
                0.0,
                50.0,
                1.0,
                Some(on_smoothing),
                0,
            ),
            tightening_dps: cfg.register_float(
                "tightening_dps",
                "Tightening (deg/s)",
                "Small-movement stabilization threshold in degrees per second.",
                f64::from(d.tightening_dps),
                0.0,
                20.0,
                0.5,
                Some(on_tightening),
                0,
            ),
            deadzone_dps: cfg.register_float(
                "deadzone_dps",
                "Deadzone (deg/s)",
                "Speed deadzone in degrees per second.",
                f64::from(d.deadzone_dps),
                0.0,
                5.0,
                0.1,
                Some(on_deadzone),
                0,
            ),
            accel: cfg.register_float(
                "accel",
                "Acceleration Multiplier",
                "Fast-turn acceleration multiplier (1.0 is linear).",
                f64::from(d.accel_max),
                1.0,
                4.0,
                0.1,
                Some(on_accel),
                0,
            ),
            accel_min_dps: cfg.register_float(
                "accel_min_dps",
                "Accel Min Speed (deg/s)",
                "Angular speed where acceleration starts ramping.",
                f64::from(d.accel_min_dps),
                0.0,
                100.0,
                1.0,
                Some(on_accel_min),
                0,
            ),
            accel_max_dps: cfg.register_float(
                "accel_max_dps",
                "Accel Max Speed (deg/s)",
                "Angular speed where acceleration reaches its maximum.",
                f64::from(d.accel_max_dps),
                0.0,
                300.0,
                5.0,
                Some(on_accel_max),
                0,
            ),
            auto_calibrate: cfg.register_bool(
                "auto_calibrate",
                "Auto-Calibrate Rest Bias",
                "Automatically learn tiny rest gyro drift while inactive.",
                d.auto_calibrate,
                Some(on_auto_calibrate),
                0,
            ),
            touch_gate: cfg.register_bool(
                "touch_gate",
                "Touchpad Ratcheting",
                "Only aim while a finger touches the DualSense or DualShock 4 touchpad.",
                d.touch_gate == TouchGate::WhileTouched,
                Some(on_touch_gate),
                0,
            ),
            steering: cfg.register_bool(
                "steering",
                "Tilt Steering While Driving",
                "Tilt the controller left/right to steer while driving (pauses gyro aiming while driving).",
                d.steering,
                Some(on_steering),
                0,
            ),
            steering_sensitivity: cfg.register_float(
                "steering_sensitivity",
                "Steering Sensitivity",
                "Tilt steering sensitivity multiplier.",
                f64::from(tuning.sensitivity),
                0.2,
                5.0,
                0.1,
                Some(on_steering_sens),
                0,
            ),
            steering_deadzone_deg: cfg.register_float(
                "steering_deadzone_deg",
                "Steering Deadzone (deg)",
                "Center tilt deadzone in degrees for steering.",
                f64::from(tuning.deadzone_deg),
                0.0,
                15.0,
                0.5,
                Some(on_steering_dz),
                0,
            ),
            steering_lock_deg: cfg.register_float(
                "steering_lock_deg",
                "Steering Lock Angle (deg)",
                "Tilt angle in degrees for full steering lock.",
                f64::from(tuning.lock_deg),
                10.0,
                90.0,
                5.0,
                Some(on_steering_lock),
                0,
            ),
        };
        let _ = cfg.register_button(
            "recenter_steering",
            "Recenter Tilt Steering",
            "Set the current controller angle as straight ahead for tilt steering.",
            Some(on_recenter_button),
            0,
        );
        let _ = cfg.register_button(
            "reset_defaults",
            "Reset Settings to Defaults",
            "Restore all GyroAim settings to their default values.",
            Some(on_reset_button),
            0,
        );
        *BINDING.write().unwrap_or_else(|e| e.into_inner()) = Some((cfg, ids));

        // PengVIn restores saved values without firing callbacks. They only win over a
        // `GyroAim.ini` that was just created (settings kept from the community port).
        // Later every change is saved to the INI too, so the INI is never older, and it
        // may have been edited by hand since: then it seeds the host config.
        if first_start && host_has_saved_settings(cfg, ids, d) {
            let mut s = read_host(cfg, ids, d);
            let ini = super::current();
            s.menu_vk = ini.menu_vk;
            s.check_updates = ini.check_updates;
            apply_env_overrides(&mut s);
            if let Some(path) = super::ini_path_clone() {
                let _ = s.save(&path);
            }
            super::set_live(s);
            s
        } else {
            let mut s = super::current();
            apply_env_overrides(&mut s);
            if let Some(path) = super::ini_path_clone() {
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                sync_to_host(Settings::parse_with_env(&text, |_| None));
            }
            super::set_live(s);
            s
        }
    }

    fn host_has_saved_settings(cfg: Config, ids: ConfigIds, d: Settings) -> bool {
        let tuning = d.steering_tuning();
        ids.enabled.is_some_and(|id| cfg.get_bool(id) != d.enabled)
            || ids.sensitivity_x.is_some_and(|id| cfg.get_int(id) != i64::from(d.sens_x_pct()))
            || ids.sensitivity_y.is_some_and(|id| cfg.get_int(id) != i64::from(d.sens_y_pct()))
            || ids
                .sniper_sensitivity_x
                .is_some_and(|id| cfg.get_int(id) != i64::from(d.sniper_sens_x_pct()))
            || ids
                .sniper_sensitivity_y
                .is_some_and(|id| cfg.get_int(id) != i64::from(d.sniper_sens_y_pct()))
            || ids.invert_x.is_some_and(|id| cfg.get_bool(id) != d.invert_x())
            || ids.invert_y.is_some_and(|id| cfg.get_bool(id) != d.invert_y())
            || ids.activation.is_some_and(|id| cfg.get_choice(id) != d.activation.index())
            || ids.driving.is_some_and(|id| cfg.get_choice(id) != d.driving.index())
            || ids.space.is_some_and(|id| cfg.get_choice(id) != d.space.index())
            || ids.smoothing_ms.is_some_and(|id| cfg.get_float(id) != f64::from(d.smoothing_ms))
            || ids.tightening_dps.is_some_and(|id| cfg.get_float(id) != f64::from(d.tightening_dps))
            || ids.deadzone_dps.is_some_and(|id| cfg.get_float(id) != f64::from(d.deadzone_dps))
            || ids.accel.is_some_and(|id| cfg.get_float(id) != f64::from(d.accel_max))
            || ids.accel_min_dps.is_some_and(|id| cfg.get_float(id) != f64::from(d.accel_min_dps))
            || ids.accel_max_dps.is_some_and(|id| cfg.get_float(id) != f64::from(d.accel_max_dps))
            || ids.auto_calibrate.is_some_and(|id| cfg.get_bool(id) != d.auto_calibrate)
            || ids.touch_gate.is_some_and(|id| cfg.get_bool(id) != (d.touch_gate == TouchGate::WhileTouched))
            || ids.steering.is_some_and(|id| cfg.get_bool(id) != d.steering)
            || ids
                .steering_sensitivity
                .is_some_and(|id| cfg.get_float(id) != f64::from(tuning.sensitivity))
            || ids
                .steering_deadzone_deg
                .is_some_and(|id| cfg.get_float(id) != f64::from(tuning.deadzone_deg))
            || ids
                .steering_lock_deg
                .is_some_and(|id| cfg.get_float(id) != f64::from(tuning.lock_deg))
    }

    fn read_host(cfg: Config, ids: ConfigIds, d: Settings) -> Settings {
        let mut s = d;
        if let Some(id) = ids.enabled {
            s.enabled = cfg.get_bool(id);
        }
        if let Some(id) = ids.sensitivity_x {
            s.set_sens_x_pct(cfg.get_int(id).clamp(1, 300) as i32);
        }
        if let Some(id) = ids.sensitivity_y {
            s.set_sens_y_pct(cfg.get_int(id).clamp(1, 300) as i32);
        }
        if let Some(id) = ids.sniper_sensitivity_x {
            s.set_sniper_sens_x_pct(cfg.get_int(id).clamp(1, 300) as i32);
        }
        if let Some(id) = ids.sniper_sensitivity_y {
            s.set_sniper_sens_y_pct(cfg.get_int(id).clamp(1, 300) as i32);
        }
        if let Some(id) = ids.invert_x {
            s.set_invert_x(cfg.get_bool(id));
        }
        if let Some(id) = ids.invert_y {
            s.set_invert_y(cfg.get_bool(id));
        }
        if let Some(id) = ids.activation {
            s.activation = ActivationMode::from_index(cfg.get_choice(id));
        }
        if let Some(id) = ids.driving {
            s.driving = DrivingMode::from_index(cfg.get_choice(id));
        }
        if let Some(id) = ids.space {
            s.space = GyroSpace::from_index(cfg.get_choice(id));
        }
        let f32_field = |id: Option<ConfigId>, fallback: f32, min: f32, max: f32| {
            id.map(|id| cfg.get_float(id) as f32)
                .filter(|v| v.is_finite())
                .unwrap_or(fallback)
                .clamp(min, max)
        };
        s.smoothing_ms = f32_field(ids.smoothing_ms, d.smoothing_ms, 0.0, 50.0);
        s.tightening_dps = f32_field(ids.tightening_dps, d.tightening_dps, 0.0, 20.0);
        s.deadzone_dps = f32_field(ids.deadzone_dps, d.deadzone_dps, 0.0, 5.0);
        s.accel_max = f32_field(ids.accel, d.accel_max, 1.0, 4.0);
        s.accel_min_dps = f32_field(ids.accel_min_dps, d.accel_min_dps, 0.0, 100.0);
        s.accel_max_dps = f32_field(ids.accel_max_dps, d.accel_max_dps, 0.0, 300.0);
        if let Some(id) = ids.auto_calibrate {
            s.auto_calibrate = cfg.get_bool(id);
        }
        if let Some(id) = ids.touch_gate {
            s.touch_gate = cfg.get_bool(id).into();
        }
        if let Some(id) = ids.steering {
            s.steering = cfg.get_bool(id);
        }
        let defaults = d.steering_tuning();
        let tuning = s.steering_tuning_mut();
        tuning.sensitivity = f32_field(ids.steering_sensitivity, defaults.sensitivity, 0.2, 5.0);
        tuning.deadzone_deg = f32_field(ids.steering_deadzone_deg, defaults.deadzone_deg, 0.0, 15.0);
        tuning.lock_deg = f32_field(ids.steering_lock_deg, defaults.lock_deg, 10.0, 90.0);
        s
    }

    fn apply_env_overrides(s: &mut Settings) {
        let env = Settings::parse_with_env("", |k| std::env::var(k).ok());
        let d = Settings::default();
        macro_rules! apply {
            ($($field:ident),* $(,)?) => {$(
                if env.$field != d.$field {
                    s.$field = env.$field;
                }
            )*};
        }
        apply!(
            enabled,
            gain_x,
            gain_y,
            sniper_gain_x,
            sniper_gain_y,
            smoothing_ms,
            tightening_dps,
            deadzone_dps,
            accel_max,
            accel_min_dps,
            accel_max_dps,
            activation,
            space,
            driving,
            auto_calibrate,
            touch_gate,
            steering,
            steering_invert,
            steering_touch_gate,
            shoulder_clutch,
            menu_vk,
            keyboard_menu,
            controller_menu,
            check_updates,
        );
        let values = s.steering_tuning().values();
        let overrides = env.steering_tuning().values();
        let defaults = d.steering_tuning().values();
        *s.steering_tuning_mut() = SteeringTuning::from_values(std::array::from_fn(|i| {
            if overrides[i] != defaults[i] { overrides[i] } else { values[i] }
        }));
    }

    /// Pushes every registered setting to the host (used when seeding a new
    /// PengVIn config from `GyroAim.ini` and on Reset to Defaults).
    pub fn sync_to_host(s: Settings) {
        let Some((cfg, ids)) = binding() else {
            return;
        };
        if let Some(id) = ids.enabled {
            cfg.set_bool(id, s.enabled);
        }
        if let Some(id) = ids.sensitivity_x {
            cfg.set_int(id, i64::from(s.sens_x_pct()));
        }
        if let Some(id) = ids.sensitivity_y {
            cfg.set_int(id, i64::from(s.sens_y_pct()));
        }
        if let Some(id) = ids.sniper_sensitivity_x {
            cfg.set_int(id, i64::from(s.sniper_sens_x_pct()));
        }
        if let Some(id) = ids.sniper_sensitivity_y {
            cfg.set_int(id, i64::from(s.sniper_sens_y_pct()));
        }
        if let Some(id) = ids.invert_x {
            cfg.set_bool(id, s.invert_x());
        }
        if let Some(id) = ids.invert_y {
            cfg.set_bool(id, s.invert_y());
        }
        if let Some(id) = ids.activation {
            cfg.set_choice(id, s.activation.index());
        }
        if let Some(id) = ids.driving {
            cfg.set_choice(id, s.driving.index());
        }
        if let Some(id) = ids.space {
            cfg.set_choice(id, s.space.index());
        }
        if let Some(id) = ids.smoothing_ms {
            cfg.set_float(id, f64::from(s.smoothing_ms));
        }
        if let Some(id) = ids.tightening_dps {
            cfg.set_float(id, f64::from(s.tightening_dps));
        }
        if let Some(id) = ids.deadzone_dps {
            cfg.set_float(id, f64::from(s.deadzone_dps));
        }
        if let Some(id) = ids.accel {
            cfg.set_float(id, f64::from(s.accel_max));
        }
        if let Some(id) = ids.accel_min_dps {
            cfg.set_float(id, f64::from(s.accel_min_dps));
        }
        if let Some(id) = ids.accel_max_dps {
            cfg.set_float(id, f64::from(s.accel_max_dps));
        }
        if let Some(id) = ids.auto_calibrate {
            cfg.set_bool(id, s.auto_calibrate);
        }
        if let Some(id) = ids.touch_gate {
            cfg.set_bool(id, s.touch_gate == TouchGate::WhileTouched);
        }
        if let Some(id) = ids.steering {
            cfg.set_bool(id, s.steering);
        }
        let tuning = s.steering_tuning();
        if let Some(id) = ids.steering_sensitivity {
            cfg.set_float(id, f64::from(tuning.sensitivity));
        }
        if let Some(id) = ids.steering_deadzone_deg {
            cfg.set_float(id, f64::from(tuning.deadzone_deg));
        }
        if let Some(id) = ids.steering_lock_deg {
            cfg.set_float(id, f64::from(tuning.lock_deg));
        }
    }

    /// Pushes only settings that changed relative to the INI file, so a
    /// `LARP_DS_GYRO_*` override on an untouched setting is never baked in.
    pub fn sync_changed_to_host(new: Settings, old: Settings) {
        let Some((cfg, ids)) = binding() else {
            return;
        };
        let new_tuning = new.steering_tuning();
        let old_tuning = old.steering_tuning();
        let new_touch_gate = new.touch_gate == TouchGate::WhileTouched;
        let old_touch_gate = old.touch_gate == TouchGate::WhileTouched;
        macro_rules! changed {
            ($($id:ident => ($cmp:expr, $set:ident, $val:expr)),* $(,)?) => {$(
                if $cmp
                    && let Some(id) = ids.$id
                {
                    cfg.$set(id, $val);
                }
            )*};
        }
        changed!(
            enabled => (new.enabled != old.enabled, set_bool, new.enabled),
            sensitivity_x => (new.sens_x_pct() != old.sens_x_pct(), set_int, i64::from(new.sens_x_pct())),
            sensitivity_y => (new.sens_y_pct() != old.sens_y_pct(), set_int, i64::from(new.sens_y_pct())),
            sniper_sensitivity_x => (new.sniper_sens_x_pct() != old.sniper_sens_x_pct(), set_int, i64::from(new.sniper_sens_x_pct())),
            sniper_sensitivity_y => (new.sniper_sens_y_pct() != old.sniper_sens_y_pct(), set_int, i64::from(new.sniper_sens_y_pct())),
            invert_x => (new.invert_x() != old.invert_x(), set_bool, new.invert_x()),
            invert_y => (new.invert_y() != old.invert_y(), set_bool, new.invert_y()),
            activation => (new.activation != old.activation, set_choice, new.activation.index()),
            driving => (new.driving != old.driving, set_choice, new.driving.index()),
            space => (new.space != old.space, set_choice, new.space.index()),
            smoothing_ms => (new.smoothing_ms != old.smoothing_ms, set_float, f64::from(new.smoothing_ms)),
            tightening_dps => (new.tightening_dps != old.tightening_dps, set_float, f64::from(new.tightening_dps)),
            deadzone_dps => (new.deadzone_dps != old.deadzone_dps, set_float, f64::from(new.deadzone_dps)),
            accel => (new.accel_max != old.accel_max, set_float, f64::from(new.accel_max)),
            accel_min_dps => (new.accel_min_dps != old.accel_min_dps, set_float, f64::from(new.accel_min_dps)),
            accel_max_dps => (new.accel_max_dps != old.accel_max_dps, set_float, f64::from(new.accel_max_dps)),
            auto_calibrate => (new.auto_calibrate != old.auto_calibrate, set_bool, new.auto_calibrate),
            touch_gate => (new_touch_gate != old_touch_gate, set_bool, new_touch_gate),
            steering => (new.steering != old.steering, set_bool, new.steering),
            steering_sensitivity => (new_tuning.sensitivity != old_tuning.sensitivity, set_float, f64::from(new_tuning.sensitivity)),
            steering_deadzone_deg => (new_tuning.deadzone_deg != old_tuning.deadzone_deg, set_float, f64::from(new_tuning.deadzone_deg)),
            steering_lock_deg => (new_tuning.lock_deg != old_tuning.lock_deg, set_float, f64::from(new_tuning.lock_deg)),
        );
    }
}

#[cfg(pengvin)]
pub fn register_pengvin(host: &crate::pengvin::abi::Host, first_start: bool) -> Settings {
    host_config::register(host, first_start)
}

#[cfg(pengvin)]
fn sync_to_host(s: Settings) {
    host_config::sync_to_host(s);
}

#[cfg(pengvin)]
fn sync_changed_to_host(new: Settings, old: Settings) {
    host_config::sync_changed_to_host(new, old);
}

#[cfg(pengvin)]
pub fn clear_host_binding() {
    host_config::clear_binding();
}

#[cfg(pengvin)]
pub(crate) fn ini_path_clone() -> Option<PathBuf> {
    INI_PATH.read().unwrap_or_else(|e| e.into_inner()).clone()
}

fn parse_ini(text: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') || trimmed.starts_with('[') {
            continue;
        }
        if let Some((key, val)) = trimmed.split_once('=') {
            let val = val.split('#').next().unwrap_or(val).trim();
            out.insert(key.trim().to_ascii_lowercase(), val.to_string());
        }
    }
    out
}

fn parse_bool(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

pub fn parse_smoothing_ms(raw: Option<&str>) -> f32 {
    let Some(val) = raw.map(str::trim) else {
        return DEFAULT_SMOOTHING_MS;
    };
    match val.to_ascii_lowercase().as_str() {
        "" => DEFAULT_SMOOTHING_MS,
        "off" => 0.0,
        "low" => 8.0,
        "medium" => 16.0,
        "high" => 32.0,
        _ => val
            .parse::<f32>()
            .ok()
            .filter(|v| v.is_finite())
            .unwrap_or(DEFAULT_SMOOTHING_MS)
            .clamp(0.0, 50.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motorcycle_profiles_round_trip_and_restore_independently() {
        let ini = "steering_lock_deg = 61\nmotorcycle = true\nmotorcycle_mode = side_tilt\nmotorcycle_profile = balanced\nmotorcycle_balanced_lock_deg = 32\n";
        let mut settings = Settings::parse_with_env(ini, |_| None);
        assert!(settings.motorcycle.enabled);
        assert_eq!(settings.motorcycle.mode, SteeringMode::SideTilt);
        assert_eq!(settings.motorcycle.tuning().lock_deg, 32.0);
        settings.motorcycle.profile = SteeringProfile::Custom;
        settings.motorcycle.tuning_mut().lock_deg = 33.0;
        settings.motorcycle.profile = SteeringProfile::Balanced;
        settings.motorcycle.reset_profile();
        assert_eq!(settings.motorcycle.tuning().lock_deg, 45.0);
        assert_eq!(settings.steering_tuning().lock_deg, 61.0);
        settings.motorcycle.profile = SteeringProfile::Custom;
        assert_eq!(settings.motorcycle.tuning().lock_deg, 33.0);
        let saved = settings.render_ini(ini, |_| None);
        assert_eq!(Settings::parse_with_env(&saved, |_| None), settings);
        assert!(!Settings::default().motorcycle.enabled);
    }

    #[test]
    fn boat_uses_separate_ini_keys_and_profiles() {
        let ini = "boat = true\nboat_profile = balanced\nboat_balanced_lock_deg = 29\nmotorcycle_balanced_lock_deg = 38\n";
        let mut settings = Settings::parse_with_env(ini, |_| None);
        assert!(settings.boat.enabled);
        assert_eq!(settings.boat.tuning().lock_deg, 29.0);
        settings.boat.reset_profile();
        assert_eq!(settings.boat.tuning().lock_deg, 45.0);
        settings.motorcycle.profile = SteeringProfile::Balanced;
        assert_eq!(settings.motorcycle.tuning().lock_deg, 38.0);
        let saved = settings.render_ini(ini, |_| None);
        assert_eq!(Settings::parse_with_env(&saved, |_| None), settings);
        assert!(!Settings::default().boat.enabled);
    }

    #[test]
    fn helicopter_uses_separate_ini_settings_from_plane() {
        let ini = "helicopter = true\nhelicopter_pitch_lock_deg = 33\nhelicopter_invert_roll = true\nplane_pitch_lock_deg = 48\n";
        let settings = Settings::parse_with_env(ini, |_| None);
        assert!(settings.helicopter.enabled);
        assert!(!settings.plane.enabled);
        assert_eq!(settings.helicopter.pitch_lock_deg, 33.0);
        assert_eq!(settings.plane.pitch_lock_deg, 48.0);
        assert!(settings.helicopter.invert_roll);
        assert!(!settings.plane.invert_roll);
        let saved = settings.render_ini(ini, |_| None);
        assert_eq!(Settings::parse_with_env(&saved, |_| None), settings);
        assert!(!Settings::default().helicopter.enabled);
    }

    #[test]
    fn plane_opt_in_and_axis_settings_round_trip_without_changing_car_controls() {
        let ini = "steering = true\nsteering_sensitivity = 2.30\n";
        let mut settings = Settings::parse_with_env(ini, |_| None);
        assert!(!settings.plane.enabled);
        settings.plane.enabled = true;
        settings.plane.pitch_lock_deg = 33.0;
        settings.plane.invert_pitch = true;
        let saved = settings.render_ini(ini, |_| None);
        let restored = Settings::parse_with_env(&saved, |_| None);
        assert_eq!(restored, settings);
        assert_eq!(restored.steering_tuning().sensitivity, 2.30);
    }

    #[test]
    fn keyboard_menu_switch_keeps_the_custom_hotkey() {
        let ini = "menu_key = F7\ncontroller_menu = false\n";
        let mut settings = Settings::parse_with_env(ini, |_| None);
        assert_eq!(settings.menu_hotkey(), Some(0x76));
        assert!(!settings.controller_menu);
        settings.set_keyboard_menu(false);
        let saved = settings.render_ini(ini, |_| None);
        let mut restored = Settings::parse_with_env(&saved, |_| None);
        assert_eq!(restored.menu_hotkey(), None);
        restored.set_keyboard_menu(true);
        assert_eq!(restored.menu_hotkey(), Some(0x76));
    }

    #[test]
    fn parses_ini_and_env_overrides() {
        let ini = r#"
            [gyro]
            enabled = true
            sensitivity_x = 150
            sensitivity_y = 120
            invert_y = true
            activation = weapon
            driving = l2_hold
            space = world
            smoothing_ms = high
            tightening_dps = 4.5
            deadzone_dps = 0.8
            accel = 2.0
            auto_calibrate = false
        "#;
        let s = Settings::parse_with_env(ini, |k| match k {
            "LARP_DS_GYRO_X" => Some("200".into()),
            "LARP_DS_GYRO_SPACE" => Some("local".into()),
            _ => None,
        });
        assert!(s.enabled);
        assert_eq!(s.gain_x, 2.0);
        assert!((s.gain_y + 1.2).abs() < 1e-6);
        assert_eq!(s.activation, ActivationMode::WeaponHeld);
        assert_eq!(s.driving, DrivingMode::L2Hold);
        assert_eq!(s.space, GyroSpace::Local);
        assert_eq!(s.smoothing_ms, 32.0);
        assert_eq!(s.tightening_dps, 4.5);
        assert_eq!(s.deadzone_dps, 0.8);
        assert_eq!(s.accel_max, 2.0);
        assert!(!s.auto_calibrate);
    }

    #[test]
    fn sniper_sensitivity_is_separate_and_follows_the_normal_one_until_set() {
        // A file from an older version: snipers keep aiming as before.
        let old = "sensitivity_x = 150\nsensitivity_y = 80\ninvert_y = true\n";
        let s = Settings::parse_with_env(old, |_| None);
        assert_eq!(s.gains(true), [1.5, -0.8]);
        assert_eq!(s.gains(true), s.gains(false));
        // Changing the normal one in the menu then leaves the sniper one alone.
        let saved = Settings { gain_x: 2.0, ..s }.render_ini(old, |_| None);
        let s = Settings::parse_with_env(&saved, |_| None);
        assert_eq!((s.gain_x, s.sniper_gain_x), (2.0, 1.5));

        let own = "sensitivity_x = 150\nsniper_sensitivity_x = 40\nsniper_sensitivity_y = 999\ninvert_y = true\n";
        let s = Settings::parse_with_env(own, |_| None);
        assert_eq!(s.gains(false), [1.5, -1.0]);
        assert_eq!(s.gains(true), [0.4, -3.0]);
        let s = Settings::parse_with_env(own, |k| (k == "LARP_DS_GYRO_SNIPER_X").then(|| "25".into()));
        assert_eq!(s.sniper_gain_x, 0.25);
    }

    #[test]
    fn each_axis_inverts_on_its_own_for_snipers_too() {
        let ini = "sensitivity_x = 150\nsniper_sensitivity_x = 40\ninvert_x = true\n";
        let s = Settings::parse_with_env(ini, |_| None);
        assert_eq!(s.gains(false), [-1.5, 1.0]);
        assert_eq!(s.gains(true), [-0.4, 1.0]);
        // Saving keeps the percentages positive and the inversion separate.
        let saved = s.render_ini(ini, |_| None);
        assert!(saved.contains("sensitivity_x = 150\n") && saved.contains("invert_x = true\n"));
        assert_eq!(Settings::parse_with_env(&saved, |_| None), s);
        let s = Settings::parse_with_env(ini, |k| (k == "LARP_DS_GYRO_INVERT_X").then(|| "off".into()));
        assert_eq!(s.gains(false), [1.5, 1.0]);
    }

    #[test]
    fn new_steering_profiles_preserve_unprofiled_ini_tuning() {
        let fresh = Settings::parse_with_env(DEFAULT_INI, |_| None);
        assert_eq!(fresh.steering_profile, SteeringProfile::Balanced);
        assert_eq!(fresh.motorcycle.profile, SteeringProfile::Balanced);
        assert_eq!(fresh.boat.profile, SteeringProfile::Comfort);
        assert!(!fresh.steering && !fresh.motorcycle.enabled && !fresh.boat.enabled);

        let existing = "steering_lock_deg = 58\nmotorcycle_sensitivity = 1.7\nboat_expo = 0.42\n";
        let saved = Settings::parse_with_env(existing, |_| None);
        assert_eq!(saved.steering_profile, SteeringProfile::Custom);
        assert_eq!(saved.motorcycle.profile, SteeringProfile::Custom);
        assert_eq!(saved.boat.profile, SteeringProfile::Custom);
        assert_eq!(saved.steering_tuning().lock_deg, 58.0);
        assert_eq!(saved.motorcycle.tuning().sensitivity, 1.7);
        assert_eq!(saved.boat.tuning().expo, 0.42);
    }

    #[test]
    fn default_ini_example_is_valid() {
        let s = Settings::parse_with_env(DEFAULT_INI, |_| None);
        assert_eq!(s, Settings::default());
    }

    #[test]
    fn saving_keeps_comments_and_never_persists_env_overrides() {
        let ini = "# my notes\n[gyro]\nsensitivity_x = 150   # tuned for sniping\nsmoothing_ms = 10\ncustom_thing = 1\n";
        let env = |k: &str| (k == "LARP_DS_GYRO_SMOOTHING").then(|| "40".to_string());
        let mut live = Settings::parse_with_env(ini, env);
        assert_eq!(live.smoothing_ms, 40.0);
        // The user changes horizontal sens in the menu; smoothing is untouched.
        live.gain_x = 1.75;
        let saved = live.render_ini(ini, env);
        assert!(saved.starts_with("# my notes\n[gyro]\n"));
        assert!(saved.contains("sensitivity_x = 175  # tuned for sniping\n"));
        assert!(saved.contains("custom_thing = 1\n"));
        // The env override (40) is not written; the file value stays.
        assert!(saved.contains("smoothing_ms = 10.0\n"));
        // Keys missing from the file are appended.
        assert!(saved.contains("check_updates = true\n"));
        let reread = Settings::parse_with_env(&saved, |_| None);
        assert_eq!(reread.gain_x, 1.75);
        assert_eq!(reread.smoothing_ms, 10.0);
        // Changing the overridden setting itself in the menu does save it.
        live.smoothing_ms = 20.0;
        assert!(live.render_ini(ini, env).contains("smoothing_ms = 20.0\n"));
    }

    #[test]
    fn saving_the_default_file_round_trips() {
        let saved = Settings::default().render_ini(DEFAULT_INI, |_| None);
        assert_eq!(Settings::parse_with_env(&saved, |_| None), Settings::default());
        assert_eq!(saved.lines().filter(|l| l.starts_with('#')).count(), DEFAULT_INI.lines().filter(|l| l.starts_with('#')).count());
    }
}
