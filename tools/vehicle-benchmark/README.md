# Native vehicle benchmarks

Use this tool to rebuild the curves after a game or physics update. The shipped ASI contains the generated data. The game never runs these scripts during normal play.

## Requirements

- Python 3.10 or later. Planning, scoring and the tests use the standard library.
- For capture, Windows, a working VODKA Continued Native installation with VISE, the VISE Luau plugin and a free-roam save. The default paths use Americas Launcher. Run the new Native version once and close it before starting a campaign.
- Start from the repository root. Use a new output directory outside the repository for each game version. Allow roughly two hours for a full pass. Do not send controller input during a run.

The runner stages each batch in a temporary directory, copies the save and loads only the benchmark script with VISE Luau. It uses the installation's Native asset and shader caches. It runs in a 1920 × 1080 window with DLSS Performance, HDR, ray tracing and frame generation off. The test removes ambient vehicles near the course, suppresses police and traffic, and moves the character between the airport, open water and flight test areas. **Never copy the probe into your regular scripts folder.**

## Run a campaign

```powershell
$bench = "tools/vehicle-benchmark/fleet.py"
$run = "../native-fleet-01"
python $bench run $run
```

By default, the runner uses the existing Windows playback route. On Windows 11 you can select and verify an output using `--audio-device "Game (RØDECaster)"`. Supply the exact device name. The audio helper targets the test process and leaves system volume and mute unchanged.

Other options include `--runtime` for the VODKA Continued root, `--game-dir` for the game directory, and `--data` for a separate Native data directory containing `7952987A/saves`. The current Native generation and VISE must already be configured. The tool does not install or update either one.

- Run `python $bench plan ../fleet-plan` to inspect the full schedule without launching the game. Keep plans separate from captures.
- Use `--only banshee mule` or `--families boat jetski` for a targeted run. Use `--repeat 2` to repeat each pair in reverse order. A small subset may lack enough peers to generate an independent table.
- To resume, run the same command with the same output directory. Completed batches have a final marker in `vise.log`. Incomplete batches restart in a fresh copy. If the first two detected stick movements arrive more than 450 ms late, the runner saves `late-inputs.log` and retries the batch once. Individual turns still have to meet the tighter scoring thresholds. The runner closes only the game process it started.
- To retry cells with no usable pair, run `python $bench run ../native-fill-01 --fill $run`. Add `--settle` for extra neutral time before each road and water pass. This lets a hull settle on the water before the speed is set. Only combine runs from the same game and VISE version. For a game update, start a new campaign without `--fill`.
- Check [models.csv](models.csv) against the updated catalog. Add new model names and 64-bit IDs, confirm the family and update estimated top speeds in km/h if necessary. The fixture verifies spawned IDs. It does not discover new vehicle names automatically.

## Review and integrate

Each batch includes a machine-readable schedule, controller script, VISE probe and logs. Keep the logs local as they can include local paths. Inspect the aggregate files under `results/`.

| File | Contents |
|---|---|
| `vehicles.csv` | Catalog checks, seating and vehicle removal |
| `trials.csv` | Paired controls and reasons for rejection |
| `pairs.csv` | Valid bilateral measurements including speed, gain and delay |
| `coverage.csv` | Model, axis, band, measurements and applied corrections or fallback reason |
| `bands.csv` | Coverage by family, axis and speed |
| `fleet.rs` | Candidate table for the VISE plugin |

The runner tests road speeds up to the estimated maximum. Watercraft and flight speed estimates can be placeholders, so those families attempt all bands. Trial entry speeds can be higher than the target to compensate for drag. On land `--fill` also estimates the entry speed needed from earlier stable turns. It limits the change to −20% through +35% of the target and respects the estimated maximum. The actual speed determines the accepted band. Trains, passive equipment, missing models and vehicles with no direct driver control receive no synthetic corrections.

Review changes in coverage, outliers, failed spawns, missing peers and unusually high delays. A catalog check alone does not establish a valid curve. See [the scoring method](../../VEHICLE_RESPONSE.md#measuring-a-point) for the acceptance rules.

```powershell
# Re-score without the game. Append other same-version run folders after $run.
python $bench fit ../fleet-candidate $run
# Once reviewed, regenerate the embedded table and documentation.
python $bench fit ../fleet-candidate $run --update
python -B tools/vehicle-benchmark/test_fleet.py
cargo test --locked --features vise
./scripts/build-windows.ps1 -Variant Vise
```

Use the same run list for review and update, including any gap-filling runs. Only `fit --update` writes to the source tree. It requires the complete catalog and at least one usable point on each supported axis of every family. Inspect the Git diff before publishing. The release step creates `target/dist/windows/vise/GyroAim.asi`. No separate data file is required for players.
