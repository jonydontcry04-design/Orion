#!/usr/bin/env python3
"""Put the native launcher, and optionally the Windows engine, in Orion.app."""

import argparse
from pathlib import Path
import plistlib
import re
import shutil
import struct
import sys

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "linux"))
from package import SOURCE, check_identity, checked, payload  # noqa: E402

ICONS = ROOT / "launcher/src-tauri/icons"
# Mach-O CPU types.
CPUS = {"arm64": 0x0100000C, "x64": 0x01000007}
# The interface uses popovers, which WebKit has since Safari 17.
MINIMUM = "14.0"


def check_native(blob: bytes, arch: str, commit: str, version: str, build_id: str) -> None:
    if not re.fullmatch("[a-f0-9]{40}", commit) or not re.fullmatch(commit[:12] + "-[0-9]{14}", build_id):
        raise ValueError("Invalid build ID for the selected commit")
    # 64-bit little-endian magic, the processor, its subtype and MH_EXECUTE.
    if len(blob) < 32 or struct.unpack_from("<IIII", blob)[::3] != (0xFEEDFACF, 2):
        raise ValueError("Expected a 64-bit macOS executable for one architecture")
    if struct.unpack_from("<I", blob, 4)[0] != CPUS[arch]:
        raise ValueError(f"The launcher was not built for {arch}")
    check_identity(blob, build_id)
    if set(SOURCE.findall(blob)) != {f"{commit}:{version}".encode("ascii")}:
        raise ValueError("Launcher source commit or version mismatch")


def pngs(ico: bytes) -> dict[int, bytes]:
    """The PNG pictures of a Windows icon by width."""
    found = {}
    for index in range(struct.unpack_from("<H", ico, 4)[0]):
        size, start = struct.unpack_from("<II", ico, 6 + 16 * index + 8)
        picture = ico[start:start + size]
        if picture[:8] == b"\x89PNG\r\n\x1a\n":
            found[struct.unpack_from(">I", picture, 16)[0]] = picture
    return found


def icns(pictures: dict[int, bytes]) -> bytes:
    # The second name of a size is the one for Retina displays.
    names = ((b"ic11", 32), (b"ic12", 64), (b"ic07", 128), (b"ic13", 256), (b"ic08", 256),
             (b"ic14", 512), (b"ic09", 512))
    body = b"".join(name + struct.pack(">I", len(pictures[size]) + 8) + pictures[size]
                    for name, size in names if size in pictures)
    if not body:
        raise ValueError("No usable icon")
    return b"icns" + struct.pack(">I", len(body) + 8) + body


def bundle(output: Path, native: Path, arch: str, commit: str, version: str, build_id: str,
           portable: Path | None = None) -> None:
    if output.suffix != ".app":
        raise ValueError("The output must end in .app")
    if output.exists():
        raise ValueError(f"Refusing to replace {output}")
    blob = checked(native).read_bytes()
    check_native(blob, arch, commit, version, build_id)
    engine = {}
    if portable:
        engine = {name: path for name, path in payload(portable).items() if not name.startswith("linux/")}
        check_identity(engine["orion.exe"].read_bytes(), build_id)
    pictures = pngs(checked(ICONS / "icon.ico").read_bytes())
    pictures[512] = checked(ICONS / "icon.png").read_bytes()
    contents = output / "Contents"
    try:
        for folder in ("MacOS", "Resources"):
            (contents / folder).mkdir(parents=True)
        launcher = contents / "MacOS/orion-launcher"
        launcher.write_bytes(blob)
        launcher.chmod(0o755)
        (contents / "PkgInfo").write_bytes(b"APPL????")
        (contents / "Resources/Orion.icns").write_bytes(icns(pictures))
        for name, source in (("LICENSE", "LICENSE"), ("THIRD-PARTY-NOTICES.txt", "THIRD-PARTY-NOTICES.txt"),
                             ("Archivo-OFL.txt", "crates/larp-overlay/assets/OFL.txt")):
            shutil.copyfile(checked(ROOT / source), contents / "Resources" / name)
        for name, source in engine.items():
            target = contents / "Resources/engine" / name
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, target)
        with (contents / "Info.plist").open("wb") as stream:
            plistlib.dump({
                "CFBundleDevelopmentRegion": "es",
                "CFBundleDisplayName": "Orion",
                "CFBundleExecutable": "orion-launcher",
                "CFBundleIconFile": "Orion.icns",
                "CFBundleIdentifier": "app.orion.launcher",
                "CFBundleInfoDictionaryVersion": "6.0",
                "CFBundleName": "Orion",
                "CFBundlePackageType": "APPL",
                "CFBundleShortVersionString": version,
                "CFBundleVersion": version,
                "LSApplicationCategoryType": "public.app-category.games",
                "LSMinimumSystemVersion": MINIMUM,
                "NSHighResolutionCapable": True,
            }, stream)
    except BaseException:
        shutil.rmtree(output, ignore_errors=True)
        raise


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="new Orion.app")
    parser.add_argument("--portable", type=Path, help="extracted orion-win64.zip of the same build, to include the engine")
    parser.add_argument("--native", type=Path, required=True)
    parser.add_argument("--arch", choices=CPUS, required=True)
    for option in ("commit", "version", "build-id"):
        parser.add_argument(f"--{option}", required=True)
    args = parser.parse_args()
    try:
        bundle(args.output, args.native, args.arch, args.commit, args.version, args.build_id, args.portable)
    except (OSError, ValueError) as error:
        parser.error(str(error))
