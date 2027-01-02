# GyroAim for PengVIn

Native Linux x86-64 version of gVIro Aim for the PengVIn layer, for GTA VI build **1.0.2.1**. PengVIn loads `.so` mods, so the Windows `GyroAim.dll` does not work there. This is the same Rust code built for Linux, with the same settings, overlay and remapping.

> **Test status:** verified in the title on PengVIn 0.3.1+ (DualSense, DualShock 4, Steam Controller 2, and Linux evdev motion pads). Reports are welcome, see [Reporting a problem](#reporting-a-problem).

## Install

Needs PengVIn 0.3.1 or newer (mod interface 1.6).

1. Download `GyroAim-PengVIn-<version>-linux-x86_64.zip` from the [latest release](https://github.com/SixEyedVixen/gVIro-Aim/releases/latest), or [build it](#build-and-test).
2. Close the game and copy the `gyro-aim` folder into PengVIn's mods folder. The default is:

   ```sh
   mkdir -p "$HOME/.local/share/PengVIn/mods"
   cp -r gyro-aim "$HOME/.local/share/PengVIn/mods/"
   ```

3. In PengVIn Launcher → Mods, enable **GyroAim** and start the game.
4. Once you are in the game, press **`F4`** or **RB + D-pad down** (R1 + D-pad down) for the settings overlay.

Avoid running another gyro-to-camera or gyro-to-mouse mapping (such as Steam Input's) at the same time, or turns are applied twice.

## Settings files

`GyroAim.ini` is created on first start in the mod's data folder, which updates leave alone:

```text
~/.local/share/PengVIn/mods/.pengvin/data/gyro-aim/
```

The PengVIn log shows the exact path. `GyroRemap.ini` goes in the same folder: make rules in the overlay, or start from `GyroRemap.ini.example`. A file placed beside `gyro-aim.so` is used instead if there is one.

All settings, their `LARP_DS_GYRO_*` environment overrides and the remap rules are described in the [main README](https://github.com/SixEyedVixen/gVIro-Aim#configuration-gyroaimini). `Shift+F4` reloads `GyroAim.ini`; edits to `GyroRemap.ini` are picked up within about two seconds.

On first launch without `GyroAim.ini`, a saved `touch_gate_mode` takes priority, including an explicit **Off**. If only the older `touch_gate` switch exists, enabled maps to **Enable on Touch**. PengVIn may show an import entry during this first session. Use **Aiming Touchpad Gate** for subsequent changes.

## Controllers

| Controller | Gyro aiming and tilt steering | Touchpad |
|---|---|---|
| DualSense, DualSense Edge, DualShock 4 | Yes | Touch gating, configurable recenter gesture, `touch0`, `btn20` click |
| Switch Pro, Steam Deck and others with a kernel motion sensor device | Yes | No |
| Steam Controller (2026) | Experimental | Both trackpads (`touch0`, `touch1`), clicks (`btn20`, `btn21`), grips (`btn16`–`btn19`), haptics |

Motion comes straight from the controller and buttons come from PengVIn's pad 1. With several controllers connected, the one that looks like pad 1 is used.

## What differs from Windows

- **Settings** under **Pause → Settings → PengVIn → Mods → GyroAim** include aiming activation, driver mode, gyro space, regular and sniper sensitivity, inversion, filtering, acceleration, auto calibration and the aiming touchpad gate. You can also enable tilt steering and change sensitivity, deadzone and full-lock angle for the active steering profile. Select the profile and reset gesture in the overlay. Fresh installations start with **Balanced** for cars and trucks. When importing steering settings saved only in PengVIn, GyroAim keeps their linear response in **Custom**. Changes sync with `GyroAim.ini`. If you edit it while the game is closed, the file takes priority.
- **Hotkeys** lets you rebind **Toggle GyroAim Menu**, **Toggle GyroAim On/Off** and **Recenter Tilt Steering**.
- **Menu shortcuts:** when PengVIn manages hotkeys, use **Hotkeys → Toggle GyroAim Menu** to change or unbind the keyboard and controller shortcuts during play. The overlay marks both rows **Via PengVIn Hotkeys**. On older hosts the overlay controls the shortcuts directly.
- **Updates:** default PengVIn builds leave updates to the PengVIn Launcher's Mod Browser so `mod.toml` does not need `network = true`. Pass `--features pengvin-update-check` (and add `network = true` to `mod.toml`) if building a standalone zip with the built-in GitHub update check enabled.
- **Vehicles** can activate gyro when the game detects aiming from a vehicle. Choose separate **On Foot** and **Passenger** activation modes. In each role, enable **Custom L2 Threshold** and adjust **L2 Start (%)** for a partial or full pull. Use **L2 and Weapon** to require a weapon as well. For drivers, L2 / LT is reserved for braking. Older driver L2 shortcuts load as Off. Drivers can enable **Aim When Armed** to switch from motion steering to camera gyro with a weapon drawn, even with `driving = off`. Holster to resume steering.
- **Aim profiles** start with Balanced for general aim and Precision for sniper rifles. Use the overlay to edit or restore each profile. The [profile guide](../README.md#aiming-profiles) explains the six sliders.
- **Trigger Assist** starts in Precision + Freeze on new installations. Hold L2 / LT with a sniper rifle drawn. R2 / RT slows aim at 3% and freezes it at the adaptive stop or 35% without feedback. Ease off to resume fine aim. In the overlay, choose **Freeze Trigger → R2 Fallback** to use a fixed threshold. The host settings expose the same option as **Use R2 Fallback**. See [Trigger Assist](../README.md#trigger-assist) for filters and existing files.
- **Tilt steering** goes through PengVIn's own pad, so it needs no XInput, and it works with every controller in the table. By default, double-tap with one finger without clicking to recenter; an existing `GyroAim.ini` without the key keeps the two-finger tap for cars and planes. To tap both Steam Controller trackpads together instead, choose **4 Wheels → Cars & Trucks → Reset Center → Two-Finger Tap**. You can also use **Recenter Tilt Steering** under **Hotkeys**.
- **Remapping → Legacy Remapping Rules** in the overlay lets you edit controller rules, including Sony bindings. The editor uses Steam Controller labels. “Left pad” refers to the touchpad on a Sony controller. The Windows-only **Button Remapping** picker is disabled here.
- **Trackpad as a mouse** (`MOUSE`, `LMB`, `RMB`, `MMB`) needs write access to `/dev/uinput`, see below. Keyboard targets do not.
- **The overlay** is drawn by PengVIn and takes keyboard and controller, not the mouse. It opens once your character is in the game, not in the main menu.
- **The log** is part of PengVIn's log. There is no `GyroAim.log`.
- PengVIn sends a touchpad click to the game as View, and uses Create itself. `any.btn20 = NONE` stops the click.

## Troubleshooting

All lines start with `GyroAim`.

| Log or symptom | What to check |
| --- | --- |
| No `GyroAim ... ready` | Whether the mod is enabled, and loader errors. `is not starting` says why; any game build but 1.0.2.1 is refused. |
| `ready` but no `started` | It starts when your character is in the game. |
| No `connected controller` | The controller has no motion device, or see permissions below. |
| `could not open everything` | Permissions, see below. |
| No `look_pull hook fired` | Other mods that change the camera. |
| `first camera update` but the view does not turn | The game's camera settings, and sensitivity in the overlay. |
| `could not write to the camera` | The mod turns itself off until the next start. Please report it. |
| `can't use /dev/uinput` | Mouse rules need it, see below. |

### Permissions

If the log names a device it could not open, install the rules from the package:

```sh
sudo cp 70-gyro-aim.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules && sudo udevadm trigger
```

Then reconnect the controller. The rule for `/dev/uinput` is commented out in that file, because it lets every program you run create virtual input devices. Do not run the game as root.

To see which motion devices the kernel offers:

```sh
grep -i -A 7 -E 'motion sensors|imu' /proc/bus/input/devices
```

### Reporting a problem

Include the controller, USB or Bluetooth, whether Steam Input is on, what you tried, and the log lines containing `GyroAim`.

## Build and test

Needs x86-64 Linux with stable [Rust](https://rustup.rs) 1.88 or newer and a C linker. From the repository's folder:

```sh
bash pengvin/package.sh
```

The package is written to `pengvin/build/gyro-aim/`. To run the tests as well (needs a C compiler, binutils and Python 3):

```sh
bash pengvin/tests/check.sh
```

They check the interface against PengVIn's header, run the mod against a mock PengVIn and game, and load the built library. No game or controller is needed. `PENGVIN_ROOT="$HOME/PengVIn"` checks against the header of a local PengVIn checkout instead of the bundled one.

The same mock tests also run on Windows, with `cargo test --features pengvin`.

## License

GPL-3.0-or-later, like the rest of this repository (see [LICENSE](https://github.com/SixEyedVixen/gVIro-Aim/blob/main/LICENSE)). `vendor/pengvin_mod.h` is from PengVIn and is under the MIT license in its header.
