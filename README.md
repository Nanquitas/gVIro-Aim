# gVIro Aim (`GyroAim`)

Pure-Rust gyro aiming, gyro steering and gyro flight for GTA VI (Xbox Series build `1.0.2.1`) on [VODKA](https://github.com/skuza-oss/vodka), **Larp More Better** (`v0.6.3`), **Tequila** and **PengVIn** (Linux).

## Which download?

Get the files from the [latest release](https://github.com/SixEyedVixen/gVIro-Aim/releases/latest). Install only one Windows version.

| Your setup | Download | Installs as |
|---|---|---|
| Windows without VISE | `GyroAim-<version>-win64.zip` | [`GyroAim.dll` in `mods\`](#standalone-windows-build) |
| Windows with [VISE](https://github.com/letilav0/VISE) | `GyroAim-VISE-<version>-win64.zip` | [`GyroAim.asi` in VISE's `plugins\`](#windows-with-vise) |
| Linux with PengVIn | `GyroAim-PengVIn-<version>-linux-x86_64.zip` | [`gyro-aim` folder](pengvin/README.md#install) |

| | Standalone DLL | VISE plugin |
|---|---|---|
| Gyro aiming, overlay and remapping | Yes | Yes, except XInput-only remapping |
| Gyro steering for cars and trucks | Through an XInput device | Directly in the game, no XInput needed |
| Quads, motorcycles, bicycles, boats and jet skis | No | Yes |
| Gyro flight for planes and helicopters | No | Yes |
| Independent aim profiles and Aim When Armed | Yes | Yes |
| R2 Assist | Sniper Rifles and All Weapons | All three weapon filters |
| Automatic Zoom Compensation, aim multipliers and variable zoom curves | No | Yes |
| Automatic Vehicle Response | No | Yes |
| Settings page in the pause menu | No | Yes |

https://github.com/user-attachments/assets/f190e0f2-e044-44b1-95f0-b73130ab2c6f

## Screenshots

[Browse all seven tabs in both menus](screenshots/menu-gallery.md) · [Enable the new aiming options after an update](#enable-new-aiming-options-after-an-update)

Open **Pause → VISE Plugins → gVIro Aim** or press **F4** for the Windows overlay. Both open on **Aiming**. These screenshots show the VISE build on Windows.

| VISE pause menu | Windows overlay |
| --- | --- |
| ![VISE pause menu — Full pull on foot](screenshots/gallery/vise-aiming-l2-start.jpg) | ![Windows overlay — 75% pull as a passenger](screenshots/gallery/overlay-aiming-roles.png) |

**Choose how far to pull L2.** In this example, you need a drawn weapon and a full pull on foot. As a passenger, a 75% pull is enough. Braking never activates gyro aim for the driver. [Set up each role](#choose-how-far-to-pull-l2).

| VISE pause menu | Windows overlay |
| --- | --- |
| ![VISE pause menu — Precision Start](screenshots/gallery/vise-aiming-precision-start.jpg) | ![Windows overlay — Precision Start](screenshots/gallery/overlay-aiming-r2.png) |

**Precision + Freeze** lets you line up a shot with a light squeeze of R2, then steady your aim as you press through the trigger resistance. Ease off to make another correction. [See the trigger and zoom controls](screenshots/menu-gallery.md#aiming).

<details>
<summary>Steering with the controller in both menus</summary>

Open **4 Wheels → Cars & Trucks → Steering Mode**. In Auto (Grip), tilt the controller when holding it flat and turn it like a steering wheel when holding it upright.

| VISE pause menu | Windows overlay |
| --- | --- |
| ![Auto Grip diagrams and PlayStation prompts in the 4 Wheels tab](screenshots/gallery/vise-4-wheels.jpg) | ![Cars and trucks steering settings in the Windows overlay](screenshots/gallery/overlay-4-wheels.png) |

</details>

<details>
<summary>Both menus before the Motorcycle, Boat and Heli tabs</summary>

![Native Steering tab before the additional vehicle tabs](screenshots/vise-steering.jpg)

[Plane](screenshots/vise-plane.jpg) · [Aiming](screenshots/vise-aiming.jpg) · [Other](screenshots/vise-other.jpg) · [Remapping](screenshots/vise-remapping.jpg)

![Windows settings overlay over the airport runway before the additional vehicle tabs](screenshots/overlay.jpg)

</details>

## Compatibility

Verified against source for build `1.0.2.1` (`b99f876b...`, PE timestamp `1_794_606_036`):

| Layer | Status | Notes |
|---|---|---|
| **VODKA** | Supported | Drop into `mods\`. Disable built-in `LARP_DS_GYRO=1` if your build includes it so turns don't double up. |
| **VODKA Continued + VISE** | Tested only with the Native renderer (1.1.6 beta 1, VISE 1.2.2) | Install `GyroAim.asi` in VISE's `plugins\` folder. Car steering was tested with a USB DualSense without XInput. Flight tests used scripted inputs in Native. Hands-on flight with a physical controller still needs validation. |
| **Larp More Better** (`v0.6.3`) | Supported | Drop into `<larp-root>\mods`, `<exe-dir>\mods`, or `%LOCALAPPDATA%\larp\mods`. Loads after the title image is ready and chains cleanly with `mousehook`. |
| **Tequila** | Supported | Drop into `mods\` beside the exe (or `LARP_MODS_DIR`). Chains cleanly with `mouselook`. Turn off Tequila's own gyro aiming so turns don't double up. The VISE plugin has also been started on its Native renderer (1.1.0, VISE 1.2.2). |
| **PengVIn** (native Linux) | Supported (0.3.1 or newer) | Uses its own package, `GyroAim-PengVIn-<version>-linux-x86_64.zip`, not `GyroAim.dll`. The overlay provides additional settings and a rule editor. See [pengvin/README.md](pengvin/README.md). |

On Windows, tilt steering and flight require a DualSense, DualSense Edge or DualShock 4 sending motion reports over HID. SDL3 alone supports camera gyro and button mappings. If the steering sensor disconnects or stops reporting, the camera follows the normal vehicle aiming settings once the last valid steering sample expires.

Settings and remap rules below describe the Windows builds. See the PengVIn README for its installation, supported controllers, and differences.

- **Optional menu shortcuts:** disable `F4` or `RB + D-pad down` (`R1 + D-pad down`) if another mod or binding uses them.
- **Standalone Windows build:** `GyroAim.dll` sends tilt steering via `XInputGetState`, which requires an XInput device or a wrapper such as DS4Windows or Steam Input. The overlay captures keyboard and XInput/SDL3 controller buttons. While the overlay is open (and briefly after it closes), native PlayStation HID menu buttons are blocked from the game in the VISE build and in the standalone build when ViceHook is loaded; otherwise they may still reach the game.

## Features

- **Gyro for every vehicle (VISE plugin):** cars and trucks, quads, motorcycles, bicycles, boats, jet skis, planes and helicopters each have their own switch and tuning. All of them start off.
- **Automatic Vehicle Response (VISE plugin):** evens out small gyro corrections between vehicles by model and speed. On by default at 50% while vehicle gyro is in use. See [Automatic Vehicle Response](VEHICLE_RESPONSE.md).
- **Controllers:**
  - **DualShock 4** (both revisions + Sony wireless adapter / virtual DS4) over USB & Bluetooth via read-only Windows HID
  - **DualSense & DualSense Edge** over USB & Bluetooth via read-only Windows HID
  - **SDL3 motion pads** (Switch Pro, Steam Deck, 8BitDo, etc.) via non-destructive `SDL_GetGamepadSensorData` when `SDL3.dll` is loaded (skips Sony VID `0x054C` so DualShock 4 / DualSense are never double-counted)
- **Camera fusion:**
  - Complementary gyro + accelerometer gravity fusion (**Player Space**, **World Space**, or **Local Pad**)
  - Factory IMU calibration parsing (including DS4 BT/dongle swapped axis order)
  - Automatic rest-bias calibration while inactive (never learns slow pans as bias)
  - Frame-rate and report-rate independent angular integration (hardware 3 MHz PS5 / 187.5 kHz DS4 timestamps)
  - Separate sensitivity while aiming a sniper rifle or binoculars, and horizontal / vertical inversion
  - Configurable smoothing window, small-movement tightening, speed deadzone, and fast-turn acceleration
- **Context-aware activation (read-only ECS checks, build `1.0.2.1`):**
  - **On Foot** and **Passenger** each have their own activation mode and L2 / LT threshold. Wheelchairs follow the passenger settings.
  - Choose **L2 and Weapon** to require both a drawn weapon and a held trigger. Release the trigger or holster to stop. Binoculars count as a weapon. If weapon detection is unavailable, this mode stays off.
  - **Driver** keeps the brake separate from gyro aim. Toggle camera gyro with R3, or enable **Aim When Armed** to switch from steering to aiming when drawing a weapon.
  - Automatically pauses during frontend, pause/shop menus, modals, and the radial weapon wheel
- **In-game live settings overlay (`F4` / **RB + D-pad down** / `Shift+F4`):**
  - Press **`F4`** (configurable via `menu_key`) or **RB + D-pad down** on a controller (R1 + D-pad down on PlayStation pads) to open the settings overlay. It is drawn over the game itself — no separate window, taskbar button or focus change, so fullscreen games are not minimised.
  - **Tab / Shift+Tab** and **LB / RB** switch settings tabs. Use the arrow keys or D-pad to select and change a setting, **Enter / A** to open a row, **R** to reload, and **Esc / B** to go back. Mouse clicks and scrolling also work on Windows. Settings apply immediately and save to `GyroAim.ini`.
  - **Remapping** includes **Legacy Remapping Rules**, the existing editor for controller, mouse and trackpad rules. The Windows overlay also offers **Choose a Button or Combo** for controller-to-keyboard bindings. Options that depend on the VISE runtime show **Requires VISE** when it is unavailable.
  - Press **`Shift+F4`** to reload `GyroAim.ini` without restarting.
- **Update notice:** once per session GyroAim asks GitHub for the latest release. If a newer one is out, a notice pops up at the top of the game for a few seconds and the overlay header shows it; press `U` / `Y` in the overlay to open the download page. Turn it off with `check_updates = false`.
- **Advanced DualSense / DS4 features (ported from `joisful/vodka-dualsense`):**
  - **Touchpad gate (`touch_gate`):** Enable gyro only while touching the DualSense or DualShock 4 touchpad, or use contact to pause gyro temporarily.
  - **Gyro steering (`steering`):** Lower one grip with the controller flat, or turn the controller like a wheel when holding it upright. **Auto (Grip)** blends those gestures by default. Sensitivity, deadzone and full-input angle are configurable. Steering takes priority over camera gyro while a fresh motion sample is available. Use **Reset Center** to set a new neutral grip.

- **Steam Controller & extra-button remapping (experimental, new in v0.3.0):**
  - Maps inputs XInput can't carry (2026 Steam Controller grips and trackpads, plus extra buttons on other non-Sony SDL3 gyro pads) to Xbox buttons, keyboard keys or mouse buttons
  - Different actions on foot, driving, in the weapon or radio wheel, and in menus, with an optional hold-to-shift layer and tap / toggle rules
  - Trackpads as a mouse, stick, WASD or arrow keys, with jitter filtering and haptics
  - Off until you add rules: see [Remapping](#remapping-gyroremapini)

## Installation

### Standalone Windows build

1. Close the game. Download `GyroAim-<version>-win64.zip` and copy `GyroAim.dll` into your compatibility layer's `mods\` folder (see [Compatibility](#compatibility) above).
2. Optional: copy `GyroAim.ini.example` to `mods\GyroAim.ini` and customize your settings (on first run, `GyroAim.dll` creates a default `GyroAim.ini` automatically if missing).
3. Launch the game normally and press **`F4`** or **RB + D-pad down** (`R1 + D-pad down`) to open the overlay. Check `mods\GyroAim.log` for connection and hook diagnostics.

> **Note:** If you are running a VODKA build with built-in gyro aiming (`LARP_DS_GYRO=1`), turn one of them off so gyro turns are not applied twice.

### Windows with VISE

The ASI requires a runner with [VISE](https://github.com/letilav0/VISE) and a gyro-capable controller. The plugin checks the VISE host interfaces and the supported title build's vehicle input handler. The documented setup was tested only with the **Native** renderer in [VODKA Continued](https://git.gtahub.st/ClemEsBot1/vodka-continued) 1.1.6 beta 1 and VISE 1.2.2. The standalone DLL needs neither VISE nor the Native renderer.

1. Close the game. Download `GyroAim-VISE-<version>-win64.zip` from the release page and copy `GyroAim.asi` to the active VISE installation's `plugins\` folder. When migrating from the standalone build, move `mods\GyroAim.dll` out of the loader's search path so only the ASI loads.
2. Keep any existing `GyroAim.ini` and `GyroRemap.ini` in the runner's `mods\` directory. The plugin creates a default `GyroAim.ini` if none exists. If the renderer has built-in gyro aiming enabled, turn it off to avoid double input.
3. Launch the runner with VISE enabled. Open **Pause → VISE Plugins → gVIro Aim**. Enable **Gyro Steering** under **4 Wheels → Cars & Trucks**, or **Gyro Flight** under **Aircraft → Planes**. Under **Other**, **Keyboard Menu Shortcut** and **Controller Menu Shortcut** independently control the fallback overlay.
4. Take the driver's seat of a car or the pilot's seat of a fixed-wing plane. Check `mods\GyroAim.log` for `steering_output="VISE"` and the controller connection if the gyro does not respond.

The VISE Settings page lives in Pause so each mod does not need its own menu shortcut. The keyboard and controller shortcuts remain optional ways to reach the standalone overlay.

**4 Wheels → Cars & Trucks** holds road steering sensitivity, deadzone, lock angle, inversion, response curve, and smoothing. Sports cars and trucks share these controls. Automatic response can use wheelbase and speed to moderate their differences. With Auto (Grip), lower one grip when the controller is flat and turn the controller like a wheel when it is upright. Gravity corrects a near-center angle while you raise the controller and preserves the angle of a held turn. On Native, smaller gyro movements are softened at parking and city speeds, while tight turns reach full lock with less rotation. This assist fades out by 34 km/h. The left stick is always available, and countersteering progressively hands control back to it. Throttle and brake use their usual controls.

Choose **Custom**, **Responsive**, **Balanced**, or **Comfort** under **Steering Profile**. Each profile saves its own sensitivity, deadzone, lock angle, response curve, smoothing and high-speed softening. **Restore Selected Profile** returns that profile to its original values. For Custom, that means the factory values. Inversion, gyro activation and the touchpad gate are shared across profiles.

A new `GyroAim.ini` starts with gyro steering off for every type. Enable it in the section you want to use.

| Tab | Vehicle | Starting profile | INI key |
| --- | --- | --- | --- |
| 4 Wheels | Cars and trucks | **Balanced** | `steering_profile` |
| 4 Wheels | Quads | **Responsive** | `quad_profile` |
| 2 Wheels | Motorcycles | **Balanced** | `motorcycle_profile` |
| 2 Wheels | Bicycles | **Responsive** | `bicycle_profile` |
| Marine | Boats | **Comfort** | `boat_profile` |
| Marine | Jet skis | **Balanced** | `watercraft_profile` |

**Balanced** suits everyday driving. **Responsive** reaches full lock with less tilt and uses less smoothing. **Comfort** softens small movements and smooths turns more. Planes and helicopters use separate roll and pitch settings.

Updating the plugin keeps your saved profiles and sliders. If your INI has no profile selection for cars, motorcycles or boats, those controls keep using **Custom**.

**Steering Mode** selects how a gesture is read, independently of the profile. **Wheel (A)** uses rotation in the controller face. **Side Tilt (B)** uses rotation about the line from the center of the triggers to the gap between the grips. Lower one grip to steer to that side. **Auto (Grip)** is the default when no mode is saved. It uses Side Tilt with the controller flat or its trigger edge lowered, and gradually blends into Wheel as the triggers rise toward an upright grip. It blends angular movements, preserving the current steering angle while your grip changes. Highlight **Steering Mode** to see its diagram in the right-hand panel. Auto shows Side Tilt on the left and Wheel on the right.

Use **Record Inputs** in the diagnostic section for the vehicle type. Diagnostics are at the bottom of each vehicle tab, in the same order as the sections above. Each VISE vehicle type has a separate rolling buffer of up to 10 minutes of active recording. Pausing the recorder or leaving that vehicle type stops its timer. CSV timestamps still show the time between segments. A buffer receives data only while you are at the controls of that type with its gyro mode enabled. You can arm several types and switch off any recorder to pause it.

**Save Capture** stops only that recorder and exports its CSVs to a vehicle-named folder in `mods\GyroAim-captures`. Captures include the controller stream, game input and vehicle speed and model. Aircraft exports include both roll and pitch. In `vehicle.csv`, `gyro_active` means the selected pad has a fresh motion sample and its touchpad gate allows input. It can still read 1 at neutral. Check `transitions.csv` for changes to the vehicle, gyro gate or automatic response. The `response_source_x` and `response_source_y` columns show where the correction came from. [Reading a capture](VEHICLE_RESPONSE.md#reading-a-capture) explains the speed and tuning columns. Save the capture before closing the game. Recording starts off in every game session.

**2 Wheels → Motorcycles** has independent gesture, touchpad, inversion and profile controls. The left stick remains available, and throttle and brake keep their usual controls. Motorcycle steering is off by default. Its INI keys use the `motorcycle` prefix.

**Marine → Boats** offers the same tuning for boat steering. The gyro adds lateral steering with manual stick priority. Boat steering is off by default, and its INI keys use the `boat` prefix.

**High-Speed Center Softening (%)** reduces small gyro corrections by up to the displayed percentage. The effect starts at 25 km/h, reaches the displayed percentage at 100 km/h and stays at that level above 100 km/h. The full gyro input and the left stick keep their range. The VISE build uses HID and SDL3 for controller input and leaves XInput-only remapping to the standalone build.

**Other → Vehicle Adaptation → Automatic Vehicle Response** is on by default in VISE at **50%** strength. It adjusts small gyro inputs after your profile, so a similar movement gives a more consistent turn across vehicles. Your profile still determines sensitivity, deadzone, curve and smoothing. The stick stays available and full lock is preserved.

Model and speed curves are built into the plugin and work from the first drive. No vehicle calibration file is needed. The plugin uses your usual profile wherever it has no measurements or car geometry estimate. Driving and saving diagnostics leave the curves unchanged.

Car speed bands are centered at 16, 36, 60, 95, 145, 210 and 250 km/h. The correction blends across bands. Wheelbase helps at city speeds and its influence fades to zero by 190 km/h. The mass adjustment fades to zero by 60 km/h. Each other family has its own bands. Helicopters use horizontal speed when available.

**Response Toggle Key** switches automatic response on or off while the game is focused. A small notice on the right shows the new state for 1.4 seconds. At zero strength, it shows **Inactive** when the switch is on. Choose a free key. The enabled menu shortcut takes precedence if both use the same key.

**Response Controller Shortcut** works while driving or flying with the corresponding gyro controls enabled on a supported Sony HID pad. Choose one of these gestures in either Windows menu.

- **R3 + D-pad Left** — Hold R3 first and tap Left. That pad's Left input is reserved until you release Left, even if you release R3 first. Remapping rules that need that press will not fire.
- **Hold Right Touchpad Edge** — Rest one thumb on the rightmost quarter for 350–1,000 ms and lift without clicking or swiping. Use the rest of the pad for touch gating and reset gestures.

Both shortcuts default to **Unbound**. You can enable the keyboard and controller shortcuts together.

**Response Strength (%)** scales automatic gain and extra smoothing. At zero or with the option off, your profile and speed assists stay active. See [Automatic Vehicle Response](VEHICLE_RESPONSE.md) for speed bands, coverage and how to interpret diagnostic captures.

Enable **Aircraft → Planes → Gyro Flight** in the VISE plugin to fly a fixed-wing plane from the pilot seat. Turn the controller like a yoke to bank, or raise and lower its trigger edge to pitch the nose. The initial grip is the neutral position. Use **Reset Center** to set a new neutral position. Planes have separate roll and pitch sensitivity, full-input angles and inversion, plus a shared deadzone. Moving the left stick takes priority on that axis. Throttle, rudder and landing gear use the usual controls.

In flight, a gap of 250 ms or more in usable motion samples releases both axes. Hold the controller in a neutral grip on reconnect. The first steady sample sets the new roll and pitch center.

**Aircraft → Helicopters → Gyro Helicopter** has its own roll and pitch controls with the same neutral-grip and manual stick behavior. Yaw and collective stay on the usual controls. Helicopter gyro is off by default, and its INI keys use the `helicopter` prefix.

Native tests used scripted stick and trigger inputs on the airport runway, in flight and on open water, with sensor input gated off for the comparisons. Tuning the physical controller grip for the additional vehicle types still needs hands-on play.

### Updating

Close the game and replace `GyroAim.dll` or `GyroAim.asi`. Keep your `GyroAim.ini` and `GyroRemap.ini`. GyroAim tells you about new versions on Windows but does not install them.

To switch from the DLL to the VISE plugin, move `GyroAim.dll` out of `mods\`. If both are installed, only the first one to start runs.

#### Enable new aiming options after an update

Keep your existing `GyroAim.ini`. Open **Pause → VISE Plugins → gVIro Aim → Aiming** or the **Aiming** tab in the Windows overlay (`F4` by default). You can try each option separately. Saved values take precedence over the defaults below.

| Under Aiming | If the setting is missing | How to try it |
| --- | --- | --- |
| On Foot → Activation | Hold L2 | Choose **L2 and Weapon** to require a drawn weapon as well. |
| Driver → Camera Shortcut | R3 Toggle | Choose **Off** to disable the shortcut. Old `driving = l2_hold` bindings now behave as Off so braking cannot start gyro aim. |
| Driver → Aim When Armed | Off | Draw a weapon to switch from steering to aiming. Steer with the stick until you holster. |
| Passenger → Activation | Your previous on-foot mode | Set a different mode for the passenger seat, including **Off**. Editing the on-foot mode keeps the previous passenger choice. |
| On Foot or Passenger → Custom L2 Threshold | Off in each section | Turn it on and set **L2 Start (%)**. Each role remembers its own value. |
| General Aim → Aim Profile | Custom uses your previous sensitivity and acceleration. | Select **Balanced** for finer corrections and faster turns. |
| Sniper Rifles → Sniper Profile | Custom keeps the previous sniper sensitivity and acceleration. | Select **Precision** for smaller movements through a scope. |
| Trigger Assist → R2 Assist | Off if both switches are absent. An existing Freeze setting still works on its own. | Select **Precision + Freeze**. For the new defaults, choose **Sniper Rifles**, enable **Require L2**, set **Precision Start** to 3% and **Precision Speed** to 15%, then choose **Adaptive Stop** with **R2 Fallback** at 35%. |
| Aim Multipliers → Automatic Zoom Compensation (%) | 0% | On VISE, set it to **100%** to slow gyro aim as you zoom in. Leave view and zoom multipliers at **1.00** to try compensation by itself. |

You can switch back to **Custom**, **R2 Assist → Off** or **Automatic Zoom Compensation → 0%** independently. Choosing a profile leaves your other profiles intact. **Restore Selected Profile** resets only the six sliders in the current profile.

#### Choose how far to pull L2

Under **Aiming → On Foot** or **Aiming → Passenger**, select **Hold L2** or **L2 and Weapon**, then turn on **Custom L2 Threshold**. Leave **L2 Start (%)** at **100** for a full pull or lower it if your controller stops short. For example, set 100% on foot and 75% as a passenger. At 75%, a half pull leaves the gyro idle. Once active, it stays on until you ease below 73%. This small gap prevents flicker near the threshold. Changing seats clears the previous press.

- **0%** accepts the first nonzero input. Release fully to reset.
- **Custom L2 Threshold** off restores activation at 15% and release below 10%, keeping the slider value for later.
- **L2 or Weapon** still lets a drawn weapon activate gyro independently. **Weapon Held** uses the trigger only if weapon detection is unavailable. **Always On** and **Off** ignore trigger travel.
- **Driver** covers drivers and pilots. The brake never starts camera gyro or satisfies **Require L2**. Motion steering keeps priority unless **Aim When Armed** takes over.

### Settings scope

The Pause page and Windows overlay open on **Aiming**, followed by **4 Wheels**, **2 Wheels**, **Marine**, **Aircraft**, **Other** and **Remapping**.

| Tab | What its settings control |
|---|---|
| **Aiming** | Camera gyro on foot and in vehicles, including activation, touchpad gate, reference space, regular and sniper sensitivity, inversion and filtering. **Driver → Camera Shortcut** controls R3. Steering and flight take priority by default. Enable **Aim When Armed** to aim with gyro as soon as you draw a weapon, even with camera activation set to Off. Steer with the stick until you holster. The current grip then becomes the new center. |
| **4 Wheels**, **2 Wheels**, **Marine** | Cars and trucks, quads, motorcycles, bicycles, boats and jet skis each have a steering mode, touchpad gate, reset gesture, inversion, profiles and diagnostics. **Restore Selected Profile** resets the six tuning sliders in the current profile. |
| **Aircraft** | Planes and helicopters each have an enable switch, touchpad gate, reset gesture and deadzone. Sensitivity, full-input angle and inversion are separate for roll and pitch. |
| **Other** | **Calibration** holds the shared shoulder-button pause and **Auto Calibrate**. On DualSense and DualShock 4, sensor drift correction is shared by aiming, steering and flight. **Keyboard Menu Shortcut** and **Controller Menu Shortcut** open the overlay. **Vehicle Adaptation** sets automatic response for all VISE vehicles. **Response Toggle Key** and **Response Controller Shortcut** toggle that feature during play. The update setting applies to the plugin. |
| **Remapping** | Controller bindings are stored separately from tuning. Rules can have gameplay conditions, such as a vehicle or weapon requirement. |

Each vehicle type and Aiming have a touchpad gate with **Off**, **Enable on Touch** and **Pause on Touch**. Gates default to **Off**. In vehicles, **Pause on Touch** lets you hold the controller in a neutral grip and release the touchpad to recenter. With **Other → Calibration → Hold L1 + R1 / LB + RB to Pause Gyro** enabled, holding both shoulder buttons pauses aiming, steering and flight.

The controller centers when you enter an aircraft, change vehicle type or leave the controls for at least 500 ms. A shorter interruption in the same road or marine category preserves the center, even if you switch vehicles. The plugin stops sending vehicle controls as soon as the seat is unavailable. With **Pause on Touch**, opening the phone or the pause menu while touching the pad keeps your center until you release the pad and a valid motion sample arrives.

If several Sony controllers send motion data, steering follows one controller until it disconnects or stops sending fresh samples for 125 ms on land or water, or 250 ms in flight.

In each vehicle tab, **Reset Center** defaults to **One-Finger Double Tap**; an existing file without the key keeps the two-finger tap for cars and planes. It accepts a capacitive touch, with no physical click. Choose **Two-Finger Tap** for the previous gesture or **Off** to disable manual touch gestures. The gesture works with any Touchpad Gate. The recenter on release in **Pause on Touch** also works when the gesture is off.

The **Aiming** tab holds camera settings. Select **Remapping → Choose a Button or Combo** or **Other → Button Remapping** to open the picker over Pause. Use **Detect a two-button combo** or **Detect a single button**, or open **Browse buttons and combos** to choose manually. Pick when the binding applies. Use **Detect a keyboard key** and confirm the detected key to save, or open **Browse keyboard keys** to choose manually. **Unbound** removes the binding for the selected context directly. Press **Esc** or the controller's back button to go back. Use **Page Up / Page Down** to jump through the lists with a keyboard. Detection times out after ten seconds. Press **Esc** or click **Cancel capture** to stop it early.

The dialog uses PlayStation, Xbox or Nintendo button names based on the controller, and shows keyboard or controller navigation hints. On Windows, bindings work over Sony HID even when SDL3 is unavailable. They also work with supported SDL controllers. Assign an existing gameplay keyboard key. The controller's usual actions can still occur alongside the key. Bindings are suspended in Pause and each combo picks its own modifier. The selector adds or edits a `bind.*` entry in `GyroRemap.ini`, alongside any existing rules.

The button picker in the VISE pause menu has had little testing in the game. If a binding does not save or work, please [report it](https://github.com/SixEyedVixen/gVIro-Aim/issues).

### Aiming profiles

New installations use **Balanced** for General Aim and **Precision** for Sniper Rifles. General aim keeps small movements steady while allowing quick turns. Sniper aim starts slower for fine corrections through a scope. Existing profiles keep their selections. An older INI without a profile key uses **Custom** for that category.

In **Aiming**, choose **Aim Profile** or **Sniper Profile**. The six sliders below the selection show the saved settings for that profile. You can edit all four profiles in each category, including the presets. **Restore Selected Profile** returns only those six sliders to their factory values. For example, restoring sniper Precision leaves general Precision and the other sniper profiles alone.

| Factory profile | Slow Movement Gain | Fast Movement Gain | Acceleration Start → End |
|---|---:|---:|---|
| Custom | 1.00× | 1.00× | 5–75°/s |
| Precision | 0.55× | 1.00× | 8–60°/s |
| Balanced | 0.80× | 1.25× | 5–50°/s |
| Responsive | 1.00× | 1.60× | 3–38°/s |

- **Horizontal and vertical sensitivity** each start at 1.00×. Change one to adjust that axis at all speeds.
- **Slow and fast movement gains** multiply both axes. With Sniper Horizontal at 0.80 and Precision's factory curve, horizontal gain goes from 0.44× for small adjustments to 0.80× for fast turns, before zoom correction.
- **Acceleration Start and End** refer to controller speed. Below Start the slow gain applies, above End the fast gain applies. The transition is linear for Custom and smooth for the three presets. Equal gains give constant sensitivity.

Sniper settings apply while aiming a sniper rifle. Carrying it or aiming another weapon with a scope uses General Aim. Binoculars use the sniper axes with the general curve. **Shared Aim Settings** covers gyro space, inversion, deadzone, stabilization and smoothing. Trigger Assist, Automatic Zoom Compensation and all view and zoom multipliers also stay independent of profile selection and restoration.

Highlight a slider in Pause or the overlay to see its current effect. The restore action previews the factory values.

**VISE help refresh.** On VISE 1.2.2 and 1.3.0, changing a setting can leave the previous description on screen until you move to another row and back. The setting itself takes effect immediately. [VISE #819](https://github.com/letilav0/VISE/pull/819) fixes the refresh while the row stays selected. The screenshots use a local VISE build with that fix. Once the fix ships, update VISE to get live help without moving the selection. The Windows overlay already refreshes on its own.

The original sensitivity keys seed the axes of untouched profiles. Custom also starts with the existing `accel`, `accel_min_dps` and `accel_max_dps`. Editing or restoring a profile saves its six values as a separate INI entry, for example `sniper_precision = 1, 1, 0.55, 1, 8, 60`. The order is horizontal and vertical multipliers, slow and fast gains, then start and end speeds. The prefixes are `aim_` and `sniper_` followed by the lowercase profile name.

### Automatic Zoom Compensation and manual multipliers (VISE)

Zoom can make the same small hand movement carry your aim past a distant target. **Automatic Zoom Compensation (%)** slows the camera as you zoom in. Raise it for small corrections, or lower it if you cannot keep up with a moving target. Zoom and stick input stay unchanged.

**Aim Multipliers → Automatic Zoom Compensation (%)** starts at 100% in new profiles on VISE. An existing INI keeps its value, or 0% if the setting is absent. At 100%, small motions near the center cover about the same distance on screen as they do with a 43.5° pistol sight picture. At 0% the game keeps its usual zoom response. Try 75% if you need more speed to follow a moving target.

The plugin reads the rendered field of view while aiming, including intermediate zoom levels. This also covers red dots that leave the game's first-person flag off. For instance, a change from 43.5° to 18.18° calls for roughly 40% of the original rotation at full compensation. The calculation uses the ratio of the half-angle tangents, capped at 1. It keeps any stronger reduction already applied by the game. Missing or stale camera data leaves the normal response intact.

#### Adjust sensitivity by view (VISE)

Under **Aiming → Aim Multipliers**, each control scales both axes after Automatic Zoom Compensation. Use 1.00 to keep the current response, 0.80 to slow it by 20%, or 1.20 to speed it up by 20%. The multipliers also work with Automatic Zoom Compensation at 0%.

| Control | When it applies |
| --- | --- |
| Shoulder Aim | Normal third-person aiming |
| Zoomed Shoulder Aim | Closer third-person aiming while the camera stays behind the player |
| Red Dot & Holographic | Looking through a micro sight, red dot or holographic sight |
| Magnified Scope | Looking through a fixed or variable scope |

The plugin uses the scope camera flag and camera distance to distinguish sights from shoulder aim. It estimates shoulder zoom from the change in field of view after drawing the weapon. Entering aim already zoomed or switching views during the draw animation can prevent it from learning the normal shoulder angle until you zoom out.

#### Tune variable scopes (VISE)

In **Aiming**, the VISE pause menu and Windows overlay use the zoom scale printed on each optic. Each slider adjusts **aim speed** at that mark. A value of 1.00 keeps the usual speed and 0.80 slows it by 20%.

| Variable optic | Zoom settings |
| --- | --- |
| Aftermath 3-9x | 3×, 4×, 5×, 6×, 7×, 8×, 9× |
| Convert 4-12x | 4×, 5×, 6×, 7×, 8×, 9×, 10×, 11×, 12× |

Zoom is continuous. With **Multiplier at 5x** set to 1.00 and **Multiplier at 6x** set to 0.80 in the same section, the multiplier at **5.5×** is 0.90. The help shows the combined speed after **Magnified Scope**. A base of 0.90 and a slider at 0.80 give 0.72× after Automatic Zoom Compensation.

The labels use the nominal range of the mounted scope. VISE provides the rendered field of view. The plugin maps the observed image size between minimum and maximum zoom onto that range, then interpolates between adjacent sliders. The same image keeps the same gain even if the zoom control has travel left. Fixed optics are unaffected.

Earlier travel and relative zoom curves are resampled in memory. Editing a curve saves the new values under `zoom_3_9_levels` or `zoom_4_12_levels`. The original lines remain available. Each new key takes precedence for its own optic.

### Trigger Assist

New installations use **Aiming → Trigger Assist → R2 Assist → Precision + Freeze** for **Sniper Rifles**. Hold L2 / LT and squeeze R2 / RT to 3% to slow the gyro. Keep squeezing to the adaptive stop to pause it. Without trigger feedback, the pause starts at 35%. Ease back to fine aim or release fully for normal speed. The stick, firing and binoculars are unaffected.

Existing files keep their switches. If both are missing, R2 Assist stays off. A file with only `sniper_r2_freeze = true` keeps Freeze alone. The **Precision** sniper profile controls the aiming curve independently of R2 Assist.

| R2 Assist | What happens when you pull R2 or RT |
| --- | --- |
| **Off** | Keep your usual aiming profile throughout the pull. |
| **Freeze** | Pause gyro at **Freeze Start**. Your saved freeze threshold still applies. |
| **Precision** | Slow down for fine corrections and keep tracking through the shot. |
| **Precision + Freeze** (default) | Pull lightly for fine aim, then pull farther to freeze. Ease back to return to precision, squeeze again to freeze, or let go to return to normal speed. |

**Require L2** is on by default. Hold L2 / LT to allow trigger assist on foot or as a passenger. The custom L2 threshold controls gyro activation only. Drivers must turn **Require L2** off to use trigger assist because L2 is the brake. Turn it off to allow R2 / RT whenever the weapon matches **R2 Weapon Filter** and camera gyro is already active. For example, choose **Activation → Weapon Held** and **All Weapons** for fine corrections with a drawn pistol without holding L2. **Hold L2** and **L2 and Weapon** still require L2 on foot. The toggle cannot enable camera gyro during gyro steering or override the touchpad gate.

**Precision Start** defaults to 3% travel in both precision modes. Raise it if resting a finger slows your aim. **Freeze Start** affects Freeze alone and also defaults to 3%. Zero reacts to the first nonzero sample. At a 3% start, release below 1.5% to return to normal speed.

**Precision Speed** starts at 15% of the profile's slow gain. Acceleration is suspended. Even a fast sweep approaches a limit of 1.8 degrees per second at this setting, before scope adjustments. Lower it for smaller corrections or raise it to track moving targets.

In **Precision + Freeze**, choose **Freeze Trigger** to decide when the gyro pauses.

| Freeze Trigger | Behavior |
| --- | --- |
| **Adaptive Stop** (default) | Freeze when the DualSense reports resistance. Ease off the stop to resume precision. Without supported feedback the plugin uses **R2 Fallback (%)**. |
| **R2 Fallback** | Always use the chosen percentage of R2 travel, even on a DualSense. This lets you keep adjusting aim through the first resistance. |

**R2 Fallback (%)** defaults to 35%. To keep aiming past resistance at 25%, try **Freeze Trigger → R2 Fallback** and set the slider to **70%**. The gyro freezes at 70%. Ease below 68% while keeping R2 partly pressed to return to precision. Squeeze to 70% to freeze again. This only changes gyro input. It leaves the trigger effect and the game's firing point alone.

The small gap prevents flicker near the threshold. It is at most two percentage points and shrinks for closely spaced thresholds. The effective fallback stays at least one point above **Precision Start** where possible. At 100% Precision Start there is no fine-aim range. Brief losses of adaptive feedback during recoil are ignored for up to 8 ms before analog travel takes over.

| R2 Weapon Filter | When it applies |
| --- | --- |
| **Sniper Rifles** (default) | With a sniper rifle drawn, regardless of optic or zoom. |
| **Scoped Weapons** | While looking through a magnified scope on any weapon. Shoulder aim, red dots and holographic sights are excluded. This needs the camera signal from VISE or PengVIn. Without it this mode stays inactive. |
| **All Weapons** | With any weapon drawn, including pistols and weapons with iron sights or red dots. |

## Configuration (`GyroAim.ini`)

An edit in the menu saves only the settings you change. If the INI file is locked or unreadable, the plugin keeps your edits in memory and tries to merge them on the next edit or reload. After restoring access, make an edit or reload before quitting to save pending changes. In PengVIn, **Reset Settings to Defaults** resets all recognized settings and preserves unknown keys.

Leave at least 5° between the deadzone and full input. In flight, the shared deadzone must leave that much room for both roll and pitch. If a file leaves less room, the plugin reduces the effective deadzone on load.

Environment variables `LARP_DS_GYRO_*` override values from `GyroAim.ini` when set:

| Key | Env override | Default | Description |
|---|---|---|---|
| `enabled` | `LARP_DS_GYRO` | `true` | Enable or disable gyro aiming |
| `menu_key` | `LARP_DS_GYRO_MENU_KEY` | `F4` | Keyboard shortcut for the standalone menu (`Shift+<key>` reloads INI; `F1`–`F12`, `Insert`, `Home`, `End`, `PgUp`, `PgDn`, `ScrollLock`, `Pause`, `0x..`, `none`). |
| `keyboard_menu` | `LARP_DS_GYRO_KEYBOARD_MENU` | `true` | Enable the configured keyboard shortcut and its Shift reload. |
| `controller_menu` | `LARP_DS_GYRO_CONTROLLER_MENU` | `true` | Enable the RB + D-pad Down shortcut. Disable it to free that combo for gameplay. |
| `menu_ui` | `LARP_DS_GYRO_MENU_UI` | `auto` | Register the native Pause menu entry when VISE supports it. Set `standalone` to use the overlay. |
| `check_updates` | `LARP_DS_GYRO_UPDATES` | `true` | Check GitHub once per session for a newer GyroAim release |
| `sensitivity_x` | `LARP_DS_GYRO_X` | `100` | Horizontal sensitivity (`1`–`300`%) |
| `sensitivity_y` | `LARP_DS_GYRO_Y` | `100` | Vertical sensitivity (`1`–`300`%) |
| `aim_profile` | `LARP_DS_GYRO_AIM_PROFILE` | `balanced` | General aim curve. Choose `custom`, `precision`, `balanced` or `responsive`. |
| `sniper_profile` | `LARP_DS_GYRO_SNIPER_PROFILE` | `precision` | Independent curve while aiming a sniper rifle. Same choices as `aim_profile`. |
| `scope_matching` | `LARP_DS_GYRO_SCOPE_MATCHING` | `100` | Automatic Zoom Compensation on VISE (0–100%). Existing files without this key keep 0%. |
| `sniper_r2_freeze` | `LARP_DS_GYRO_SNIPER_R2_FREEZE` | `true` | Pause camera gyro on physical R2 / RT travel when the filter and L2 condition match. Stick input, firing and binoculars are unaffected. |
| `r2_precision` | `LARP_DS_GYRO_R2_PRECISION` | `true` | Enable fine corrections. Set both this and `sniper_r2_freeze` to true for Precision + Freeze. |
| `r2_require_l2` | `LARP_DS_GYRO_R2_REQUIRE_L2` | `true` | Require L2 / LT for every R2 Assist mode. Set to `false` to follow the weapon filter whenever camera gyro is active. |
| `r2_precision_threshold` | `LARP_DS_GYRO_R2_PRECISION_THRESHOLD` | `3` | Trigger travel that starts Precision and Precision + Freeze (0–100%). |
| `r2_precision_gain` | `LARP_DS_GYRO_R2_PRECISION_GAIN` | `15` | Precision speed as a share of slow gain (1–100%). |
| `r2_use_fallback` | `LARP_DS_GYRO_R2_USE_FALLBACK` | `false` | Select the manual R2 Fallback instead of the controller's adaptive stop for Precision + Freeze. |
| `r2_freeze_fallback` | `LARP_DS_GYRO_R2_FREEZE_FALLBACK` | `35` | Freeze point as a percentage of travel (1–100%) when R2 Fallback is selected or adaptive feedback is unavailable. |
| `r2_freeze_mode` | `LARP_DS_GYRO_R2_FREEZE_MODE` | `sniper_rifles` | `sniper_rifles`, `scoped_weapons` (VISE or PengVIn), or `all_weapons` |
| `sniper_r2_threshold` | `LARP_DS_GYRO_SNIPER_R2_THRESHOLD` | `3` | Trigger travel that starts Freeze alone. Use `0` for the first nonzero sample or raise it if resting your finger pauses aim. Release slightly below the threshold to resume. |
| `sniper_sensitivity_x` | `LARP_DS_GYRO_SNIPER_X` | `100` | Horizontal sensitivity while aiming a sniper rifle with L2 / LT (`1`–`300`%). If the line is missing, `sensitivity_x` is used |
| `sniper_sensitivity_y` | `LARP_DS_GYRO_SNIPER_Y` | `100` | The same for vertical. If the line is missing, `sensitivity_y` is used |
| `invert_x` | `LARP_DS_GYRO_INVERT_X` | `false` | Invert horizontal gyro axis (also for sniper rifles) |
| `invert_y` | `LARP_DS_GYRO_INVERT_Y` | `false` | Invert vertical gyro axis (also for sniper rifles) |
| `activation` | `LARP_DS_GYRO_ACTIVATION` | `l2_hold` | On-foot activation. Choose `l2_hold`, `weapon`, `l2_or_weapon`, `l2_and_weapon`, `always` or `off`. |
| `custom_l2_threshold` | `LARP_DS_GYRO_CUSTOM_L2_THRESHOLD` | `false` | Use a custom L2 / LT threshold on foot. |
| `l2_threshold` | `LARP_DS_GYRO_L2_THRESHOLD` | `100` | On-foot trigger travel in whole percent (0–100). |
| `passenger_activation` | `LARP_DS_GYRO_PASSENGER_ACTIVATION` | `l2_hold` | Same choices as `activation`. Older files inherit the previous activation mode until edited. |
| `passenger_custom_l2_threshold` | `LARP_DS_GYRO_PASSENGER_CUSTOM_L2_THRESHOLD` | `false` | Use a custom threshold as a passenger. |
| `passenger_l2_threshold` | `LARP_DS_GYRO_PASSENGER_L2_THRESHOLD` | `100` | Passenger trigger travel in whole percent (0–100). |
| `driver_aim_priority` | `LARP_DS_GYRO_DRIVER_AIM_PRIORITY` | `false` | Reserve gyro for aiming while a driver has a weapon drawn. The aiming touchpad gate and shoulder clutch still apply. |
| `driving` | `LARP_DS_GYRO_DRIVING` | `r3_toggle` | Driver or pilot camera shortcut. Choose `r3_toggle` or `off`. |
| `space` | `LARP_DS_GYRO_SPACE` | `player` | Projection space: `player`, `world`, `local` |
| `smoothing_ms` | `LARP_DS_GYRO_SMOOTHING` | `10` | Smoothing window in ms (`0`–`50`, or `off`/`low`/`medium`/`high`) |
| `tightening_dps` | `LARP_DS_GYRO_TIGHTENING` | `3.0` | Small-movement stabilization threshold in deg/s (`0`–`20`) |
| `deadzone_dps` | `LARP_DS_GYRO_DEADZONE` | `0.5` | Speed deadzone in deg/s (`0`–`5`) |
| `accel` | `LARP_DS_GYRO_ACCEL` | `1.0` | Initial fast gain for unedited Custom profiles (`1.0`–`4.0`) |
| `accel_min_dps` | `LARP_DS_GYRO_ACCEL_MIN` | `5.0` | Speed where acceleration begins (deg/s) |
| `accel_max_dps` | `LARP_DS_GYRO_ACCEL_MAX` | `75.0` | Speed where acceleration peaks (deg/s) |
| `auto_calibrate` | `LARP_DS_GYRO_AUTOCAL` | `true` | Learn sensor drift while the controller is still and camera gyro is idle. Sony HID steering and flight use the same correction. |
| `touch_gate` | `LARP_DS_GYRO_TOUCH` | `false` | Aiming gate: `false`, `true` for enable on touch, or `pause_while_touched` |
| `shoulder_clutch` | `LARP_DS_GYRO_SHOULDER_CLUTCH` | `false` | Pause gyro while holding both shoulder buttons |
| `steering` | `LARP_DS_GYRO_STEERING` | `false` | Tilt-based gyro steering while driving. On Windows, the standalone DLL uses XInput and the VISE ASI uses the car's steering axis. |
| `steering_mode` | — | `auto` | `wheel`, `side_tilt`, or `auto`. The selection is shared across car steering profiles. |
| `steering_sensitivity` | `LARP_DS_GYRO_STEERING_SENS` | `1.0` | Steering sensitivity multiplier (`0.2`–`5.0`) |
| `steering_deadzone_deg` | `LARP_DS_GYRO_STEERING_DEADZONE` | `1.5` | Steering tilt deadzone in degrees (`0.0`–`15.0`) |
| `steering_lock_deg` | `LARP_DS_GYRO_STEERING_LOCK` | `45.0` | Tilt angle in degrees for full steering lock (`10.0`–`90.0`) |
| `steering_invert` | `LARP_DS_GYRO_STEERING_INVERT` | `false` | Reverse left and right for car steering |
| `steering_expo` | `LARP_DS_GYRO_STEERING_EXPO` | `0.0` | Blend from a linear response to a softer center (`0.0`–`1.0`) |
| `steering_profile` | `LARP_DS_GYRO_STEERING_PROFILE` | `balanced` | Select `custom`, `responsive`, `balanced`, or `comfort`. Existing steering sliders belong to Custom. |
| `steering_touch_gate` | `LARP_DS_GYRO_STEERING_TOUCH` | `false` | Car steering touchpad gate |
| `steering_smoothing_ms` | `LARP_DS_GYRO_STEERING_SMOOTHING` | `20.0` | Profile smoothing (`0.0`–`100.0` ms). At zero, low-speed assistance and Automatic Vehicle Response can still smooth steering. |
| `steering_speed_softening` | `LARP_DS_GYRO_STEERING_SPEED_SOFTENING` | `0.0` | Additional center softening at high speed on Native (`0.0`–`0.8`, shown as 0–80% in the menu) |
| `plane` | `LARP_DS_GYRO_PLANE` | `false` | Enable fixed-wing gyro controls in the VISE build |
| `plane_roll_sensitivity` / `plane_pitch_sensitivity` | `LARP_DS_GYRO_PLANE_ROLL_SENS` / `LARP_DS_GYRO_PLANE_PITCH_SENS` | `1.0` / `1.0` | Flight axis gain (`0.2`–`5.0`) |
| `plane_deadzone_deg` | `LARP_DS_GYRO_PLANE_DEADZONE` | `2.0` | Flight deadzone for both axes (`0.0`–`15.0`) |
| `plane_roll_lock_deg` / `plane_pitch_lock_deg` | `LARP_DS_GYRO_PLANE_ROLL_LOCK` / `LARP_DS_GYRO_PLANE_PITCH_LOCK` | `35.0` / `25.0` | Tilt in degrees for full axis input (`10.0`–`90.0`) |
| `plane_invert_roll` / `plane_invert_pitch` | `LARP_DS_GYRO_PLANE_INVERT_ROLL` / `LARP_DS_GYRO_PLANE_INVERT_PITCH` | `false` / `false` | Reverse either flight axis |
| `plane_touch_gate` | `LARP_DS_GYRO_PLANE_TOUCH` | `false` | Flight touchpad gate |
| `motorcycle` / `boat` | — | `false` | Enable the corresponding VISE steering controls. Use the same suffixes as `steering`, e.g. `boat_mode` and `motorcycle_profile`. |
| `quad` / `bicycle` / `watercraft` | — | `false` | Enable gyro steering for quads, bicycles or jet skis. Each type has its own profile in a new INI. |
| `helicopter` | — | `false` | Enable helicopter controls in VISE. Replace `plane_` with `helicopter_` for the axis settings and touchpad gate. |
| `<type>_recenter_gesture` | — | `double_tap` | Choose `double_tap` (one finger), `two_finger_tap` (one tap) or `off` per vehicle type; an existing file without the key keeps `two_finger_tap` for cars and planes. |
| `adaptive_vehicle_response` | — | `true` | Use built-in vehicle response curves in VISE. |
| `vehicle_response_strength` | — | `0.50` | Scale automatic gain and smoothing from `0.0` to `1.0` (0–100% in the menu). Zero suspends adaptation. |
| `response_toggle_key` | — | `none` | VISE keyboard toggle. Choose `Home`, `End`, `F1`–`F12` or `none`. |
| `response_toggle_pad` | — | `none` | VISE controller toggle. Choose `r3_left`, `hold_touchpad_edge` or `none`. |

If the two automatic response keys are absent, the plugin also accepts `adaptive_car_response` and `car_response_strength` respectively.

Use `steering` for cars and trucks, or the vehicle key above (including `plane`) as the type prefix. Steering profiles store their six sliders separately. For example, `boat_lock_deg` changes Custom and `boat_balanced_lock_deg` changes Balanced. The enable switch, mode, inversion, touchpad gate and reset gesture apply across that type's profiles.

If a type has no keys in an existing INI, quads and bicycles follow motorcycle settings and jet skis follow boat settings. The first edit copies the current parent settings. To resume inheritance, close the game and remove the type's switch and all its tuning keys, e.g. `quad` and `quad_*`. **Restore Selected Profile** only resets the active profile's sliders.

## Remapping (`GyroRemap.ini`)

**Legacy Remapping Rules** is the existing rule editor. It supports context-specific controller, keyboard, mouse and trackpad outputs, including holds, toggles, and the shared `shift` layer. Existing rules use the same `GyroRemap.ini` syntax. On Windows these rules use supported SDL3 pads such as the 2026 Steam Controller with Steam Input disabled. PengVIn also supports DualShock 4 and DualSense here.

On Windows, use **Choose a Button or Combo** for a direct controller-to-keyboard binding, including with a Sony HID pad. Its `bind.*` entries are independent of the legacy rules.

In the standalone overlay, **Add a button combo** captures a held modifier and a second button from a supported SDL pad. Those rules share the global `shift` modifier. If a button is already configured as `shift`, hold it first. VODKA Continued Native's **F10 → Controller** still supports individual controller-to-controller assignments.

### In the game

Open the overlay (`F4` or RB + D-pad down) and choose **Remapping → Legacy Remapping Rules**. **Add a rule** waits for you to press the button, grip or trackpad you want to remap. Click a trackpad to pick its click, or rest a finger on it to pick its touch. Then choose what it does and where it is active. Changes apply and save to `GyroRemap.ini` right away. The file keeps your comments and saves the previous version as `GyroRemap.ini.bak`. Trackpad, mouse and haptic settings are in the same editor.

The grips are listed as L4, L5, R4 and R5. The first time a Steam Controller connects and there is no `GyroRemap.ini`, one is created with a single rule: the left trackpad does nothing (its click would otherwise open the map). Delete that rule in the menu to get the map back.

### By hand

1. Open `mods\GyroRemap.ini`. If it isn't there, copy `GyroRemap.ini.example` to it, beside `GyroAim.dll`.
2. Press each grip and trackpad in-game, then look in `mods\GyroAim.log` for `SDL input changed` lines. They show the numbers to use (`buttons=16` is `btn16`, `touch=1` is `touch1`).
3. Add rules as `<context>.<source> = <target>`. Edits are picked up within about two seconds.

```ini
# Right trackpad moves the mouse; clicking it is a left click
any.touch1 = MOUSE
any.btn21 = NONE+LMB

# One grip, two jobs
foot.btn16 = X
driving.btn16 = LB

# Aim with a grip (also turns gyro on with l2_hold)
foot.btn17 = LT

# Press once to hold the throttle, again to let go
driving+radio.btn18 = toggle:RT
```

`GyroRemap.ini.example` documents every context, target and setting.

## Building from source

On Windows x64, install Rust through rustup and Visual Studio Build Tools with **Desktop development with C++**. From the repository root, run:

```powershell
.\scripts\build-windows.ps1
```

The script produces `target\dist\windows\standalone\GyroAim.dll` and `target\dist\windows\vise\GyroAim.asi`. Pass `-Variant Standalone` or `-Variant Vise` to build one version. A plain `cargo build --release --locked` still builds the standalone DLL. It is written to `target\release\GyroAim.dll`.

Run the tests with `cargo test --locked`, and add `--features vise` for the VISE plugin.

The PengVIn version is built on Linux: see [pengvin/README.md](pengvin/README.md#build-and-test).

## License

GPL-3.0-or-later. Calibration and report layouts reference [libsdl-org/SDL](https://github.com/libsdl-org/SDL) (`SDL_hidapi_ps5.c`, `SDL_hidapi_ps4.c`). Player/World-Space gyro projection formulas reference [GamepadMotionHelpers](https://github.com/JibbSmart/GamepadMotionHelpers) (MIT). Touchpad-touch gating, two-finger tap recentering, and gravity-tilt steering reference [joisful/vodka-dualsense](https://github.com/joisful/vodka-dualsense) (GPL-3.0). Steam Controller and context-aware remapping by [Sandhu-Saabji](https://github.com/Sandhu-Saabji/gVIro-Aim). VISE support, vehicle controls and Automatic Vehicle Response by [Nanquitas](https://github.com/Nanquitas/gVIro-Aim). Extracted from the pure-Rust gyro aiming PR for [skuza-oss/vodka](https://github.com/skuza-oss/vodka).

Menu control-action blocking list from [Kerosene](https://github.com/ACDevkit/Kerosene) (MIT).
