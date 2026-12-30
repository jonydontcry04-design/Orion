# Shader preparation and cache reuse

Treat three caches separately.

| Layer | What can change it | Evidence |
| --- | --- | --- |
| CPU translation | [Translation key](../../crates/larp-gpu/src/shader_cache.rs), hashed source including shader_cache.rs itself, settings and program rules | Prepared shader hits and misses, program keys and DXIL digests |
| Driver pipeline blobs | [Pipeline description and compiled code](../../crates/larp-gpu/src/pipeline/blobs.rs), adapter and driver compatibility | Successful loads, cache refusals and fresh creations |
| Startup manifest | [Manifest identity](../../crates/larp-gpu/src/pipeline/manifest.rs), including executable hash, settings, replacements and adapter bucket | Manifest load, skipped entries and startup timings on a repeat start |

A binary rebuild can change the manifest while preserving driver blobs. The first start of a new executable then adopts the names of the manifest the previous executable wrote for the same configuration, or of the manifest used last where there is no record: pipelines whose blob is on disk under an adopted name are passed over at the start and described afterwards on one idle-priority thread, which moves them into the new manifest. An adopted name never reaches a draw, which always describes its pipeline afresh. `LARP_WARM_ADOPT=0` restores the previous behaviour, where the title is held until every listed pipeline has been described again. On AMD cards under Windows a driver blob is a reference to the driver's own cache. A start whose record of that cache's files no longer matches loads every pipeline at the menu, so that the driver compiles the missing ones there (`crates/larp-gpu/src/drivercheck.rs`, `LARP_DRIVER_SHADERS_CHECK=0` to skip it). Never promise zero recompilation from the list of touched directories. Keep compatible data. Do not clear the player's cache to simulate a cold start.

## Changing one shader

A bug in one shader is fixed in that shader. The cost for players is small, so it is no reason to postpone the fix.

- A file in `shaders/replace/` changes only the program it names. Everything else stays as it was.
- A change in `crates/larp-shader` needs the translation table regenerated with `shader-manifest` before a release. With a current table, players rebuild only the programs whose output changed.
- Report how many programs change for each vendor. A change that alters most of them means a long preparation for every player and needs the maintainer's approval first.

## Before requesting a human playtest

Use the deployed package and the same adapter, working directory, shader replacements, configuration and cache path as the launcher's [child process](../../launcher/src-tauri/src/process.rs). Use the normal launcher save and cache for local handoff. Check disk space and ensure the player is idle.

```powershell
.\orion.exe prepare-shaders "<game folder>" --prepare-mode full
```

The CLI defaults to translation only. Full requests driver pipelines for eligible shaders. Balanced uses compute and previously drawn graphics shaders. Capture both output streams. Check exit code, shader and pipeline counts, skips and any reported failures. A successful command with zero containers or zero pipelines cannot prove preparation.

Use the command map in AGENTS.md. Pass the ZIP to stage-playtest.ps1 and a private report path to -JsonOut. One local start must show frame progress, stable startup drain, 0 being made, pending_writes=0, clean exit and no remaining preparation load.

## Release evidence

Pass the package directory, expected -Profile and evidence JSON to release-check.ps1. Follow [release collection](../visual-regression.md) for the tracked collector and resume commands. Bind Full preparation, a prime and a distinct warm restart to the exact executables, shader replacements, settings, adapter and cache. Require zero shader misses and refused replacements. Eager mode needs a current manifest hit and positive manifest_skipped. Lazy mode needs a positive count of accepted disk loads. Combined queued and disk counts cannot prove reuse.

Verify a real embedded output-key hit and a forced source fallback in both Full and Play. Confirm signature, settings, source and host eligibility including on 8 GB devices. Table presence alone cannot establish reuse. Keep evidence private.
