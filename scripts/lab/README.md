# Orion lab

Repeatable measurements of the runtime on one PC. Python 3 on Windows; the frame checks also need numpy and Pillow.

```powershell
py -3 scripts\lab\orion_lab.py hardware
```

```powershell
py -3 scripts\lab\orion_lab.py session --plan plan.json --out runs\a --label "before" --hold 180
```

```powershell
py -3 scripts\lab\orion_lab.py compare runs\a\session.json runs\b\session.json
```

```powershell
py -3 scripts\lab\orion_lab.py frames runs\c\frames
```

```powershell
py -3 scripts\lab\orion_lab.py series --plan plan.json --out runs\s1 --rounds 3 --variant "before,exe=builds\old.exe" --variant "after,exe=builds\new.exe" --fail-on-worse
```

```powershell
py -3 scripts\lab\orion_lab.py compare-sets --before runs\a1\session.json runs\a2\session.json --after runs\b1\session.json runs\b2\session.json --report compare.md
```

`plan.json` is what `orion-launcher.exe --playtest-plan <settings folder>` prints: the same program, arguments and environment the launcher's Play uses.

## What each part does

| Command | Measures | Source |
| --- | --- | --- |
| `hardware` | Processor, cores, RAM and commit, memory modules and their configured speed, graphics cards and drivers, video memory in use, drives, every display's current mode, largest listed mode and highest listed refresh rate | Windows (CIM and the display API) |
| `session` | Startup phases, frame-interval percentiles, errors and panics, card memory pools | The runtime's own log |
| `session` | Working set, private memory, processor share, GPU engine share, dedicated and shared video memory, threads, handles | Windows performance counters, every `--every` seconds |
| `session` | Memory growth per minute | Derived (least squares over the samples) |
| `session` | Mean per frame of the layer's preparing, presenting and waits (GPU, list translation, frame pacing, descriptors, residency) | The runtime's own log |
| `session` | Refreshes that passed against presents made: frames shown again, presents with no refresh of their own | DXGI frame statistics, through the runtime's log |
| `session` | Whether the scene stayed the one measured (a pause or a menu shows as a window with few draws) | The runtime's own log |
| `session --trace-long-frames MS` | Every frame over MS: threads on a processor, the title's waits and who ended them, the order of waits in the frame, processors by owner | The runtime's own log |
| `compare` | Before and after, with a tolerance per figure | Two session reports |
| `compare-sets` | Several sessions a side: median and range per figure; worse or better only when the medians differ past the tolerance and the ranges do not overlap | Session reports |
| `series` | Rounds of sessions over variants in alternating order, a warm-up round first, then `series.json` and `report.md` against the first variant | Runs `session` |
| `frames` | Black, flat, magenta, part-written and holed frames; one-frame brightness jumps in a sequence | PNG files |

Every figure carries `detected`, `derived` or `unavailable`. Nothing is estimated in place of a measurement.

## What it does not do

- GPU temperature, clocks and power limits. They need each vendor's own interface (ADLX, NVAPI, IGCL).
- HDR and variable refresh. The launcher's display checks read HDR through DXGI. Windows exposes the user's variable-refresh switch, not what the monitor and cable negotiated.
- Input latency. That needs an external sensor or a vendor overlay.
- Per-frame times. The runtime logs percentiles per window of about five seconds, so whole-run percentiles are means of windows and are named so. The 1 % low is an approximation from them.
- Comparing pictures. Use `scripts/visual_compare.py` with a reference, a control and a candidate capture of the same scene.

## Series

A variant is `NAME[,KEY=VALUE...]`. `exe=PATH` measures another build: the tool copies it over the plan's program for that session and puts the installed file back at the end, checking its hash; it refuses to start while a process of that name runs. `trace=MS` turns the long-frame trace on. Any other pair is an environment switch.

- Instrumentation on against off: `--variant off --variant "on,trace=40"`. The trace changes what is timed, so read that pair as the trace's cost and nothing else.
- Two builds: give both an `exe=`. Pipeline reuse is keyed by the program's file name, which is why builds are measured under the installed name.
- `--fail-on-worse` exits 2 when a figure is worse than the first variant's: the regression check.
- A session that did not survive, or whose scene changed, is named in the report and still counted. Rerun the series without it.

## Rules

- A session with `--capture` is unscored. Take timings and pictures in separate sessions.
- A session holds one still scene. It says nothing about driving, combat or a city crossing.
- One session per side is not a result. Repeat, alternate the order and report the spread.
- An environment switch whose name starts with `LARP_` can change the pipeline manifest's identity, so the first session after changing one includes a one-time background pass. Discard it or run it twice.
- Nobody touches the window during a session. Input changes the scene and can change saved settings.
- The tool samples and closes only the process it started.

## Tests

```powershell
py -3 scripts\lab\test_orion_lab.py
```
