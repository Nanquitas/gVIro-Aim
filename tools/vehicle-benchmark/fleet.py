#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Plan Native runs, verify paired turns, and generate the VISE response table."""

import argparse
import csv
import hashlib
import json
import math
import re
import statistics
from collections import defaultdict
from pathlib import Path

HERE = Path(__file__).resolve().parent
FAMILIES = {
    "car": ("Car", (16, 36, 60, 95, 145, 210, 250)),
    "motorcycle": ("Motorcycle", (16, 36, 60, 95, 145, 210)),
    "bicycle": ("Bicycle", (12, 29, 40, 52, 65, 80)),
    "quad": ("Quad", (12, 29, 45, 65, 95, 125)),
    "boat": ("Boat", (10, 20, 33, 45, 55, 80, 115)),
    "jetski": ("Watercraft", (9, 17, 28, 45, 65, 95)),
    "plane": ("Plane", (75, 120, 160, 210, 270, 340)),
    "helicopter": ("Helicopter", (0, 20, 45, 75, 125, 180)),
}
FLIGHT = {"plane", "helicopter"}
WATER = {"boat", "jetski"}
EXCLUDED = {"absent", "passive", "rail"}
SCHEDULE = "schedule.json"


def catalog(path=HERE / "models.csv"):
    models, ids = {}, set()
    with path.open(encoding="utf-8-sig", newline="") as stream:
        for row in csv.DictReader(stream):
            name, code, family = row["name"], row["id"], row["family"]
            top = float(row["estimated_max_kmh"])
            if (not re.fullmatch(r"[a-z0-9_]+", name) or name in models
                    or not re.fullmatch(r"0x[0-9a-fA-F]{16}", code) or int(code, 16) in ids
                    or int(code, 16) == 0 or family not in FAMILIES.keys() | EXCLUDED
                    or not math.isfinite(top) or top < 0):
                raise ValueError(f"Invalid or duplicate model: {name!r}")
            row["id"] = code.upper().replace("0X", "0x")
            models[name] = row
            ids.add(int(code, 16))
    if not models:
        raise ValueError("Empty catalog")
    return models


def axes(family):
    return ("roll", "pitch") if family in FLIGHT else ("yaw",)


def speeds(model):
    family = model["family"]
    if family in EXCLUDED:
        return ()
    bands = FAMILIES[family][1]
    # The Native speed estimate for water and flight is often a placeholder.
    if family in WATER | FLIGHT:
        return bands
    top = float(model["estimated_max_kmh"])
    available = tuple(s for s in bands if not top or s <= top)
    # Still exercise unusually slow vehicles, without forcing a speed they cannot sustain.
    return available or (round(top * 0.95, 1),)


def plan(models, folder, requests, repeats=1, settle=False, entries=None):
    """Both the input script and the VISE script use the process creation time."""
    folder.mkdir(parents=True, exist_ok=True)
    offset = 42.0
    controls = [(0, "every2s press A 220 menu")]
    schedule, cases = [], []
    for index, (name, requested) in enumerate(requests.items()):
        model = models[name]
        family = model["family"]
        airborne, water = family in FLIGHT, family in WATER
        command = 0.43 if airborne else 0.35
        duration = 1.14 if airborne else 1.03 if water else 0.96
        # Recovery runs allow the hull or suspension to settle before setting speed.
        rest = settle and not airborne
        begin = 4.3 if rest else 3.0
        trials, rows = [], []
        for speed, axis in requested:
            if speed not in speeds(model) or axis not in axes(family):
                raise ValueError(f"Invalid trial: {name} {axis} {speed}")
            # Compensate for drag *before* input. The estimator uses measured speed.
            entry = speed / 3.6 * (1.40 if water else 1.08 if family == "plane" else 1.07 if airborne else 1.0)
            if not (water or airborne) and entries:
                entry = entries.get(name, {}).get(str(speed), speed) / 3.6
            for repeat in range(repeats):
                for sign in (-1, 1) if repeat % 2 == 0 else (1, -1):
                    at = offset + begin
                    x, y = (0, sign * command) if axis == "pitch" else (sign * command, 0)
                    if water:
                        top = float(model["estimated_max_kmh"]) or 108
                        throttle = min(0.92, 0.08 + 1.05 * (speed / top) ** 1.4)
                    elif airborne:
                        throttle = 0.32 if family == "plane" else 0.55
                    else:
                        throttle = 0.22 if speed > 18 else 0.17
                    controls.extend([
                        (at - 0.45, f"{at - 0.45:.3f}s trigger r {throttle:.3f}"),
                        (at, f"{at:.3f}s stick l {x:.3f} {y:.3f}"),
                        (at + duration, f"{at + duration:.3f}s stick l 0 0"),
                    ])
                    if rest:
                        controls.append((at + duration, f"{at + duration:.3f}s trigger r 0"))
                    trials.append(dict(axis=axis, speed=speed / 3.6, entry_kmh=entry * 3.6, sign=sign, begin=begin,
                                       length=duration, amplitude=command, section="correction", settle=rest))
                    rows.append(f'{{"{axis}",{begin:.3f},{speed/3.6:.4f},{duration},{sign},"correction",{entry:.4f},{str(rest).lower()}}}')
                    begin = round(begin + duration + (1.72 if rest else 0.46), 3)
        length = begin + 0.65 if trials else 4.8 if family == "passive" else 0.38
        end = offset + length - 0.28
        controls.append((end, f"{end:.3f}s trigger r 0"))
        schedule.append(dict(name=name, hash=model["id"], family=family, start=offset,
                             length=length, trials=trials, isolated_world=True))
        cases.append("    {" + ",".join((json.dumps(name), json.dumps(model["id"]), json.dumps(family),
                                          f"{offset:.3f}", f"{length:.3f}", "{" + ",".join(rows) + "}",
                                          str(index % 3))) + "},")
        offset = round(offset + length, 3)
    template = (HERE / "probe.luau").read_text(encoding="utf-8")
    (folder / SCHEDULE).write_text(json.dumps(schedule, indent=2) + "\n", encoding="utf-8")
    (folder / "controls.txt").write_text("\n".join(line for _, line in sorted(controls)) + "\n", encoding="utf-8")
    (folder / "probe.luau").write_text(template.replace("__CASES__", "\n".join(cases)), encoding="utf-8")
    return offset


def read_log(path):
    statuses, samples = defaultdict(set), defaultdict(list)
    started = set()
    done = False
    for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
        if "fleet-drive|" not in line:
            continue
        kind, *parts = line.split("fleet-drive|", 1)[1].split("|")
        if kind == "start" and parts:
            started.add(parts[0])
        elif kind == "status" and len(parts) == 2:
            statuses[parts[0]].add(parts[1])
        elif kind == "done":
            done = True
        elif kind == "sample" and len(parts) == 12:
            try:
                name, index, *values = parts
                numbers = tuple(map(float, values))
                if all(map(math.isfinite, numbers)):
                    samples[name, int(index)].append(numbers)
            except ValueError:
                continue
    return statuses, samples, started, done


def angular_delta(before, after):
    return (after - before + math.pi) % math.tau - math.pi


def motion_steps(samples):
    return [(a, b, (b[1] - a[1]) / 1000) for a, b in zip(samples, samples[1:])
            if 0 < (b[1] - a[1]) <= 110 and b[0] - a[0] <= 0.14]


def delay_ms(samples, axis, onset, plateau):
    if abs(plateau) < math.radians(1.0):
        return None
    sign = math.copysign(1, plateau)
    consecutive = 0
    for window in range(3, 14):
        centre = onset + window * 0.05
        nearby = [row for row in samples if abs(row[0] - centre) <= 0.11 and row[7] == 1]
        steps = motion_steps(nearby)
        duration = sum(dt for _, _, dt in steps)
        change = sum(angular_delta(a[axis], b[axis]) for a, b, _ in steps)
        if duration >= 0.12 and sign * change >= duration * abs(plateau) * 0.63:
            consecutive += 1
            if consecutive == 2:
                return (window - 1) * 50
        else:
            consecutive = 0
    return None


def score_trial(trial, samples):
    # t, game_ms, m/s, heading, roll, pitch, lateral pad, domain, collision, traffic
    if not samples or any(len(row) != 10 or not all(map(math.isfinite, row)) for row in samples):
        return {"result": "missing_samples"}
    if any(row[8] for row in samples if row[0] <= trial["length"]):
        return {"result": "collision"}
    if any(row[9] for row in samples):
        return {"result": "foreign_vehicle"}
    axis = {"yaw": 3, "roll": 4, "pitch": 5}[trial["axis"]]
    sign = trial["sign"]
    start = 0.0
    if axis == 3:
        onsets = [row[0] for row in samples if row[6] * sign >= 0.10 and row[0] < 0.35]
        if not onsets:
            return {"result": "input_not_observed"}
        start = min(onsets)
    plateau = [row for row in samples if start + 0.18 <= row[0] <= trial["length"] - 0.08 and row[7] == 1]
    if len(plateau) < 6:
        return {"result": "insufficient_in_domain_samples"}
    steps = motion_steps(plateau)
    elapsed = sum(dt for _, _, dt in steps)
    if elapsed < 0.42 or len(steps) < len(plateau) - 3:
        return {"result": "discontinuous_samples"}
    speeds = sorted(row[2] for row in plateau)
    speed = statistics.median(speeds)
    if speeds[len(speeds) * 4 // 5] - speeds[len(speeds) // 5] > max(1.4, speed * 0.25):
        return {"result": "speed_unstable", "speed_kmh": speed * 3.6}
    change = sum(angular_delta(a[axis], b[axis]) for a, b, _ in steps)
    rate = change / elapsed
    if axis == 3:
        command = statistics.median(row[6] for row in plateau)
        travel = sum((a[2] + b[2]) * 0.5 * dt for a, b, dt in steps)
        if speed < 1.8 or travel < 0.7 or command * sign < 0.10:
            return {"result": "insufficient_lateral_command", "speed_kmh": speed * 3.6}
        if any(abs(row[6] - command) > 0.06 for row in plateau):
            return {"result": "input_unstable"}
        gain = -change / (travel * command)
    else:
        gain = rate / (sign * trial.get("amplitude", 0.43))
    minimum = 0.0025 if axis == 3 and speed * 3.6 >= 180 else 0.004
    if not minimum <= abs(gain) <= 4.0 or (axis == 3 and gain <= 0):
        return {"result": "no_consistent_turn", "speed_kmh": speed * 3.6, "gain": gain, "rate": rate}
    return {"result": "valid", "speed_kmh": speed * 3.6, "gain": gain,
            "delay_ms": delay_ms(samples, axis, start, rate)}


def nearest(family, speed):
    band = min(FAMILIES[family][1], key=lambda value: abs(value - speed))
    return band if abs(speed - band) <= max(4.0, band * 0.18) else None


def paired(family, a, b):
    """Match only the two halves of one scheduled pair, including a common speed."""
    if a["result"] != "valid" or b["result"] != "valid":
        return None, "rejected_side"
    lo, hi = a["speed_kmh"], b["speed_kmh"]
    speed = (lo + hi) / 2
    if abs(lo - hi) > max(3.0, speed * 0.15):
        return None, "different_speeds"
    band = nearest(family, speed)
    if band is None:
        return None, "off_band"
    left, right = a["gain"], b["gain"]
    mismatch = abs(left - right) / max(abs(left), abs(right))
    if left * right <= 0 or mismatch > 0.30:
        return None, "asymmetric"
    x, y = a["delay_ms"], b["delay_ms"]
    delay = (x + y) / 2 if x is not None and y is not None and abs(x - y) <= 100 else None
    return dict(band=band, measured=speed, gain=(left + right) / 2, delay=delay, mismatch=mismatch), "paired"


def check_versions(roots, current=None):
    generations = set()
    if current:
        generations.add((current["generation"], current["vise"]))
    for root in roots:
        if not root.is_dir():
            raise FileNotFoundError(root)
        metadata = root / "manifest.json"
        if metadata.is_file():
            spec = json.loads(metadata.read_text(encoding="utf-8-sig"))
            setup = spec.get("setup") or {}
            if setup.get("generation"):
                generations.add((setup["generation"], setup["vise"]))
                if len(generations) > 1:
                    raise ValueError("Runs use different Native generations or VISE builds")


def read_batches(models, roots):
    pairs, trials, starts = [], [], defaultdict(set)
    seen = set()
    seen_logs = set()
    check_versions(roots)
    for root in roots:
        for path in sorted(root.rglob(SCHEDULE)):
            folder = path.parent
            log = folder / "vise.log"
            if not log.is_file() or log.resolve() in seen or (folder / "invalid-clock.txt").exists():
                continue
            seen.add(log.resolve())
            digest = hashlib.sha256(log.read_bytes()).digest()
            if digest in seen_logs:
                continue
            seen_logs.add(digest)
            states, values, names, complete = read_log(log)
            if not complete:
                continue
            batch = f"{root.name}/{folder.relative_to(root).as_posix()}"
            for case in json.loads(path.read_text(encoding="utf-8-sig")):
                name, family = case["name"], case["family"]
                if name not in names:
                    continue
                if (name not in models or models[name]["family"] != family
                        or models[name]["id"].lower() != case["hash"].lower()):
                    raise ValueError(f"{batch}: catalog mismatch for {name}")
                starts[name].update(states[name])
                required = {"previous_vehicle_clear_before_spawn", "world_pool_scan_verified",
                            "driver_confirmed", "drive_completed"}
                if not case.get("isolated_world") or not required.issubset(states[name]):
                    continue
                series = case["trials"]
                for i in range(0, len(series) - 1, 2):
                    a, b = series[i:i+2]
                    if any(t.get("section") != "correction" for t in (a, b)):
                        continue
                    axis = a["axis"]
                    amplitude = 0.35 if axis == "yaw" else 0.43
                    if (axis not in axes(family) or {a["sign"], b["sign"]} != {-1, 1}
                            or a["speed"] != b["speed"] or a["axis"] != b["axis"]
                            or any(t["amplitude"] != amplitude for t in (a, b))):
                        raise ValueError(f"{batch}: unmatched controls on {name}")
                    target = round(a["speed"] * 3.6, 2)
                    left = score_trial(a, values[name, i + 1])
                    right = score_trial(b, values[name, i + 2])
                    pair, result = paired(family, left, right)
                    key = dict(batch=batch, model=name, family=family, axis=axis, target=target, index=i+1)
                    trials.append(dict(**key, entry_kmh=a.get("entry_kmh"),
                                       first=left["result"], second=right["result"], result=result,
                                       first_kmh=left.get("speed_kmh"), second_kmh=right.get("speed_kmh")))
                    if pair:
                        pairs.append(dict(**key, **pair))
    return pairs, trials, starts


def median(values):
    return statistics.median(values)


def summarize(pairs):
    """One vote per model, regardless of how often it was re-tested."""
    grouped = defaultdict(list)
    for pair in pairs:
        grouped[pair["family"], pair["axis"], pair["band"], pair["model"]].append(pair)
    cells = {}
    for key, observations in sorted(grouped.items()):
        delays = [r["delay"] for r in observations if r["delay"] is not None]
        gains = [r["gain"] for r in observations]
        if min(gains) * max(gains) <= 0:
            continue
        cells[key] = dict(gain=abs(median(gains)), measured=median(r["measured"] for r in observations),
                          delay=median(delays) if delays else None, pairs=len(observations))
    return cells


def fit(cells):
    """Estimate small-command gain and additional smoothing independently."""
    groups = defaultdict(list)
    for key, cell in cells.items():
        groups[key[:3]].append((key, cell))
    reference = {}
    for (family, axis, band), rows in sorted(groups.items()):
        # With one example there is no comparison. Two suffice for tiny classes.
        if len(rows) < (2 if family in {"quad", "jetski"} else 3):
            continue
        target = median(row["gain"] for _, row in rows)
        delays = [row["delay"] for _, row in rows if row["delay"] is not None]
        typical = median(delays) if len(delays) >= 3 else None
        for key, row in rows:
            delta = min(0.35, max(-0.32, target / row["gain"] - 1.0))
            delay = 0
            if typical is not None and row["delay"] is not None:
                # A lagging vehicle cannot be sped up by adding a filter.
                delay = round(min(40, max(0, typical - row["delay"]) * 0.5))
            reference[key] = (round(delta, 6), delay)
    return reference


def rust(models, reference):
    output = [
        "// SPDX-License-Identifier: GPL-3.0-or-later",
        "// Generated by tools/vehicle-benchmark/fleet.py. Each point holds gain delta and extra smoothing in ms.",
        "use super::{Curve, Family, point};", "",
        "pub(super) fn speeds(family: Family) -> &'static [f32] {", "    match family {",
    ]
    for tag, speeds_kmh in FAMILIES.values():
        values = ", ".join(f"{speed}.0" for speed in speeds_kmh)
        output.append(f"        Family::{tag} => &[{values}],")
    output.extend(["    }", "}", "", "#[rustfmt::skip]", "pub(super) static CURVES: &[Curve] = &["])
    for name in sorted(models, key=lambda m: int(models[m]["id"], 16)):
        family = models[name]["family"]
        if family in EXCLUDED:
            continue
        tag, bands = FAMILIES[family]
        for n, axis in enumerate(axes(family)):
            values = [reference.get((family, axis, s, name)) for s in bands]
            if not any(values):
                continue
            points = ", ".join(f"point({value[0]}, {value[1]})" if value else "None" for value in values)
            output.append(f'    Curve {{ model: {models[name]["id"]}, family: Family::{tag}, axis: {n}, '
                          f'points: &[{points}] }}, // {name} {axis}')
    output.append("];")
    return "\n".join(output) + "\n"


def write_csv(path, rows):
    rows = list(rows)
    with path.open("w", encoding="utf-8", newline="") as out:
        if rows:
            writer = csv.DictWriter(out, fieldnames=list(rows[0]), lineterminator="\n")
            writer.writeheader()
            writer.writerows(rows)


def export(models, roots, folder):
    pairs, trials, starts = read_batches(models, roots)
    cells = summarize(pairs)
    reference = fit(cells)
    if not reference:
        print("No comparable groups yet. Gather more models before updating the plugin.")
    folder.mkdir(parents=True, exist_ok=True)
    write_csv(folder / "vehicles.csv", (dict(model=m, family=row["family"], started=m in starts,
                                                statuses=";".join(sorted(starts.get(m, ()))))
                                        for m, row in models.items()))
    write_csv(folder / "trials.csv", trials)
    write_csv(folder / "pairs.csv", pairs)
    matrix = []
    for name, model in models.items():
        family = model["family"]
        for axis in axes(family) if family in FAMILIES else ("",):
            for speed in FAMILIES[family][1] if family in FAMILIES else ("",):
                key = family, axis, speed, name
                cell = cells.get(key, {})
                if key in reference:
                    state = "measured"
                elif key in cells:
                    state = "insufficient_peers"
                elif family in EXCLUDED:
                    state = family
                elif "no_direct_driving_command" in starts.get(name, ()) and "driver_confirmed" not in starts[name]:
                    state = "no_driver"
                elif speed not in speeds(model):
                    state = "above_estimate"
                elif name not in starts:
                    state = "not_run"
                else:
                    state = "no_reliable_pair"
                delta, extra = reference.get(key, (None, None))
                matrix.append(dict(model=name, family=family, axis=axis, band_kmh=speed, status=state,
                                   measured_kmh=cell.get("measured"), pairs=cell.get("pairs", 0),
                                   gain=cell.get("gain"), delay_ms=cell.get("delay"),
                                   gain_delta=delta, smoothing_ms=extra))
    write_csv(folder / "coverage.csv", matrix)
    bands = []
    for family, (_, centers) in FAMILIES.items():
        for axis in axes(family):
            for center in centers:
                rows = [r for r in matrix if r["family"] == family and r["axis"] == axis
                        and r["band_kmh"] == center]
                keep = [r for r in rows if r["status"] == "measured"]
                bands.append(dict(family=family, axis=axis, kmh=center, catalog=len(rows),
                                  measured=len(keep), with_delay=sum(r["delay_ms"] is not None for r in keep),
                                  with_extra_smoothing=sum(r["smoothing_ms"] > 0 for r in keep),
                                  below_estimated_limit=sum(center in speeds(models[r["model"]]) for r in rows)))
    write_csv(folder / "bands.csv", bands)
    (folder / "fleet.rs").write_bytes(rust(models, reference).encode())
    print(f"{len(starts)}/{len(models)} models checked, {len(trials)} trial pairs, {len(pairs)} accepted, "
          f"{len(reference)} points on {len({key[3] for key in reference})} models")
    return matrix


def overview(matrix):
    total = len({row["model"] for row in matrix})
    driven = {row["model"] for row in matrix if row["family"] in FAMILIES and row["status"] != "no_driver"}
    points = [row for row in matrix if row["status"] == "measured"]
    calibrated = len({row["model"] for row in points})
    rows = [
        f"The catalog contains {total} entries. Of the {len(driven)} models eligible for direct control, "
        f"the table covers {calibrated} with a total of {len(points):,} points.",
        "",
        "| Family | Catalog | With curves | Points | Extra smoothing | Speed bands with curves (km/h) |",
        "|---|---:|---:|---:|---:|---|",
    ]
    for family, (tag, bands) in FAMILIES.items():
        entries = [r for r in matrix if r["family"] == family]
        kept = [r for r in entries if r["status"] == "measured"]
        count = len({r["model"] for r in entries})
        measured = len({r["model"] for r in kept})
        name = {"car": "Cars and trucks", "jetski": "Jet skis"}.get(family, tag + "s")
        sections = []
        for axis in axes(family):
            available = {r["band_kmh"] for r in kept if r["axis"] == axis}
            label = "" if axis == "yaw" else axis.title() + " "
            sections.append(label + (", ".join(str(s) for s in bands if s in available) or "—"))
        smoothed = sum(r["smoothing_ms"] > 0 for r in kept)
        rows.append(f"| {name} | {count} | {measured} | {len(kept)} | {smoothed} | {' · '.join(sections)} |")
    return "\n".join(rows)


def update(matrix, candidate):
    measured = {(row["family"], row["axis"]) for row in matrix if row["status"] == "measured"}
    required = {(family, axis) for family in FAMILIES for axis in axes(family)}
    if required - measured or any(row["status"] == "not_run" for row in matrix):
        raise ValueError("Partial catalog. Review the candidate and finish the missing runs first.")
    root = HERE.parents[1]
    doc = root / "VEHICLE_RESPONSE.md"
    start, stop = "<!-- fleet:start -->", "<!-- fleet:end -->"
    before, remainder = doc.read_text(encoding="utf-8").split(start)
    _, after = remainder.split(stop)
    content = before + start + "\n" + overview(matrix) + "\n" + stop + after
    (root / "src/vehicle_response/fleet.rs").write_bytes(candidate.read_bytes())
    doc.write_bytes(content.encode("utf-8"))


def road_entries(models, trials):
    """Estimate speed loss before the turn. Use only actual speed when scoring."""
    ratios = defaultdict(list)
    for trial in trials:
        if trial["family"] in FLIGHT | WATER or trial["first"] != "valid" or trial["second"] != "valid":
            continue
        a, b = trial["first_kmh"], trial["second_kmh"]
        if min(a, b) <= 0 or abs(a - b) > max(3.0, 0.075 * (a + b)):
            continue
        target = trial["target"]
        entry = trial.get("entry_kmh") or target
        ratios[trial["model"], target].append(2 * entry / (a + b))
    entries = defaultdict(dict)
    for (name, speed), factors in ratios.items():
        factor = min(1.35, max(0.8, median(factors)))
        limit = float(models[name]["estimated_max_kmh"]) or math.inf
        entries[name][f"{speed:g}"] = round(min(limit, speed * factor), 3)
    return entries


def requests_for(models, previous=(), selected=(), entries=None):
    """For a top-up run, retry cells without a matched pair, including sparse classes."""
    pairs, attempts, starts = read_batches(models, previous)
    if entries is not None:
        entries.update(road_entries(models, attempts))
    covered = summarize(pairs)
    work = {}
    for name, row in models.items():
        if selected and name not in selected:
            continue
        if "no_direct_driving_command" in starts.get(name, ()) and "driver_confirmed" not in starts[name]:
            continue
        family = row["family"]
        trials = [(speed, axis) for speed in speeds(row) for axis in axes(family)
                  if (family, axis, speed, name) not in covered]
        if trials or (family in EXCLUDED and name not in starts):
            work[name] = trials
    return work


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--models", type=Path, default=HERE / "models.csv")
    actions = parser.add_subparsers(dest="action", required=True)
    fit_parser = actions.add_parser("fit", help="Score one or more run directories without launching Native")
    fit_parser.add_argument("output", type=Path)
    fit_parser.add_argument("runs", type=Path, nargs="+")
    fit_parser.add_argument("--update", action="store_true", help="Replace the source table and coverage in the guide")
    for action in ("plan", "run"):
        run = actions.add_parser(action, help="Prepare batches" if action == "plan" else "Prepare and run isolated batches on Windows")
        run.add_argument("folder", type=Path)
        run.add_argument("--fill", type=Path, nargs="+", default=[], help="Retry gaps in these runs of the same build")
        run.add_argument("--families", nargs="+", choices=list(FAMILIES), help="Limit to these vehicle families")
        run.add_argument("--only", nargs="+", help="Limit to specific model names")
        run.add_argument("--repeat", type=int, default=1, help="Number of matched pairs per band and axis")
        run.add_argument("--settle", action="store_true", help="Allow extra time for hull or suspension settling")
        run.add_argument("--batch-size", type=int, default=20)
        if action == "run":
            run.add_argument("--runtime", type=Path, help="VODKA Continued directory")
            run.add_argument("--game-dir", type=Path, help="Game directory if Americas Launcher is unavailable")
            run.add_argument("--data", type=Path, help="Source data directory containing a save suitable for free roam")
            run.add_argument("--audio-device", help="Exact name of an optional Windows 11 playback device")
    args = parser.parse_args()
    models = catalog(args.models)
    if args.action == "fit":
        matrix = export(models, args.runs, args.output)
        if args.update:
            if models != catalog():
                parser.error("Update the repository's models.csv before replacing the shipped reference.")
            if len(read_batches(models, args.runs)[2]) != len(models):
                parser.error("Incomplete catalog. Keep the candidate and retry missing models.")
            update(matrix, args.output / "fleet.rs")
        return
    if not (1 <= args.repeat <= 5 and 1 <= args.batch_size <= 40):
        parser.error("Use 1–5 repeats and a batch size of 1–40")
    if args.only and set(args.only) - models.keys():
        parser.error(f"Unknown models: {sorted(set(args.only) - models.keys())}")
    if any(not root.is_dir() for root in args.fill):
        parser.error("A supplied run directory does not exist")
    selected = args.only
    if args.families:
        selected = [m for m in (selected or models) if models[m]["family"] in args.families]
        if not selected:
            parser.error("No models match these filters")
    entries = {}
    requests = requests_for(models, args.fill, selected, entries)
    if not requests:
        parser.error("No remaining tests for this selection")
    folder = args.folder.resolve()
    folder.mkdir(exist_ok=True, parents=True)
    names = sorted(requests, key=lambda name: (models[name]["family"], name))
    if args.action == "run":
        import native
        setup = native.setup(args)
        check_versions(args.fill, setup)
    else:
        setup = {}
    manifest = json.dumps(dict(models=models, requests=requests, repeats=args.repeat,
                               batch_size=args.batch_size, setup=setup, settle=args.settle, entries=entries), indent=2, sort_keys=True)
    manifest_path = folder / "manifest.json"
    if manifest_path.exists():
        if manifest_path.read_text(encoding="utf-8") != manifest:
            parser.error("The run settings have changed. Use a fresh output directory.")
    elif any(folder.iterdir()):
        parser.error("Select an empty directory for a new run")
    else:
        manifest_path.write_text(manifest, encoding="utf-8")
    total = 0
    for i in range(0, len(names), args.batch_size):
        batch = folder / f"batch-{i // args.batch_size + 1:04d}"
        log = batch / "vise.log"
        if log.exists() and read_log(log)[3]:
            print(f"{batch.name} already complete")
            continue
        group = {name: requests[name] for name in names[i:i + args.batch_size]}
        seconds = plan(models, batch, group, args.repeat, args.settle, entries)
        total += seconds
        print(f"{batch.name}: {len(group)} models, {seconds:.0f} seconds", flush=True)
        if args.action == "run":
            for _ in range(2):
                if native.capture(setup, batch, seconds):
                    break
            else:
                raise RuntimeError(f"Persistent control clock mismatch in {batch}. Check late-inputs.log.")
            if not log.exists() or not read_log(log)[3]:
                raise RuntimeError(f"Incomplete run in {batch}. Check the logs and resume with the same command.")
    print(f"Scheduled {total / 60:.1f} minutes")
    if args.action == "run":
        export(models, [*args.fill, folder], folder / "results")


if __name__ == "__main__":
    main()
