# Automatic Vehicle Response

The VISE plugin adjusts small gyro inputs according to model, axis and speed. Your selected profile, the full range of the controls and manual stick priority remain available. Automatic response cannot equalize traction, braking or turning radius.

## Built-in curves

The VISE build compiles the response curves from `src/vehicle_response/fleet.rs` into `GyroAim.asi`. The plugin uses the same curves from the first drive onward. No calibration file is required or written. The controller's **Auto Calibrate** setting still compensates for sensor drift independently.

Each point covers a model, an axis and one speed band. Extra smoothing counts only points with a positive additional delay. A speed listed for a family can be missing on individual models.

<!-- fleet:start -->
The catalog contains 329 entries. Of the 284 models eligible for direct control, the table covers 274 with a total of 1,387 points.

| Family | Catalog | With curves | Points | Extra smoothing | Speed bands with curves (km/h) |
|---|---:|---:|---:|---:|---|
| Cars and trucks | 205 | 196 | 999 | 324 | 16, 36, 60, 95, 145, 210, 250 |
| Motorcycles | 20 | 20 | 95 | 0 | 16, 36, 60, 95, 145, 210 |
| Bicycles | 7 | 7 | 31 | 0 | 12, 29, 40, 52, 65 |
| Quads | 3 | 3 | 13 | 1 | 12, 29, 45, 65, 95, 125 |
| Boats | 27 | 22 | 69 | 19 | 10, 20, 33, 45, 55, 80, 115 |
| Jet skis | 3 | 3 | 10 | 2 | 9, 17, 28, 45 |
| Planes | 11 | 11 | 82 | 26 | Roll 75, 120, 160, 210, 270, 340 · Pitch 160, 210, 270, 340 |
| Helicopters | 12 | 12 | 88 | 12 | Roll 0, 20, 45, 75, 125, 180 · Pitch 0, 45, 75 |
<!-- fleet:end -->

To refresh these measurements after a game update, follow `tools/vehicle-benchmark/README.md` in the source tree. The benchmark runs in an isolated Native instance. Only maintainers need Python and the measurement tools.

## How a correction is selected

The plugin looks up the model when you take the controls. Cars can also use wheelbase and mass. During play the plugin reads speed, using horizontal speed for helicopters when available. It filters jitter with a 160 ms time constant. Changing vehicle, resuming after a pause or encountering a gap longer than 250 ms resets that filter. A speed change of at least 35 km/h bypasses it.

For each axis the plugin blends adjacent bands. At a fraction `t` from the lower band to the upper one, the upper weight is `t² × (3 − 2t)`. For example, at 21 km/h between 16 and 36 km/h, the two weights are about 84.4% and 15.6%. Beyond the first or last band the measured effect fades over one adjacent band interval.

- At a measured point, the gain adjustment is 75% of the measured correction plus 25% of the car geometry estimate. The geometry term is zero for other vehicle types.
- At an unmeasured point, cars keep their geometry estimate where available. Other vehicles keep the profile response. Missing points add no smoothing. Blending these contributions fades the measured correction in and out at gaps.
- **Response Strength** scales both the resulting gain adjustment and additional smoothing. Zero strength and the off switch both bypass the automatic stage.

For a normalized gyro command `x`, the gain stage computes `x × (1 + adjustment × (1 - x²))`. The extra filter affects small commands and fades between magnitudes 0.22 and 0.70. Manual stick correction remains independent.

## Measuring a point

The isolated course sends equal and opposite commands on land, on water or in free flight. It confirms the driver, model, previous vehicle removal and vehicle pool scan. The scorer excludes obstructed passes, collisions, strong turns, unstable speeds and unreliable input.

1. For lateral steering, detect at least 0.10 actual stick input within 350 ms. Measure the stable interval from 180 ms after onset to 80 ms before release. Require at least six samples covering 420 ms. Discard invalid steps and reject discontinuous series.
2. Unwrap heading changes, then divide by integrated distance and signed input. Require at least 0.7 m travelled at 1.8 m/s or more. Flight uses roll and pitch in radians per second per scripted stick amplitude. Only ratios within the same axis and family are compared.
3. Reject a speed spread from the 20th to the 80th percentile greater than the larger of 1.4 m/s and 25% of median speed. Pair only the two directions of the same scheduled pass. Their speeds must differ by at most the larger of 3 km/h and 15% of the mean. Require the same gain sign and at most 30% disagreement relative to the larger magnitude.
4. Use the closest band to the **measured** mean speed within the larger of 4 km/h and 18% of the band center. Take a median per model before computing the family median. Require three models, or two for quads and jet skis. Compute `clamp(family median / measured gain - 1, -0.32, 0.35)`.
5. Estimate the delay to 63% of the steady turn rate in 50 ms steps. Require two successive windows above threshold, bilateral agreement within 100 ms and at least three models with valid delays. Add half the difference between the family median delay and the model delay when positive, capped at 40 ms before strength scaling. This estimates relative vehicle response. Measuring end-to-end controller latency requires a separate test.

## Car geometry and original validation

Let `L` be wheelbase in metres (accepted range 1.4–6.8) and `m` mass in kilograms. The geometry factor is `(L / 3.1)^a × clamp((m / 1700)^b, 0.90, 1.12)`. Missing mass gives a mass factor of one. Without valid wheelbase the geometry adjustment is zero. Subtract one from the factor, clamp to −0.25…+0.30 and multiply by the weight. The code blends coefficients and weights smoothly between rows.

| km/h | a | b | Weight | Models held out in turn | Median absolute error, constant → fitted |
|---:|---:|---:|---:|---:|---:|
| 8 | 0.80 | 0.13 | 0 | — | — |
| 16 | 0.80 | 0.13 | 1 | 172 | 12.54% → 3.43% |
| 36 | 0.66 | 0.22 | 1 | 169 | 12.52% → 3.94% |
| 60 | 1.15 | 0 | 0.80 | 175 | 13.23% → 3.99% |
| 95 | 0.93 | 0 | 0.55 | 172 | 11.17% → 7.11% |
| 145 | 0.76 | 0 | 0.25 | 127 | 8.94% → 7.11% |
| 190 | 0.76 | 0 | 0 | — | — |

For the fit, take model medians within the larger of 4 km/h and 7% of the target. Regress log gain on an intercept and log wheelbase relative to 3.1 m, adding log mass relative to 1,700 kg at 16 and 36 km/h. Use a ridge penalty of 0.02 excluding the intercept. The correction uses the inverse relationship. Leave out a whole model, refit and score `100 × abs(exp(predicted log gain - observed log gain) - 1)`. At 210 km/h the 90th percentile worsened from 30.34% to 31.42%, so geometry fades out by 190 km/h.

These figures describe the offline fit before runtime weighting. They do not measure the improvement a player will feel. The repository includes the resulting table, while exact refitting requires the original trial logs.

## Reading a capture

**Record Inputs** keeps up to ten minutes of active recording per vehicle type. A 320,000-row cap can shorten the window at high sample rates. **Save Capture** writes a folder under `mods\GyroAim-captures`. Recording never changes the reference. Compare runs using `time_us`, the elapsed wall time from the first retained row. Keep segments separate across pauses.

| File | What to check |
|---|---|
| `capture.txt` | Initial settings, elapsed and active time, and samples dropped due to contention. |
| `transitions.csv` | Start of each segment and changes of model, gyro availability, automatic response or strength. |
| `sensors.csv` | Raw motion and grip. In flight, use the roll and pitch columns for the commands before and after the gate. Lateral input columns are blank. |
| `steering.csv` or `flight.csv` | Manual and gyro input, final game input and tuning on each axis. The axis stream indicates whether automatic tuning was available to the filter. |
| `vehicle.csv` | Game time in ms, angles in radians, model, speed, automatic response state and tuning by axis. Diagnostic rejection flags identify potentially misleading telemetry. |

`speed_kmh` is total speed. `response_speed_kmh` is the input to the speed filter. `control_speed_kmh` selects the correction. `gain_delta` is fractional and `smoothing_s` is in seconds. The `command_x` and `command_y` fields show the recent final command when available during automatic response. The steering and flight streams provide the full recorded input series.

`response_source_x` and, in flight, `response_source_y` show which data contributed to each axis. `Measured` indicates full band coverage. `Blended` means partial coverage. `Geometry` indicates a car geometry estimate alone. `Profile` means no automatic adjustment was available. `MissingSpeed` and `Disabled` identify a bypass. The streams have different sample rates. A capture cannot reproduce every game frame.
