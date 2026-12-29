# Orion on macOS (experimental, never run)

**No one has run Orion on a Mac yet.** This folder and the macOS launcher were written on Windows, where the code was only type-checked for both kinds of Mac. Read each line below as what the code is meant to do, not as something seen working.

| Part | State |
| --- | --- |
| Launcher for Apple silicon and Intel | Written and type-checked. Never linked, opened or used. |
| Processor and RAM gauges | Written and type-checked. The card's use and memory show as not read, because macOS has no public way to read them for another program. |
| Application and disk image | The bundle layout has tests that pass. `codesign` and `hdiutil` have never run on it. |
| Playing with CrossOver or Wine | **Not verified, and probably does not work with this engine as it is.** |

## Can the game run on a Mac?

The engine (`orion.exe`) is a Windows program for x86-64 with AVX2 and Direct3D 12, with mesh shaders and enhanced barriers. A Mac has to translate both halves:

- **Processor.** [Rosetta translates AVX2](https://developer.apple.com/documentation/apple-silicon/about-the-rosetta-translation-environment) on Apple silicon. The launcher asks for macOS 15 or newer because of it. Apple keeps Rosetta as a general tool [through macOS 27](https://developer.apple.com/news/?id=w5ngl9k2), so this path has an end date.
- **Graphics.** Direct3D 12 needs D3DMetal, which is Apple's and comes with the [Game Porting Toolkit](https://developer.apple.com/games/game-porting-toolkit/) and inside CrossOver. It only exists for Apple silicon.

The best evidence is [vodka-macos](https://github.com/mathiash98/vodka-macos) (GPL-3.0), a sibling of Orion that reports playing the title on Apple silicon. It needs hardware ray tracing (M3 or newer) and D3DMetal 4.0 beta 3 or newer. **It also changes the engine for the Mac, and Orion has none of those changes.** The launcher takes its version limits and runner variables from that project.

| Mac | Result |
| --- | --- |
| Intel | Cannot play. The launcher says so and manages settings and saves only. |
| Apple silicon, macOS 14 | Cannot play. The launcher says so. |
| Apple silicon, macOS 15 or newer | The launcher lets you try with your own runner and warns that it may not start. |

## What you bring

Orion does not download or include any part of Apple's toolkit, CrossOver or Wine. Their licences belong between you and their makers.

1. Your own files of the title.
2. One runner:
   - **CrossOver**, with a bottle that has D3DMetal turned on in the bottle's own settings. Type the bottle's name in the launcher. Orion starts it through CrossOver's own command, which keeps its licence check.
   - **Wine** with D3DMetal in its `lib/external` folder. Orion uses a prefix of its own unless you choose another. A Wine from inside CrossOver is refused here: choose CrossOver instead.
3. The Windows engine, if your package has none. A test build carries only the launcher. Extract `orion-win64.zip` of the same version into `~/Library/Application Support/Orion/engine`.
4. The Microsoft shader compiler. **System → Install shader compiler…** downloads it from Microsoft after you accept, and checks both hashes.

**Check setup** never shows a plain success on macOS. The most it says is that the files are there and the game may not start.

## Install

Compare the SHA-256 of the disk image with the one published beside it before opening it:

```bash
shasum -a 256 Orion-macos-arm64.dmg
```

Use `arm64` for Apple silicon and `x64` for Intel. Open the image and drag Orion to Applications.

**The application is not signed by an identified developer and Apple has not notarized it.** It carries an ad hoc signature, which seals the files and says nothing about who made them. macOS will refuse to open it at first. That warning is correct. If the hash matches and you trust where the file came from, Apple explains [how to open one application](https://support.apple.com/guide/mac-help/open-a-mac-app-from-an-unknown-developer-mh40616/mac) from **System Settings → Privacy & Security**. Do not turn Gatekeeper off, and do not run commands from other sites that strip its marks from files.

Updates are by hand: download the new image and replace the application.

## Where things are

| What | Folder |
| --- | --- |
| Settings, logs, saves and the engine | `~/Library/Application Support/Orion` |
| Shader cache | `~/Library/Caches/Orion` |
| Wine prefix | `~/Library/Application Support/Orion/wine` |

Removing the application leaves these folders. Shortcuts, driver profiles, the connection check and the changes to Windows are hidden on macOS.

## Build

On a Mac, from a clean checkout, with the pinned Rust toolchain and its `aarch64-apple-darwin` or `x86_64-apple-darwin` target, the Xcode command line tools, Node 24, pnpm 11.21.0 and Python 3.10 or newer:

```bash
bash macos/build-native.sh arm64
bash macos/build-native.sh arm64 /path/to/extracted/orion-win64
```

The second form puts the Windows engine of the same build inside the application. Set `ORION_BUILD_ID` to that build's ID first. The script prints the image's path and SHA-256.

`python3 -B -m unittest discover -s macos/tests` checks the bundle on any system. The macOS workflow builds, tests and starts the launcher on both kinds of Mac without the engine or the game. It has not run yet.

## Reporting

Include the chip, the macOS version, the runner and its version, and the launcher log. Review personal paths before sharing.
