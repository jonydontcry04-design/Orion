"""Orion lab: repeatable measurements of the runtime on this PC.

Subcommands
  hardware   what this PC has, each figure marked detected or unavailable
  session    start the title from a launch plan, hold the scene, sample it
  compare    two session reports, before and after
  frames     look for broken frames in a folder of PNG captures

A launch plan is what `orion-launcher.exe --playtest-plan <settings folder>`
prints. Every report says what was measured, what was derived and what this
PC could not provide; nothing is filled in with a guess. Scored sessions and
capture sessions are separate runs: `--capture` marks a session as unscored.

Only the process this tool started is sampled and closed. It changes no
system setting and touches no other process.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import threading
import time
from pathlib import Path

UNAVAILABLE = "unavailable"
ANSI = re.compile(r"\x1b\[[0-9;]*m")
PRESENTS = re.compile(
    r"times between presents over (\d+) frames: shortest ([\d.]+) ms, median ([\d.]+), "
    r"95th percentile ([\d.]+), 99th\s+([\d.]+), longest ([\d.]+); change from one to the next: "
    r"median ([\d.]+) ms, 95th percentile ([\d.]+), largest ([\d.]+)"
)
PACING = re.compile(
    r"frame pacing over (\d+) frames: (\d+) over twice the median \(([\d.]+) ms\); since start: "
    r"(\d+) frames, 99\.9th percentile ([\d.]+) ms, (\d+) over twice their window's median"
)
PHASE = re.compile(r'startup: phase reached phase="([^"]+)" ms=(\d+)')
STAMP = re.compile(r"^\d{4}-\d\d-\d\dT(\d\d):(\d\d):(\d\d\.\d+)Z")
CARD = re.compile(r"card memory summary pools=(.*?) idle_lowered")


def powershell(script: str, timeout: int = 60) -> str:
    done = subprocess.run(
        ["powershell", "-NoProfile", "-NonInteractive", "-Command", script],
        capture_output=True, text=True, timeout=timeout, encoding="utf-8", errors="replace",
    )
    return done.stdout.strip()


def measured(value, unit=None):
    if value in (None, "", []):
        return {"value": None, "source": UNAVAILABLE}
    out = {"value": value, "source": "detected"}
    if unit:
        out["unit"] = unit
    return out


HARDWARE = r"""
$ErrorActionPreference='SilentlyContinue'
$cpu = Get-CimInstance Win32_Processor | Select-Object -First 1
$os = Get-CimInstance Win32_OperatingSystem
$gpus = @(Get-CimInstance Win32_VideoController | ForEach-Object { @{name=$_.Name; driver=$_.DriverVersion; pnp=$_.PNPDeviceID} })
$mem = @(Get-CimInstance Win32_PhysicalMemory | ForEach-Object { @{gb=[math]::Round($_.Capacity/1GB,1); mhz=$_.ConfiguredClockSpeed; part=("$($_.PartNumber)").Trim(); millivolts=$_.ConfiguredVoltage; slot=$_.DeviceLocator} })
$board = Get-CimInstance Win32_BaseBoard
$drives = @(Get-PhysicalDisk | ForEach-Object { @{name=$_.FriendlyName; media="$($_.MediaType)"; bus="$($_.BusType)"; gb=[math]::Round($_.Size/1GB)} })
$clock = (Get-CimInstance Win32_PerfFormattedData_Counters_ProcessorInformation -Filter "Name='_Total'").PercentProcessorPerformance
$plan = (Get-CimInstance -Namespace root/cimv2/power Win32_PowerPlan -Filter 'IsActive=true').ElementName
$disks = @(Get-CimInstance Win32_LogicalDisk -Filter 'DriveType=3' | ForEach-Object { @{drive=$_.DeviceID; free_gb=[math]::Round($_.FreeSpace/1GB,1); size_gb=[math]::Round($_.Size/1GB,1)} })
$adapters = @(Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUAdapterMemory | ForEach-Object { @{dedicated_mb=[math]::Round($_.DedicatedUsage/1MB); shared_mb=[math]::Round($_.SharedUsage/1MB)} })
$thermal = @(Get-CimInstance -Namespace root/wmi MSAcpi_ThermalZoneTemperature | ForEach-Object { [math]::Round($_.CurrentTemperature/10-273.15,1) })
@{
  cpu=$cpu.Name; cores=$cpu.NumberOfCores; threads=$cpu.NumberOfLogicalProcessors; mhz=$cpu.MaxClockSpeed
  os=$os.Caption; build=$os.BuildNumber
  ram_total_mb=[math]::Round($os.TotalVisibleMemorySize/1KB); ram_free_mb=[math]::Round($os.FreePhysicalMemory/1KB)
  commit_limit_mb=[math]::Round($os.TotalVirtualMemorySize/1KB); commit_free_mb=[math]::Round($os.FreeVirtualMemory/1KB)
  gpus=$gpus; memory_modules=$mem; disks=$disks; gpu_memory_in_use=$adapters; thermal_c=$thermal
  l2_kb=$cpu.L2CacheSize; l3_kb=$cpu.L3CacheSize; board="$($board.Manufacturer) $($board.Product)"; bios=(Get-CimInstance Win32_BIOS).SMBIOSBIOSVersion
  drives=$drives; clock_pct=$clock; power_plan=$plan
} | ConvertTo-Json -Depth 4 -Compress
"""


def displays() -> dict:
    """Every attached display: its current mode and the largest mode and the
    highest refresh rate its driver lists. From the Windows display API, so a
    mode listed is one the monitor, the cable and the card agreed on."""
    try:
        import ctypes
        from ctypes import wintypes
    except ImportError:
        return {"value": None, "source": UNAVAILABLE}
    if not hasattr(ctypes, "windll"):
        return {"value": None, "source": UNAVAILABLE, "why": "not Windows"}

    class Device(ctypes.Structure):
        _fields_ = [("cb", wintypes.DWORD), ("name", wintypes.WCHAR * 32), ("string", wintypes.WCHAR * 128),
                    ("flags", wintypes.DWORD), ("id", wintypes.WCHAR * 128), ("key", wintypes.WCHAR * 128)]

    class Mode(ctypes.Structure):
        _fields_ = [("device", wintypes.WCHAR * 32), ("spec", wintypes.WORD), ("driver", wintypes.WORD),
                    ("size", wintypes.WORD), ("extra", wintypes.WORD), ("fields", wintypes.DWORD),
                    ("x", wintypes.LONG), ("y", wintypes.LONG), ("orientation", wintypes.DWORD),
                    ("fixed", wintypes.DWORD), ("color", ctypes.c_short), ("duplex", ctypes.c_short),
                    ("yres", ctypes.c_short), ("tt", ctypes.c_short), ("collate", ctypes.c_short),
                    ("form", wintypes.WCHAR * 32), ("logpixels", wintypes.WORD), ("bpp", wintypes.DWORD),
                    ("width", wintypes.DWORD), ("height", wintypes.DWORD), ("dflags", wintypes.DWORD),
                    ("hz", wintypes.DWORD), ("pad", wintypes.DWORD * 8)]

    user = ctypes.windll.user32
    found = []
    index = 0
    while True:
        device = Device(cb=ctypes.sizeof(Device))
        if not user.EnumDisplayDevicesW(None, index, ctypes.byref(device), 0):
            break
        index += 1
        if not device.flags & 1:  # attached to the desktop
            continue
        mode = Mode(size=ctypes.sizeof(Mode))
        if not user.EnumDisplaySettingsW(device.name, -1, ctypes.byref(mode)):
            continue
        current = {"width": mode.width, "height": mode.height, "hz": mode.hz, "bits": mode.bpp,
                   "portrait": mode.orientation in (1, 3)}
        sizes, rates, n = set(), set(), 0
        while user.EnumDisplaySettingsW(device.name, n, ctypes.byref(mode)):
            sizes.add((mode.width, mode.height))
            rates.add(mode.hz)
            n += 1
        largest = max(sizes, key=lambda s: s[0] * s[1]) if sizes else None
        found.append({
            "primary": bool(device.flags & 4),
            "current": current,
            "aspect": round(current["width"] / current["height"], 3) if current["height"] else None,
            "largest_listed": list(largest) if largest else None,
            "highest_hz_listed": max(rates) if rates else None,
            "modes_listed": n,
        })
    return measured(found)


def memory_note(modules: list) -> dict:
    """What the modules' own part numbers say against the speed they run at.
    A part number that carries its rated speed is the only source used."""
    notes = []
    for module in modules:
        rated = re.search(r"(?:-|C?)(2[4-9]\d\d|[3-5]\d\d\d)(?:C\d\d|\b|-)", module.get("part") or "")
        if rated and module.get("mhz") and int(rated.group(1)) > module["mhz"] + 100:
            notes.append(f'{module.get("part")} is rated {rated.group(1)} MHz by its part number and runs at {module["mhz"]}')
    parts = {m.get("part") for m in modules if m.get("part")}
    if len(parts) > 1:
        notes.append("modules of different part numbers are fitted together")
    return {"value": notes or None, "source": "derived from the part numbers" if notes else UNAVAILABLE,
            "why": "a memory profile (XMP or DOCP) is set in the firmware, not from Windows"}


def instructions() -> dict:
    """Instruction sets Windows says the processor and system have enabled."""
    try:
        import ctypes
        has = ctypes.windll.kernel32.IsProcessorFeaturePresent
        names = {"sse4.2": 38, "avx": 39, "avx2": 40, "avx512f": 41}
        return {"value": {name: bool(has(code)) for name, code in names.items()}, "source": "detected"}
    except (OSError, AttributeError):
        return {"value": None, "source": UNAVAILABLE}


def display_signal() -> dict:
    """Each active display's signal as Windows drives it: connector, refresh rate,
    colour encoding, bits a channel, and whether HDR is offered and on."""
    try:
        import ctypes as C
        import ctypes.wintypes as W
        user = C.WinDLL("user32")

        class Luid(C.Structure):
            _fields_ = [("low", W.DWORD), ("high", W.LONG)]

        class Rational(C.Structure):
            _fields_ = [("num", C.c_uint32), ("den", C.c_uint32)]

        class Source(C.Structure):
            _fields_ = [("adapter", Luid), ("id", C.c_uint32), ("mode", C.c_uint32), ("status", C.c_uint32)]

        class Target(C.Structure):
            _fields_ = [("adapter", Luid), ("id", C.c_uint32), ("mode", C.c_uint32), ("technology", C.c_uint32),
                        ("rotation", C.c_uint32), ("scaling", C.c_uint32), ("refresh", Rational), ("scan", C.c_uint32),
                        ("available", W.BOOL), ("status", C.c_uint32)]

        class DisplayPath(C.Structure):
            _fields_ = [("source", Source), ("target", Target), ("flags", C.c_uint32)]

        class Mode(C.Structure):
            _fields_ = [("kind", C.c_uint32), ("id", C.c_uint32), ("adapter", Luid), ("raw", C.c_byte * 48)]

        class Header(C.Structure):
            _fields_ = [("kind", C.c_uint32), ("size", C.c_uint32), ("adapter", Luid), ("id", C.c_uint32)]

        class Colour(C.Structure):
            _fields_ = [("header", Header), ("value", C.c_uint32), ("encoding", C.c_uint32), ("bits", C.c_uint32)]

        class Name(C.Structure):
            _fields_ = [("header", Header), ("flags", C.c_uint32), ("technology", C.c_uint32), ("maker", C.c_uint16),
                        ("product", C.c_uint16), ("connector", C.c_uint32), ("name", C.c_wchar * 64), ("path", C.c_wchar * 128)]

        paths_n, modes_n = C.c_uint32(), C.c_uint32()
        active = 2
        if user.GetDisplayConfigBufferSizes(active, C.byref(paths_n), C.byref(modes_n)):
            return {"value": None, "source": UNAVAILABLE}
        paths, modes = (DisplayPath * paths_n.value)(), (Mode * modes_n.value)()
        if user.QueryDisplayConfig(active, C.byref(paths_n), paths, C.byref(modes_n), modes, None):
            return {"value": None, "source": UNAVAILABLE}
        connectors = {0: "VGA", 4: "DVI", 5: "HDMI", 10: "DisplayPort", 11: "DisplayPort (embedded)", 0x80000000: "internal"}
        encodings = {0: "RGB", 1: "YCbCr 4:4:4", 2: "YCbCr 4:2:2", 3: "YCbCr 4:2:0"}
        rows = []
        for path in paths[:paths_n.value]:
            colour, name = Colour(), Name()
            for info, kind in ((colour, 9), (name, 2)):
                info.header.kind, info.header.size = kind, C.sizeof(info)
                info.header.adapter, info.header.id = path.target.adapter, path.target.id
                user.DisplayConfigGetDeviceInfo(C.byref(info))
            refresh = path.target.refresh
            rows.append({"monitor": name.name, "connector": connectors.get(name.technology, str(name.technology)),
                         "refresh_hz": round(refresh.num / refresh.den, 3) if refresh.den else None,
                         "encoding": encodings.get(colour.encoding, str(colour.encoding)), "bits_per_channel": colour.bits,
                         "hdr_offered": bool(colour.value & 1), "hdr_on": bool(colour.value & 2)})
        return measured(rows)
    except (OSError, AttributeError, ValueError):
        return {"value": None, "source": UNAVAILABLE}


def vendor(pnp: str) -> str:
    match = re.search(r"VEN_([0-9A-Fa-f]{4})", pnp or "")
    return {"1002": "AMD", "10DE": "NVIDIA", "8086": "Intel"}.get(match.group(1).upper() if match else "", "other")


def hardware() -> dict:
    raw = powershell(HARDWARE)
    try:
        d = json.loads(raw)
    except ValueError:
        return {"error": "the system did not answer the hardware query"}
    as_list = lambda v: v if isinstance(v, list) else ([] if v is None else [v])
    gpus = [
        {"name": g.get("name"), "vendor": vendor(g.get("pnp")), "driver": g.get("driver")}
        for g in as_list(d.get("gpus"))
    ]
    return {
        "cpu": measured(d.get("cpu")),
        "cores": measured(d.get("cores")),
        "threads": measured(d.get("threads")),
        "cpu_rated_mhz": measured(d.get("mhz"), "MHz"),
        "os": measured(d.get("os")),
        "os_build": measured(d.get("build")),
        "ram_total": measured(d.get("ram_total_mb"), "MB"),
        "ram_free": measured(d.get("ram_free_mb"), "MB"),
        "commit_limit": measured(d.get("commit_limit_mb"), "MB"),
        "commit_free": measured(d.get("commit_free_mb"), "MB"),
        "memory_modules": measured(as_list(d.get("memory_modules"))),
        "memory_note": memory_note(as_list(d.get("memory_modules"))),
        "cpu_cache": measured({"l2_kb": d.get("l2_kb"), "l3_kb": d.get("l3_kb")} if d.get("l3_kb") else None),
        "cpu_instructions": instructions(),
        # Above 100 the processor runs over its rated clock (boost); it is one reading, taken idle.
        "cpu_clock_now_pct_of_rated": measured(d.get("clock_pct"), "%"),
        "board": measured((d.get("board") or "").strip() or None),
        "bios": measured(d.get("bios")),
        "power_plan": measured(d.get("power_plan")),
        "drives": measured(as_list(d.get("drives"))),
        "display_signal": display_signal(),
        "gpus": measured(gpus),
        "gpu_memory_in_use": measured(as_list(d.get("gpu_memory_in_use"))),
        "disks": measured(as_list(d.get("disks"))),
        "displays": displays(),
        "variable_refresh": {"value": None, "source": UNAVAILABLE,
                             "why": "not exposed as a setting; a session's display counts show whether the refreshes follow the presents"},
        # ACPI thermal zones need rights or firmware support most PCs do not give.
        "temperatures_c": measured(as_list(d.get("thermal_c"))),
        "gpu_temperature_c": {"value": None, "source": UNAVAILABLE,
                              "why": "needs the vendor's own interface (ADLX, NVAPI, IGCL); not read by this tool"},
        "power_limits": {"value": None, "source": UNAVAILABLE, "why": "not exposed to an unprivileged process"},
    }


# One long-lived sampler: a line of JSON every few seconds. Starting a shell
# per sample would cost more processor time than the figures are worth.
SAMPLER = r"""
$ErrorActionPreference='SilentlyContinue'
$id=%d; $every=%d; $cores=[Environment]::ProcessorCount
$last=$null; $at=Get-Date
while ($true) {
  $p=Get-Process -Id $id; if (-not $p) { break }
  $now=Get-Date; $cpu=$null
  if ($last -ne $null) { $cpu=[math]::Round(100*($p.TotalProcessorTime.TotalSeconds-$last)/(($now-$at).TotalSeconds*$cores),1) }
  $last=$p.TotalProcessorTime.TotalSeconds; $at=$now
  $eng=@(Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine -Filter "Name like 'pid_$($id)_%%'")
  $gpu=$null; if ($eng.Count) { $gpu=($eng | Group-Object { ($_.Name -split 'engtype_')[1] } | ForEach-Object { ($_.Group | Measure-Object UtilizationPercentage -Sum).Sum } | Measure-Object -Maximum).Maximum }
  $gm=@(Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUProcessMemory -Filter "Name like 'pid_$($id)_%%'")
  $ded=$null; $sh=$null; if ($gm.Count) { $ded=[math]::Round(($gm | Measure-Object DedicatedUsage -Sum).Sum/1MB); $sh=[math]::Round(($gm | Measure-Object SharedUsage -Sum).Sum/1MB) }
  $os=Get-CimInstance Win32_OperatingSystem
  @{ws_mb=[math]::Round($p.WorkingSet64/1MB); private_mb=[math]::Round($p.PrivateMemorySize64/1MB); cpu_pct=$cpu; gpu_pct=$gpu; vram_mb=$ded; shared_gpu_mb=$sh; threads=$p.Threads.Count; handles=$p.HandleCount; pc_ram_free_mb=[math]::Round($os.FreePhysicalMemory/1KB)} | ConvertTo-Json -Compress
  [Console]::Out.Flush()
  Start-Sleep -Seconds $every
}
"""


class Sampler:
    def __init__(self, pid: int, every: int):
        self.rows: list[dict] = []
        self.proc = subprocess.Popen(
            ["powershell", "-NoProfile", "-NonInteractive", "-Command", SAMPLER % (pid, every)],
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, encoding="utf-8", errors="replace",
        )
        self.began = time.time()
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        for line in self.proc.stdout:
            try:
                row = json.loads(line)
            except ValueError:
                continue
            row["t"] = round(time.time() - self.began, 1)
            self.rows.append(row)

    def stop(self):
        if self.proc.poll() is None:
            self.proc.terminate()


def series(rows: list[dict], key: str) -> dict:
    values = [r[key] for r in rows if r.get(key) is not None]
    if not values:
        return {"source": UNAVAILABLE}
    ordered = sorted(values)
    return {
        "source": "detected", "samples": len(values), "first": values[0], "last": values[-1],
        "min": ordered[0], "median": ordered[len(ordered) // 2], "max": ordered[-1],
    }


def growth(rows: list[dict], key: str) -> dict:
    """Least-squares slope of a memory series, per minute. A steady rise over a
    held scene is what a leak looks like; one session cannot prove one."""
    points = [(r["t"], r[key]) for r in rows if r.get(key) is not None]
    if len(points) < 6:
        return {"source": UNAVAILABLE, "why": "fewer than six samples"}
    n = len(points)
    mx = sum(p[0] for p in points) / n
    my = sum(p[1] for p in points) / n
    den = sum((p[0] - mx) ** 2 for p in points)
    slope = sum((p[0] - mx) * (p[1] - my) for p in points) / den if den else 0.0
    return {"source": "derived", "mb_per_minute": round(slope * 60, 1), "samples": n}


def clock(line: str):
    m = STAMP.match(line)
    return int(m.group(1)) * 3600 + int(m.group(2)) * 60 + float(m.group(3)) if m else None


def parse_log(text: str, begin: float | None = None, end: float | None = None) -> dict:
    """The runtime's own figures from its log. `begin` and `end` are seconds
    since the first line and bound the frame-interval windows used."""
    first = None
    windows, phases, card = [], {}, None
    pacing, session = [], None
    budgets, shown, draws = [], [], []
    lines = ANSI.sub("", text).splitlines()
    for line in lines:
        at = clock(line)
        if at is None:
            continue
        if first is None:
            first = at
        since = (at - first) % 86400
        m = PHASE.search(line)
        if m:
            phases[m.group(1)] = int(m.group(2))
        m = CARD.search(line)
        if m:
            card = m.group(1)
        m = PRESENTS.search(line)
        if m and (begin is None or since >= begin) and (end is None or since <= end):
            windows.append([float(x) for x in m.groups()])
        inside = (begin is None or since >= begin) and (end is None or since <= end)
        if inside and BUDGET in line:
            budgets.append({k: float(v) for k, v in FIELD.findall(line.split(BUDGET, 1)[1])})
        if inside and SHOWN in line:
            shown.append({k: float(v) for k, v in FIELD.findall(line.split(SHOWN, 1)[1])})
        m = DRAWS.search(line)
        if m and inside:
            draws.append(int(m.group(1)))
        m = PACING.search(line)
        if m and (begin is None or since >= begin) and (end is None or since <= end):
            pacing.append((int(m.group(1)), int(m.group(2))))
            session = (int(m.group(4)), float(m.group(5)), int(m.group(6)))
    out = {
        "startup_ms": phases or {"source": UNAVAILABLE},
        "errors": sum(" ERROR " in line for line in lines),
        "panics": sum("panicked at" in line for line in lines),
        "card_memory_pools_mb": card or UNAVAILABLE,
    }
    out["frame_budget"] = frame_budget(budgets)
    out["display"] = display_counts(shown)
    out["scene"] = scene_held(draws)
    frames = sum(w[0] for w in windows)
    if not frames:
        out["frames"] = {"source": UNAVAILABLE, "why": "no frame-interval lines in the measured span"}
        return out
    weighted = lambda i: round(sum(w[0] * w[i] for w in windows) / frames, 1)
    # The log gives percentiles per window of about five seconds, not the
    # frames themselves. A whole-run percentile cannot be rebuilt from them,
    # so the figures say what they are.
    out["frames"] = {
        "source": "derived from the runtime's per-window figures",
        "windows": len(windows),
        "frames": int(frames),
        "median_ms": weighted(2),
        "p95_ms_mean_of_windows": weighted(3),
        "p99_ms_mean_of_windows": weighted(4),
        "p99_ms_worst_window": max(w[4] for w in windows),
        "longest_frame_ms": max(w[5] for w in windows),
        "windows_with_a_frame_over_50_ms": sum(w[5] > 50 for w in windows),
        "frame_to_frame_change_p95_ms": weighted(7),
        "one_percent_low_fps": round(1000 / weighted(4), 1) if weighted(4) else None,
        "one_percent_low_note": "1000 / mean of the windows' 99th percentiles; an approximation",
    }
    if pacing:
        counted = sum(n for n, _ in pacing)
        slow = sum(k for _, k in pacing)
        # Exact counts from the runtime, summed over the measured span. The
        # 99.9th percentile is the runtime's own, over every frame since it
        # started (loading included), because it cannot be rebuilt from windows.
        out["frames"]["hitches"] = {
            "definition": "a time between presents over twice its window's median",
            "count": slow,
            "frames_counted": counted,
            "per_thousand_frames": round(1000 * slow / counted, 2) if counted else None,
            "since_start_frames": session[0],
            "since_start_p999_ms": session[1],
            "since_start_count": session[2],
        }
    else:
        out["frames"]["hitches"] = {"source": UNAVAILABLE, "why": "this runtime build does not log frame pacing"}
    return out


BUDGET = "frame budget: mean a frame of the layer's own times and waits"
SHOWN = "display: refreshes that passed against the presents shown"
DRAWS = re.compile(r", (\d+) draws/frame")


def frame_budget(rows: list[dict]) -> dict:
    """Mean per frame of the layer's own times and waits over the measured span,
    weighted by each line's frames. The slots are summed over threads and can
    lie inside one another: they are read one by one, not added up."""
    frames = sum(row.get("frames", 0) for row in rows)
    if not frames:
        return {"source": UNAVAILABLE, "why": "this runtime build does not log the frame budget"}
    names = [name for name in rows[0] if name != "frames"]
    out = {name: round(sum(row.get("frames", 0) * row.get(name, 0.0) for row in rows) / frames, 2) for name in names}
    out["source"] = "the runtime's own per-frame slots, mean over the span"
    out["note"] = "slots overlap across threads and nested waits; they do not add up to the interval"
    return out


def display_counts(rows: list[dict]) -> dict:
    """What the display did with the presents of the measured span, from the swap chain's own counts."""
    presents = int(sum(row.get("presents", 0) for row in rows))
    if not presents:
        return {"source": UNAVAILABLE, "why": "the swap chain gave no frame statistics in the measured span"}
    refreshes = int(sum(row.get("refreshes", 0) for row in rows))
    again = int(sum(row.get("shown_again", 0) for row in rows))
    without = int(sum(row.get("without_a_refresh", 0) for row in rows))
    seconds = sum(row.get("seconds", 0) for row in rows)
    return {
        "source": "DXGI frame statistics, summed over the span",
        "presents": presents,
        "refreshes": refreshes,
        "refreshes_per_second": round(refreshes / seconds, 1) if seconds else None,
        "refreshes_showing_a_frame_again": again,
        "presents_without_a_refresh_of_their_own": without,
        "shown_again_per_thousand_presents": round(1000 * again / presents, 1),
        "without_a_refresh_per_thousand_presents": round(1000 * without / presents, 1),
        "note": "at a cap below the refresh rate every frame is shown again by design; compare like with like",
    }


def scene_held(draws: list[int]) -> dict:
    """Whether the scene stayed the one being measured: a pause or a menu
    shows as a window with a small part of the usual draws."""
    if not draws:
        return {"source": UNAVAILABLE}
    ordered = sorted(draws)
    median = ordered[len(ordered) // 2]
    return {"source": "the runtime's draws per frame, per window", "draws_median": median, "draws_min": ordered[0],
            "draws_max": ordered[-1], "held": ordered[0] >= 0.5 * median}


LONG_FRAME = "hitch: frame interval exceeded threshold"
LONG_FRAME_THREADS = "threads on a processor during long frame"
STOOD = "where the frame's chain stood once the frame was late"
AWAITED_STOOD = "where the thread the title's main thread waits for stood, its signal late"
THREAD = re.compile(r"(\*?)([^;]+?)#(\d+) ([\d.]+)ms ([\d.]+)% \(usual ([\d.]+)%\)")


LEVEL = "threads on a processor over the last frames"


WAIT_KINDS = ("WaitForSingleObject", "WaitForMultipleObjects", "condition variable", "WaitOnAddress", "critical section",
              "SRW lock", "Sleep", "wait")
WAIT = re.compile(r"^(?:(.+?)#\d+ )?(" + "|".join(WAIT_KINDS) + r") \+(0x[0-9a-f]+) ([\d.]+)ms x(\d+) \(usual ([\d.]+)ms\)"
                  r"(?: woken by (.+?)#(\d+) then ([\d.]+)ms to run)?$")


def wait_list(text: str) -> list:
    """The title's waits of a line: the kind of call, the place in the title that made it, its
    time, and when known the thread whose signal ended it and how long the waiter then took to run."""
    rows = []
    for part in text.strip('"').split(";"):
        m = WAIT.match(part.strip())
        if not m:
            continue
        thread, kind, place, ms, calls, usual, by, by_id, wake = m.groups()
        row = {"kind": kind, "place": place, "ms": float(ms), "calls": int(calls), "usual_ms": float(usual)}
        if thread:
            row["thread"] = thread
        if by:
            row.update(woken_by=f"{by}#{by_id}", ms_to_run_after_the_signal=float(wake))
        rows.append(row)
    return rows


# Where the presenting thread's long frame went, by its largest part.
RAN, WAITED, WOKEN_LATE, UNTIMED = ("on a processor", "waiting for another thread's signal",
                                    "signalled but not yet running", "neither running nor in a timed wait")


def where_it_went(row: dict) -> str | None:
    """A long frame's largest part for the thread that presents: running, waiting for a signal
    that had not come, signalled and waiting for a processor, or none of those (ready to run
    without a processor, or inside a call that is not timed). None without the waits' times."""
    if "presenter_wait_ms" not in row:
        return None
    wake = min(row.get("presenter_wake_ms", 0.0), row["presenter_wait_ms"])
    parts = {RAN: row["presenter_cpu_ms"], WAITED: row["presenter_wait_ms"] - wake, WOKEN_LATE: wake,
             UNTIMED: row.get("presenter_other_ms", 0.0)}
    return max(parts, key=parts.get)


def thread_list(text: str) -> list:
    return [{"name": name.strip(), "presenter": bool(star), "cpu_ms": float(ms), "share_pct": float(pct), "usual_pct": float(usual)}
            for part in text.strip('"').split(";") for star, name, _tid, ms, pct, usual in THREAD.findall(part.strip())]


def work_levels(text: str, world_s: float | None = None) -> dict:
    """How many processors the runtime's process, and the whole system, kept busy over
    each window of frames: what a long frame's thread times are read against."""
    first, rows = None, []
    for line in ANSI.sub("", text).splitlines():
        at = clock(line)
        if at is None:
            continue
        if first is None:
            first = at
        if LEVEL not in line:
            continue
        fields = dict(FIELD.findall(line.split(LEVEL, 1)[1]))
        try:
            row = {"at_s": round((at - first) % 86400, 1), "process_processors": float(fields["process_processors"]),
                   "presenter_share": float(fields["presenter_share"]), "page_faults": int(fields["page_faults"])}
        except (KeyError, ValueError):
            continue
        system = fields.get("system_processors", "None").removeprefix("Some(").rstrip(")")
        row["system_processors"] = float(system) if system != "None" else None
        row["busiest"] = [{"name": t["name"], "share_pct": t["share_pct"]} for t in thread_list(fields.get("top", ""))[:5]]
        for name in ("presenter_wait_ms", "presenter_wake_ms", "all_wake_ms"):
            if name in fields:
                row[name + "_per_frame"] = float(fields[name])
        for name in ("by_owner", "layer_by_kind"):
            if name in fields:
                row[name] = {part.rsplit(" ", 1)[0].strip(): float(part.rsplit(" ", 1)[1])
                             for part in fields[name].strip('"').split(";") if part.strip()}
        if "presenter_waits" in fields:
            row["presenter_waits_per_frame"] = wait_list(fields["presenter_waits"])
        since = row["at_s"]
        row["when"] = ("unknown" if world_s is None else "loading" if since < world_s
                       else "first minute in the world" if since < world_s + 60 else "later")
        rows.append(row)
    if not rows:
        return {"count": 0, "note": "none reported (they need --trace-long-frames)"}
    summary = {}
    for when in sorted({row["when"] for row in rows}):
        group = [row for row in rows if row["when"] == when]
        own = sorted(row["process_processors"] for row in group)
        whole = sorted(row["system_processors"] for row in group if row["system_processors"] is not None)
        summary[when] = {"windows": len(group), "process_processors_median": own[len(own) // 2], "process_processors_max": own[-1],
                         "system_processors_median": whole[len(whole) // 2] if whole else None,
                         "system_processors_max": whole[-1] if whole else None}
    return {"count": len(rows), "logical_processors": os.cpu_count(), "by_period": summary, "windows": rows}


def thread_rows(line: str) -> dict | None:
    """The runtime's line about which threads ran during a long frame. Times are on a
    processor, so several threads together can exceed the frame."""
    fields = dict(FIELD.findall(line.split(LONG_FRAME_THREADS, 1)[1]))
    try:
        out = {"dt_ms": float(fields["dt_ms"]), "presenter_cpu_ms": float(fields["presenter_cpu_ms"]),
               "process_cpu_ms": float(fields["process_cpu_ms"]), "threads_running": int(fields["running"]),
               "page_faults": int(fields["page_faults"])}
    except (KeyError, ValueError):
        return None
    out["threads"] = thread_list(fields.get("top", ""))
    for name in ("presenter_wait_ms", "presenter_wake_ms", "presenter_other_ms"):
        if name in fields:
            out[name] = float(fields[name])
    for name in ("chain", "timeline", "main_awaited"):
        if fields.get(name, '""').strip('"'):
            out[name] = fields[name].strip('"')
    if "presenter_waits" in fields:
        out["presenter_waits"] = wait_list(fields["presenter_waits"])
        out["other_waits"] = wait_list(fields.get("other_waits", ""))
        out["where_it_went"] = where_it_went(out)
    return out
FIELD = re.compile(r"\b([a-z_]+)=(\"[^\"]*\"|[^\s,]+)")
# The runtime's time slots of a long frame. They overlap (workers, nested
# waits), so they say where time went, not how it adds up.
SLOTS = ("present_ms", "prep_ms", "pre_prep_ms", "gpu_wait_ms", "thin_wait_ms", "heapfeed_ms", "pso_wait_ms",
         "residency_ms", "copies_ms", "copyback_ms", "dlssfg_ms", "fg_lock_ms", "fg_submit_ms", "fg_present_ms")
WORK = ("draws", "submissions", "lists")
# A thread counts as busier than usual in a long frame from this many points of a processor.
ABOVE_USUAL_PCT = 25


def long_frames(text: str, world_s: float | None = None) -> dict:
    """Every long frame the runtime reported, with the slot that took most of it and
    the work it carried. `world_s` (seconds since the first line when the world was
    reached) splits them into loading, the first minute in the world, and later."""
    first, rows, stood, awaited = None, [], None, []
    for line in ANSI.sub("", text).splitlines():
        at = clock(line)
        if at is None:
            continue
        if first is None:
            first = at
        if AWAITED_STOOD in line:
            fields = dict(FIELD.findall(line.split(AWAITED_STOOD, 1)[1]))
            awaited.append({"at_s": round((at - first) % 86400, 1), "since_its_last_signal_ms": fields.get("since_its_last_signal_ms"),
                            "stood": fields.get("stood", "").strip('"')})
            continue
        if STOOD in line:
            # The watcher's line comes while the frame is still running: it belongs to the next long frame.
            fields = dict(FIELD.findall(line.split(STOOD, 1)[1]))
            stood = (at, {"into_frame_ms": fields.get("into_frame_ms"), "stood": fields.get("stood", "").strip('"')})
            continue
        if LONG_FRAME_THREADS in line:
            threads = thread_rows(line)
            if threads and rows and rows[-1]["dt_ms"] == threads.pop("dt_ms") and "threads" not in rows[-1]:
                rows[-1].update(threads)
            continue
        if LONG_FRAME not in line:
            continue
        fields = {}
        for key, value in FIELD.findall(line.split(LONG_FRAME, 1)[1]):
            try:
                fields[key] = float(value.removeprefix("Some(").rstrip(")"))
            except ValueError:
                pass
        if "dt_ms" not in fields:
            continue
        since = round((at - first) % 86400, 1)
        slot = max(SLOTS, key=lambda name: fields.get(name, 0.0))
        share = fields.get(slot, 0.0) / fields["dt_ms"] if fields["dt_ms"] else 0.0
        row = {"at_s": since, "dt_ms": fields["dt_ms"], "largest_slot": slot if share >= 0.5 else "none over half",
               "largest_slot_ms": fields.get(slot, 0.0)}
        for name in WORK + ("prep_max_ms", "making"):
            if name in fields:
                row[name] = fields[name]
        if world_s is None:
            row["when"] = "unknown"
        elif since < world_s:
            row["when"] = "loading"
        elif since < world_s + 60:
            row["when"] = "first minute in the world"
        else:
            row["when"] = "later"
        # A sample from within the last quarter second is of this frame.
        if stood and 0 <= (at - stood[0]) % 86400 <= 0.25:
            row["stood_when_late"] = stood[1]
        stood = None
        rows.append(row)
    if not rows:
        return {"count": 0, "note": "none reported at the runtime's threshold (LARP_HITCH_MS, 65 ms unless set)"}
    summary = {}
    for when in sorted({row["when"] for row in rows}):
        group = [row for row in rows if row["when"] == when]
        by_slot = {}
        for row in group:
            by_slot[row["largest_slot"]] = by_slot.get(row["largest_slot"], 0) + 1
        entry = {"count": len(group), "longest_ms": max(row["dt_ms"] for row in group),
                 "by_largest_slot": dict(sorted(by_slot.items(), key=lambda item: -item[1]))}
        for name in WORK:
            values = sorted(row[name] for row in group if name in row)
            if values:
                entry[f"{name}_median"] = values[len(values) // 2]
        traced = [row for row in group if "threads" in row]
        if traced:
            shares = sorted(row["presenter_cpu_ms"] / row["dt_ms"] for row in traced if row["dt_ms"])
            entry["with_thread_times"] = len(traced)
            entry["presenter_on_a_processor_share_median"] = round(shares[len(shares) // 2], 2) if shares else None
            entry["page_faults_median"] = sorted(row["page_faults"] for row in traced)[len(traced) // 2]
            above = {}
            for row in traced:
                for thread in row["threads"]:
                    if thread["share_pct"] - thread["usual_pct"] >= ABOVE_USUAL_PCT:
                        above[thread["name"]] = above.get(thread["name"], 0) + 1
            entry["threads_well_above_their_usual_share"] = dict(sorted(above.items(), key=lambda item: -item[1]))
            went, longest_wait = {}, {}
            for row in traced:
                if row.get("where_it_went"):
                    went[row["where_it_went"]] = went.get(row["where_it_went"], 0) + 1
                if row.get("presenter_waits"):
                    top = row["presenter_waits"][0]
                    key = f'{top["kind"]} {top["place"]}'
                    longest_wait[key] = longest_wait.get(key, 0) + 1
            if went:
                entry["presenter_largest_part"] = dict(sorted(went.items(), key=lambda item: -item[1]))
                entry["presenter_longest_wait_at"] = dict(sorted(longest_wait.items(), key=lambda item: -item[1]))
        summary[when] = entry
    return {"count": len(rows), "source": "the runtime's own long-frame reports",
            "slots_note": "slots overlap across threads; the largest one is named only when it covers half the frame",
            "by_period": summary, "frames": rows, "awaited_thread_when_late": awaited}


def close(proc: subprocess.Popen) -> None:
    if proc.poll() is not None:
        return
    subprocess.run(["taskkill", "/PID", str(proc.pid)], capture_output=True)
    try:
        proc.wait(20)
    except subprocess.TimeoutExpired:
        subprocess.run(["taskkill", "/F", "/PID", str(proc.pid)], capture_output=True)
        proc.wait(20)


def session(args) -> int:
    plan = json.loads(Path(args.plan).read_text(encoding="utf-8"))["localWarm"]
    env = dict(os.environ)
    for key, value in plan["env"].items():
        if value is None:
            env.pop(key, None)
        else:
            env[key] = value
    changed = {}
    for pair in args.set or []:
        key, _, value = pair.partition("=")
        env[key] = value
        changed[key] = value
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    if args.trace_long_frames:
        # Report every frame over this many ms, with the submission detail line.
        env["LARP_HITCH_MS"] = str(args.trace_long_frames)
        env["LARP_LOG_HITCH_DETAIL"] = "1"
        changed["LARP_HITCH_MS"] = env["LARP_HITCH_MS"]
        changed["LARP_LOG_HITCH_DETAIL"] = "1"
    if args.capture:
        frames_dir = out / "frames"
        frames_dir.mkdir(exist_ok=True)
        env["LARP_CAPTURE"] = str(frames_dir)
    log = out / "runtime.log"
    marker = Path(plan["cwd"]) / args.ready_file if args.ready_file else None
    began = time.time()
    with open(log, "wb") as sink:
        proc = subprocess.Popen([plan["program"], *plan["args"]], cwd=plan["cwd"], env=env,
                                stdout=sink, stderr=subprocess.STDOUT)
        sampler = None
        ready = None
        try:
            while time.time() - began < args.startup_timeout and proc.poll() is None:
                time.sleep(2)
                text = ANSI.sub("", log.read_text(encoding="utf-8", errors="replace"))
                in_world = 'phase="world drawn"' in text
                if marker is not None:
                    try:
                        in_world = in_world and marker.stat().st_mtime >= began and args.ready_text in marker.read_text(errors="replace")
                    except OSError:
                        in_world = False
                if in_world:
                    ready = time.time() - began
                    break
            span = None
            if ready is not None:
                time.sleep(args.settle)
                sampler = Sampler(proc.pid, args.every)
                held = time.time()
                while time.time() - held < args.hold and proc.poll() is None:
                    time.sleep(1)
                span = (held - began, time.time() - began)
            survived = proc.poll() is None
        finally:
            if sampler:
                sampler.stop()
            close(proc)
    text = log.read_text(encoding="utf-8", errors="replace")
    report = {
        "tool": "orion-lab session 1",
        "scored": not (args.capture or args.trace_long_frames),
        "label": args.label,
        "hold_s": args.hold,
        "settle_s": args.settle,
        "environment_changes": changed,
        "reached_world_s": round(ready, 1) if ready is not None else None,
        "survived_hold": survived,
        "exit_code": proc.returncode,
        "hardware": hardware(),
        "runtime": parse_log(text, *(span or (None, None))) if span else parse_log(text),
    }
    report["runtime"]["long_frames"] = long_frames(text, ready)
    report["runtime"]["work_levels"] = work_levels(text, ready)
    rows = sampler.rows if sampler else []
    report["process"] = {
        key: series(rows, key)
        for key in ("ws_mb", "private_mb", "cpu_pct", "gpu_pct", "vram_mb", "shared_gpu_mb", "threads", "handles", "pc_ram_free_mb")
    }
    report["process"]["private_growth"] = growth(rows, "private_mb")
    report["process"]["vram_growth"] = growth(rows, "vram_mb")
    report["not_measured"] = [
        "input-to-photon latency (needs an external sensor or a vendor overlay)",
        "GPU temperature, clock and power (need the vendor's own interface)",
        "per-frame times (the runtime logs percentiles per window)",
    ]
    if args.capture:
        report["frames_check"] = check_frames(out / "frames")
    (out / "session.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
    (out / "samples.json").write_text(json.dumps(rows), encoding="utf-8")
    if not getattr(args, "quiet", False):
        print(json.dumps({k: report[k] for k in ("reached_world_s", "survived_hold", "exit_code")}))
        print(json.dumps(report["runtime"].get("frames"), indent=1))
        print(json.dumps(report["process"], indent=1))
    return 0 if ready is not None and survived else 1


def pick(report: dict, path: str):
    node = report
    for part in path.split("."):
        if not isinstance(node, dict) or part not in node:
            return None
        node = node[part]
    return node if isinstance(node, (int, float)) else None


# (path, name, lower is better, change that counts as worse)
METRICS = [
    ("reached_world_s", "seconds to the world", True, 0.10),
    ("runtime.startup_ms.startup pipelines drained", "ms to startup pipelines drained", True, 0.10),
    ("runtime.frames.median_ms", "median frame ms", True, 0.03),
    ("runtime.frames.p95_ms_mean_of_windows", "95th percentile ms (mean of windows)", True, 0.05),
    ("runtime.frames.p99_ms_mean_of_windows", "99th percentile ms (mean of windows)", True, 0.05),
    ("runtime.frames.p99_ms_worst_window", "99th percentile ms (worst window)", True, 0.25),
    ("runtime.frames.frame_to_frame_change_p95_ms", "frame-to-frame change p95 ms", True, 0.25),
    ("runtime.frames.windows_with_a_frame_over_50_ms", "windows with a frame over 50 ms", True, 0.25),
    ("process.private_mb.max", "private memory MB (max)", True, 0.05),
    ("process.ws_mb.max", "working set MB (max)", True, 0.05),
    ("process.vram_mb.max", "video memory MB (max)", True, 0.05),
    ("process.cpu_pct.median", "process CPU % (median)", True, 0.15),
    ("process.gpu_pct.median", "GPU % (median)", True, 0.15),
    ("runtime.errors", "errors logged", True, 0.0),
    ("runtime.frames.hitches.per_thousand_frames", "hitches per thousand frames", True, 0.25),
    ("runtime.frame_budget.prep_ms", "layer preparing ms a frame", True, 0.10),
    ("runtime.frame_budget.present_ms", "present ms a frame", True, 0.15),
    ("runtime.frame_budget.list_wait_ms", "wait for list translation ms a frame", True, 0.15),
    ("runtime.frame_budget.gpu_wait_ms", "wait for the GPU ms a frame", True, 0.15),
    ("runtime.frame_budget.pace_hold_ms", "held by frame pacing ms a frame", True, 0.25),
    ("runtime.display.without_a_refresh_per_thousand_presents", "presents without a refresh, per thousand", True, 0.25),
]


def compare_reports(before: dict, after: dict) -> list[dict]:
    rows = []
    for path, name, lower_better, tolerance in METRICS:
        a, b = pick(before, path), pick(after, path)
        if a is None or b is None:
            rows.append({"metric": name, "before": a, "after": b, "verdict": "not comparable"})
            continue
        change = (b - a) / a if a else (0.0 if b == a else float("inf"))
        worse = change > tolerance if lower_better else change < -tolerance
        better = change < -tolerance if lower_better else change > tolerance
        rows.append({
            "metric": name, "before": a, "after": b,
            "change_pct": None if change == float("inf") else round(100 * change, 1),
            "verdict": "worse" if worse else "better" if better else "within noise",
        })
    return rows


def compare(args) -> int:
    before = json.loads(Path(args.before).read_text(encoding="utf-8"))
    after = json.loads(Path(args.after).read_text(encoding="utf-8"))
    rows = compare_reports(before, after)
    notes = []
    if not (before.get("scored") and after.get("scored")):
        notes.append("a capture session is in the comparison: its timings are not a score")
    if before.get("hold_s") != after.get("hold_s"):
        notes.append("the sessions held the scene for different times")
    notes.append("one session per side: a difference inside the tolerance, or seen once, is not a result")
    result = {"before": before.get("label"), "after": after.get("label"), "rows": rows, "notes": notes}
    if args.json_out:
        Path(args.json_out).write_text(json.dumps(result, indent=2), encoding="utf-8")
    width = max(len(r["metric"]) for r in rows)
    for r in rows:
        print(f'{r["metric"]:<{width}}  {str(r["before"]):>10}  {str(r["after"]):>10}  '
              f'{"" if r.get("change_pct") is None else format(r["change_pct"], "+.1f") + "%":>8}  {r["verdict"]}')
    for note in notes:
        print("note:", note)
    return 0


def spread(values: list) -> dict | None:
    values = sorted(v for v in values if v is not None)
    if not values:
        return None
    middle = len(values) // 2
    median = values[middle] if len(values) % 2 else (values[middle - 1] + values[middle]) / 2
    return {"median": round(median, 2), "min": values[0], "max": values[-1], "n": len(values)}


def compare_sets(before: list[dict], after: list[dict]) -> list[dict]:
    """Several sessions a side. A figure is worse or better only when the
    medians differ by more than its tolerance and the two sides' ranges do
    not overlap; anything else is within the spread of the sessions."""
    rows = []
    for path, name, lower_better, tolerance in METRICS:
        a, b = spread([pick(r, path) for r in before]), spread([pick(r, path) for r in after])
        if a is None or b is None:
            rows.append({"metric": name, "before": a, "after": b, "verdict": "not comparable"})
            continue
        base = a["median"]
        change = (b["median"] - base) / base if base else (0.0 if b["median"] == base else float("inf"))
        apart = b["min"] > a["max"] or b["max"] < a["min"]
        up, down = change > tolerance, change < -tolerance
        worse, better = (up if lower_better else down), (down if lower_better else up)
        enough = a["n"] >= 2 and b["n"] >= 2
        verdict = "within the spread"
        if (worse or better) and not enough:
            verdict = "one session a side: not a result"
        elif worse and apart:
            verdict = "worse"
        elif better and apart:
            verdict = "better"
        rows.append({"metric": name, "before": a, "after": b,
                     "change_pct": None if change == float("inf") else round(100 * change, 1), "verdict": verdict})
    return rows


def usable(report: dict) -> list[str]:
    """Why a session cannot stand for its variant; empty if it can."""
    why = []
    if not report.get("survived_hold"):
        why.append("the runtime did not survive the hold")
    if report.get("runtime", {}).get("scene", {}).get("held") is False:
        why.append("the scene changed during the hold (a pause or a menu)")
    return why


def sets_text(title: str, names: tuple, rows: list[dict], notes: list[str]) -> str:
    cell = lambda v: "" if v is None else f'{v["median"]} ({v["min"]} to {v["max"]}, n={v["n"]})'
    lines = [f"## {title}", "", f"| Figure | {names[0]} | {names[1]} | Change | Verdict |", "| --- | --- | --- | --- | --- |"]
    for r in rows:
        change = "" if r.get("change_pct") is None else format(r["change_pct"], "+.1f") + " %"
        lines.append(f'| {r["metric"]} | {cell(r["before"])} | {cell(r["after"])} | {change} | {r["verdict"]} |')
    lines += [""] + [f"- {note}" for note in notes] + [""]
    return "\n".join(lines)


def compare_set_command(args) -> int:
    load = lambda paths: [json.loads(Path(p).read_text(encoding="utf-8")) for p in paths]
    before, after = load(args.before), load(args.after)
    notes = []
    for side, reports in (("before", before), ("after", after)):
        for r in reports:
            for why in usable(r):
                notes.append(f'{side} "{r.get("label")}": {why}; it is still counted, drop it and rerun')
    rows = compare_sets(before, after)
    text = sets_text("Comparison", ("before", "after"), rows, notes)
    print(text)
    if args.json_out:
        Path(args.json_out).write_text(json.dumps({"rows": rows, "notes": notes}, indent=2), encoding="utf-8")
    if args.report:
        Path(args.report).write_text(text, encoding="utf-8")
    return 2 if args.fail_on_worse and any(r["verdict"] == "worse" for r in rows) else 0


def file_hash(path: Path) -> str:
    import hashlib
    return hashlib.sha256(path.read_bytes()).hexdigest()


def image_running(program: Path) -> bool:
    """Whether a process of this image name runs: the installed file is never replaced under one."""
    listed = subprocess.run(["tasklist", "/FO", "CSV", "/NH"], capture_output=True, text=True).stdout.lower()
    return f'"{program.name.lower()}"' in listed


def parse_variant(text: str) -> dict:
    """NAME[,KEY=VALUE...]: `exe=PATH` measures another build under the installed
    name, `ini=PATH` runs with that settings file in place of the one `--settings-file`
    names, `plan=PATH` launches from another plan (other launch arguments), `trace=MS`
    turns the long-frame trace on, anything else is an environment switch."""
    name, *pairs = text.split(",")
    variant = {"name": name, "set": [], "exe": None, "ini": None, "plan": None, "trace": None}
    for pair in pairs:
        key, _, value = pair.partition("=")
        if key == "exe":
            variant["exe"] = value
        elif key in ("ini", "plan"):
            variant[key] = value
        elif key == "trace":
            variant["trace"] = int(value)
        else:
            variant["set"].append(f"{key}={value}")
    return variant


def series_command(args) -> int:
    """Rounds of sessions over variants, in an order that alternates, then one
    report. The first variant is the one the others are compared with."""
    variants = [parse_variant(v) for v in args.variant]
    if len({v["name"] for v in variants}) != len(variants):
        print("variant names must differ")
        return 1
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    program = Path(json.loads(Path(args.plan).read_text(encoding="utf-8"))["localWarm"]["program"])
    swapping = any(v["exe"] for v in variants)
    backup = out / (program.name + ".installed")
    if swapping:
        if image_running(program):
            print(f"{program.name} is running: its file is not replaced")
            return 1
        if not backup.exists():
            shutil.copy2(program, backup)
    installed = file_hash(backup) if swapping else None
    # Settings the title reads from its file only: the file is swapped the same way.
    settings = Path(args.settings_file) if args.settings_file else None
    with_ini = any(v["ini"] for v in variants)
    if with_ini and not (settings and settings.is_file()):
        print("ini= needs --settings-file naming the settings file that is there now")
        return 1
    kept = out / "settings.installed"
    if with_ini:
        if image_running(program):
            print(f"{program.name} is running: its settings file is not replaced")
            return 1
        if not kept.exists():
            shutil.copy2(settings, kept)
    kept_hash = file_hash(kept) if with_ini else None
    runs = {v["name"]: [] for v in variants}
    log = []
    try:
        order = list(variants)
        for round_no in range(args.warm_up + args.rounds):
            scored = round_no >= args.warm_up
            for v in order:
                if swapping:
                    shutil.copy2(v["exe"] or backup, program)
                if with_ini:
                    shutil.copy2(v["ini"] or kept, settings)
                label = f'{v["name"]}-{"r" if scored else "warm"}{round_no - args.warm_up if scored else round_no}'
                one = argparse.Namespace(plan=v["plan"] or args.plan, out=str(out / label), label=label, hold=args.hold, settle=args.settle,
                                         every=args.every, startup_timeout=args.startup_timeout, set=v["set"],
                                         trace_long_frames=v["trace"], capture=False, ready_file=args.ready_file,
                                         ready_text=args.ready_text, quiet=True)
                code = session(one)
                report = json.loads((out / label / "session.json").read_text(encoding="utf-8"))
                why = usable(report)
                log.append({"session": label, "variant": v["name"], "scored": scored, "exit": code, "unusable": why})
                print(json.dumps(log[-1]), flush=True)
                if scored:
                    runs[v["name"]].append(report)
                time.sleep(args.pause)
            order.reverse()
    finally:
        failed = False
        if with_ini:
            shutil.copy2(kept, settings)
            if file_hash(settings) != kept_hash:
                print("the settings file was not restored: its backup is " + str(kept))
                failed = True
        if swapping:
            shutil.copy2(backup, program)
            if file_hash(program) != installed:
                print("the installed program was not restored: its backup is " + str(backup))
                failed = True
        if failed:
            return 1
    base = variants[0]["name"]
    result = {"tool": "orion-lab series 1", "variants": variants, "rounds": args.rounds, "hold_s": args.hold, "sessions": log,
              "figures": {name: {m[1]: spread([pick(r, m[0]) for r in reports]) for m in METRICS} for name, reports in runs.items()},
              "comparisons": {}}
    text = [f"# Series: {', '.join(v['name'] for v in variants)}", "",
            f"{args.rounds} scored rounds a variant after {args.warm_up} warm-up, {args.hold} s held each, order alternated.", ""]
    notes = [f'{row["session"]}: {"; ".join(row["unusable"])}' for row in log if row["scored"] and row["unusable"]]
    notes.append("a long-frame trace session is timed with the trace on: compare it only with its own kind")
    worse = False
    for v in variants[1:]:
        rows = compare_sets(runs[base], runs[v["name"]])
        result["comparisons"][v["name"]] = rows
        worse = worse or any(r["verdict"] == "worse" for r in rows)
        text.append(sets_text(f'{v["name"]} against {base}', (base, v["name"]), rows, notes))
    (out / "series.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
    (out / "report.md").write_text("\n".join(text), encoding="utf-8")
    print("\n".join(text))
    return 2 if args.fail_on_worse and worse else 0


def check_frame(pixels) -> list[str]:
    """Faults one frame shows by itself, in 8-bit RGB. Heuristics for triage:
    a flag is a reason to look, not a verdict."""
    import numpy as np

    rgb = pixels[..., :3].astype(np.float32)
    luma = rgb @ np.array([0.2126, 0.7152, 0.0722], dtype=np.float32)
    flags = []
    if luma.mean() < 2.0:
        flags.append("black frame")
    elif luma.std() < 1.0:
        flags.append("flat frame (one colour)")
    # The debug colours of a missing texture or an unbound target.
    magenta = (rgb[..., 0] > 240) & (rgb[..., 1] < 15) & (rgb[..., 2] > 240)
    if magenta.mean() > 0.02:
        flags.append(f"magenta over {100 * magenta.mean():.0f}% of the frame (missing texture?)")
    # Whole rows or columns of exactly one value where the rest has detail:
    # a torn or half-written target.
    if luma.std() >= 8.0:
        rows = (luma.std(axis=1) < 0.01).mean()
        cols = (luma.std(axis=0) < 0.01).mean()
        if max(rows, cols) > 0.2:
            flags.append(f"{100 * max(rows, cols):.0f}% of the lines are constant (torn or part-written frame?)")
    # Blocks of pure black inside a lit frame: geometry or tiles not drawn.
    if luma.mean() > 24:
        h, w = luma.shape
        bh, bw = max(h // 12, 1), max(w // 16, 1)
        blocks = luma[: bh * 12, : bw * 16].reshape(12, bh, 16, bw)
        dead = (blocks.max(axis=(1, 3)) < 1.0).mean()
        if dead > 0.08:
            flags.append(f"{100 * dead:.0f}% of the picture is pure black blocks")
    return flags


def flicker(means: list[float]) -> list[int]:
    """Indices of frames whose brightness jumps away from both neighbours and
    back: one bad frame between two good ones."""
    out = []
    for i in range(1, len(means) - 1):
        a, b, c = means[i - 1], means[i], means[i + 1]
        if abs(a - c) < 6 and abs(b - a) > 30 and abs(b - c) > 30:
            out.append(i)
    return out


def check_frames(folder: Path) -> dict:
    try:
        import numpy as np
        from PIL import Image
    except ImportError:
        return {"source": UNAVAILABLE, "why": "numpy and Pillow are needed to read frames"}
    files = sorted(folder.glob("*.png"), key=lambda p: [int(n) for n in re.findall(r"\d+", p.stem)] or [0])
    frames, means = [], []
    for path in files:
        try:
            with Image.open(path) as image:
                pixels = np.asarray(image.convert("RGB"))
        except (OSError, ValueError) as error:
            frames.append({"file": path.name, "flags": [f"unreadable: {error}"]})
            continue
        means.append(float(pixels.mean()))
        frames.append({"file": path.name, "size": list(pixels.shape[1::-1]), "flags": check_frame(pixels)})
    # The title shows black while it starts: black frames before the first
    # lit one are expected, a black frame after it is not.
    startup = 0
    while startup < len(frames) and frames[startup]["flags"] == ["black frame"]:
        startup += 1
    return {
        "source": "detected",
        "frames": len(frames),
        "black_at_startup": [f["file"] for f in frames[:startup]] if startup < len(frames) else [],
        "flagged": [f for f in (frames[startup:] if startup < len(frames) else frames) if f["flags"]],
        # Only meaningful for consecutive frames; the runtime's own captures
        # are powers of two apart, so this is for external sequences.
        "brightness_jumps": [frames[i]["file"] for i in flicker(means)] if len(means) == len(frames) else [],
        "note": "heuristics for triage; compare against a reference with scripts/visual_compare.py",
    }


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)
    sub.add_parser("hardware")
    s = sub.add_parser("session")
    s.add_argument("--plan", required=True)
    s.add_argument("--out", required=True, help="folder for this session's report")
    s.add_argument("--label", default="")
    s.add_argument("--hold", type=int, default=180, help="seconds the scene is held and measured")
    s.add_argument("--settle", type=int, default=15, help="seconds in the world before measuring")
    s.add_argument("--every", type=int, default=5, help="seconds between process samples")
    s.add_argument("--startup-timeout", type=int, default=900)
    s.add_argument("--set", action="append", metavar="NAME=VALUE", help="an environment switch for this session")
    s.add_argument("--trace-long-frames", type=int, metavar="MS",
                   help="have the runtime report every frame over MS with its detail; the session is then unscored")
    s.add_argument("--capture", action="store_true", help="save the runtime's frames; the session is then unscored")
    s.add_argument("--ready-file", help="a file in the runtime folder that must also say --ready-text")
    s.add_argument("--ready-text", default="")
    c = sub.add_parser("compare")
    c.add_argument("before")
    c.add_argument("after")
    c.add_argument("--json-out")
    cs = sub.add_parser("compare-sets", help="several sessions a side, with their spread")
    cs.add_argument("--before", nargs="+", required=True, metavar="SESSION.json")
    cs.add_argument("--after", nargs="+", required=True, metavar="SESSION.json")
    cs.add_argument("--json-out")
    cs.add_argument("--report", help="write the table as Markdown")
    cs.add_argument("--fail-on-worse", action="store_true", help="exit 2 if a figure is worse")
    se = sub.add_parser("series", help="rounds of sessions over variants, then one report")
    se.add_argument("--plan", required=True)
    se.add_argument("--out", required=True)
    se.add_argument("--variant", action="append", required=True, metavar="NAME[,KEY=VALUE...]",
                    help="exe=PATH measures another build, trace=MS turns the long-frame trace on, the rest are environment switches")
    se.add_argument("--rounds", type=int, default=3)
    se.add_argument("--warm-up", type=int, default=1, help="unscored rounds first")
    se.add_argument("--hold", type=int, default=120)
    se.add_argument("--settle", type=int, default=15)
    se.add_argument("--every", type=int, default=5)
    se.add_argument("--pause", type=int, default=20, help="seconds between sessions")
    se.add_argument("--startup-timeout", type=int, default=900)
    se.add_argument("--ready-file")
    se.add_argument("--ready-text", default="")
    se.add_argument("--fail-on-worse", action="store_true", help="exit 2 if a figure is worse than the first variant's")
    se.add_argument("--settings-file", help="the title's settings file, for variants with ini=PATH; put back and verified at the end")
    f = sub.add_parser("frames")
    f.add_argument("folder")
    args = parser.parse_args(argv)
    if args.command == "hardware":
        print(json.dumps(hardware(), indent=2, ensure_ascii=False))
        return 0
    if args.command == "session":
        return session(args)
    if args.command == "compare":
        return compare(args)
    if args.command == "compare-sets":
        return compare_set_command(args)
    if args.command == "series":
        return series_command(args)
    result = check_frames(Path(args.folder))
    print(json.dumps(result, indent=2))
    return 1 if result.get("flagged") or result.get("brightness_jumps") else 0


if __name__ == "__main__":
    sys.exit(main())
