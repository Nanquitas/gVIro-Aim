# SPDX-License-Identifier: GPL-3.0-or-later
"""Run the Native fixture in a temporary game directory. Windows only."""

from contextlib import contextmanager
import ctypes as ct
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import time


def powershell(command, **variables):
    return subprocess.check_output(
        ["powershell.exe", "-NoProfile", "-NonInteractive", "-Command",
         "$ErrorActionPreference='Stop'\n" + command],
        env={**os.environ, **variables}, text=True, timeout=30, creationflags=subprocess.CREATE_NO_WINDOW,
    ).strip()


def ensure_game_closed():
    if powershell("Get-Process -Name larp,vodka-native,vodka-continued,game_scarlett_master "
                  "-ErrorAction SilentlyContinue | Select-Object -ExpandProperty Id\nexit 0"):
        raise RuntimeError("Close the game before starting a benchmark")


def read_json(path):
    return json.loads(path.read_text(encoding="utf-8-sig"))


def setup(args):
    if os.name != "nt":
        raise RuntimeError("Native capture requires Windows. Use plan or fit on other systems.")
    ensure_game_closed()
    runtime = (args.runtime or Path(os.environ["LOCALAPPDATA"]) / "vodka-continued").resolve(strict=True)
    data = (args.data or runtime / "data").resolve(strict=True)
    launcher = runtime.parent / "AmericasLauncher"
    game = args.game_dir or Path(read_json(launcher / "config.json")["GameExe"]).parent
    generation = (runtime / "cache/native/current").read_text(encoding="utf-8-sig").splitlines()[0].strip()
    if not re.fullmatch(r"[a-fA-F0-9]{32}", generation):
        raise ValueError("Unrecognized Native generation. Start Native once after updating it.")
    source = runtime / "cache/native" / generation
    required = [source / "larp.exe", source / "render.pack", runtime / "vise_core.dll",
                runtime / "plugins/vise-luau.asi", runtime / "vise.ini"]
    for path in required:
        if not path.is_file():
            raise FileNotFoundError(path)
    if not (data / "7952987A/saves").is_dir():
        raise FileNotFoundError("Expected a Native free-roam save under data/7952987A/saves")
    if args.audio_device:
        from audio import device_id
        endpoint = device_id(args.audio_device)
    else:
        endpoint = None
    return dict(runtime=str(runtime), generation=generation, data=str(data),
                game=str(game.resolve(strict=True)), endpoint=endpoint,
                vise=hashlib.sha256((runtime / "vise_core.dll").read_bytes()).hexdigest())


def environment(setup, root, batch):
    runtime = Path(setup["runtime"])
    env = os.environ.copy()
    options = runtime.parent / "AmericasLauncher/launch-options.json"
    if options.is_file():
        launch = read_json(options)["runners"]["vodka-continued"]
        for key in ("VODKA_NATIVE_VISE", "LARP_WEATHER_FIX", "LARP_DSTORAGE_WORKERS", "LARP_NO_TEARING"):
            if key in launch["env"]:
                env[key] = str(launch["env"][key])
        budget = re.search(r"(?:^|\s)--stream-budget\s+(\d+)(?:\s|$)", launch.get("extraArgs") or "")
        if budget:
            env["LARP_STREAM_BUDGET_MB"] = budget[1]
    env.pop("LARP_MFG_UNLOCKER", None)
    env.update(
        AL_RENDERER="native", LARP_GAME_DIR=setup["game"],
        LARP_DATA_DIR=str(root / "data"), LARP_CACHE_DIR=str(runtime / "cache/native/cache"),
        LARP_MODS_DIR=str(root / "mods"), LARP_SDL_PATH=str(root),
        VODKA_NATIVE_VISE_DIR=str(root), VODKA_NATIVE_INSTALL_DIR=str(root),
        VODKA_NATIVE_ROOT=str(runtime / "cache/native"), VODKA_NATIVE_SHARED_SETTINGS="1",
        LARP_NO_MODS="0", LARP_MODS_DIR_ONLY="0", LARP_CONSOLE="series-x",
        LARP_RESOLUTION="1920x1080", LARP_DISPLAY_MODE="windowed", LARP_HDR="off",
        LARP_UPSCALER="dlss", LARP_UPSCALER_SCALE="performance", LARP_PC_DLSS="1",
        LARP_PC_STREAMLINE="1", LARP_PC_RENDER_RAYS="0", LARP_RT="off", LARP_RR="off",
        LARP_RR_RAW="off", LARP_FRAME_GENERATION="off", LARP_WINDOW_MEMORY="0",
        LARP_PROMPTS="playstation", LARP_INPUT_SCRIPT=str(batch / "controls.txt"), RUST_LOG="info",
    )
    return env


def prepare(setup, root):
    runtime = Path(setup["runtime"])
    source = runtime / "cache/native" / setup["generation"]
    for directory in ("plugins", "scripts", "mods", "data/7952987A"):
        (root / directory).mkdir(parents=True)
    # Copy the executable and mutable settings. Link only large read-only assets.
    def copy_asset(src, dst):
        if Path(src).name == "render.pack" or Path(src).suffix.lower() == ".dll":
            try:
                os.link(src, dst)
                return dst
            except OSError:
                pass
        return shutil.copy2(src, dst)

    shutil.copytree(source, root / "generation", copy_function=copy_asset,
                    ignore=shutil.ignore_patterns("*.log", "*.status.json"))
    for entry in ("SDL3.dll", "xinput1_4.dll", "vise_core.dll", "vise.ini", "vise-bundle.json",
                  "ViceHook.dll", "ViceHook.ini", "bindings.ini", "profiles", "plugins/vise-luau.asi"):
        item = runtime / entry
        if item.is_dir():
            shutil.copytree(item, root / entry)
        elif item.is_file():
            shutil.copy2(item, root / entry)
    for name in ("saves", "storage", "settings.ini"):
        entry = Path("7952987A") / name
        item = Path(setup["data"]) / entry
        if item.is_dir():
            shutil.copytree(item, root / "data" / entry)
        elif item.is_file():
            shutil.copy2(item, root / "data" / entry)


def process_start_ms(child):
    """Match Native's input script clock, including slow Windows process creation."""
    created, stopped, kernel, user = (ct.c_uint64() for _ in range(4))
    if not ct.WinDLL("kernel32", use_last_error=True).GetProcessTimes(
            ct.c_void_p(int(child._handle)), ct.byref(created), ct.byref(stopped),
            ct.byref(kernel), ct.byref(user)):
        raise ct.WinError(ct.get_last_error())
    return (created.value - 116_444_736_000_000_000) // 10_000


@contextmanager
def session(setup, root, batch):
    command = [str(root / "generation/larp.exe"), "-skipToIIS"]
    env = environment(setup, root, batch)
    template = (batch / "probe.luau").read_text(encoding="utf-8")
    probe = root / "scripts/vehicle-probe.luau"
    ensure_game_closed()
    with (batch / "native.log").open("wb") as output:
        child = subprocess.Popen(command, cwd=root, env=env, stdout=output, stderr=subprocess.STDOUT)
        try:
            # Write atomically during engine startup, before VISE loads the scripts.
            start = process_start_ms(child)
            draft = root / "probe.tmp"
            draft.write_bytes(template.replace("__START_EPOCH_MS__", str(start)).encode())
            draft.replace(probe)
            if setup["endpoint"]:
                from audio import route
                route(child, setup["endpoint"])
            yield child
        finally:
            # Only close the process we started, even after a timeout or Ctrl+C.
            if child.poll() is None:
                try:
                    powershell("$p=Get-Process -Id $env:FLEET_PID -ErrorAction SilentlyContinue\n"
                               "if ($p -and $p.Path -eq $env:FLEET_EXE) { $null=$p.CloseMainWindow() }\nexit 0",
                               FLEET_PID=str(child.pid), FLEET_EXE=command[0])
                    child.wait(timeout=8)
                except (subprocess.TimeoutExpired, subprocess.CalledProcessError):
                    if child.poll() is None:
                        child.terminate()
                        child.wait(timeout=10)


def late_inputs(fragment):
    """Detect repeated late stick onsets while the batch is still running."""
    first = {}
    for line in fragment.splitlines():
        if b"fleet-drive|sample|" not in line:
            continue
        fields = line.split(b"fleet-drive|sample|", 1)[1].split(b"|")
        if len(fields) != 12:
            continue
        try:
            t, stick = float(fields[2]), float(fields[8])
        except ValueError:
            continue
        if abs(stick) >= 0.1 and t >= 0:
            first.setdefault((fields[0], fields[1]), t)
    return len(first) >= 2 and min(first.values()) > 0.45


def capture(setup, batch, seconds):
    ensure_game_closed()
    with tempfile.TemporaryDirectory(prefix="native-", dir=batch) as temp:
        root = Path(temp).resolve()
        if root.parent != batch.resolve():
            raise ValueError("Unexpected temporary directory")
        prepare(setup, root)
        log = root / "vise.log"
        deadline = time.monotonic() + seconds + 45
        late = False
        try:
            with session(setup, root, batch) as child:
                while child.poll() is None and time.monotonic() < deadline:
                    if log.is_file():
                        with log.open("rb") as stream:
                            stream.seek(max(0, log.stat().st_size - 12288))
                            chunk = stream.read()
                            if b"fleet-drive|done" in chunk:
                                break
                            if not late and log.stat().st_size < 500_000:
                                stream.seek(0)
                                late = late_inputs(stream.read())
                                if late:
                                    print("Control clock drift. Stopping this isolated batch.", flush=True)
                                    break
                    time.sleep(1)
        finally:
            if log.is_file():
                shutil.copyfile(log, batch / ("late-inputs.log" if late else "vise.log"))
        return not late
