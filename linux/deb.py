#!/usr/bin/env python3
"""Build a Debian package from a staged Orion Windows portable release.

The system keeps /usr/lib/orion read-only and the engine downloads components
beside itself, so the launcher runs it from a copy in the player's data folder.
"""

import argparse
import gzip
import hashlib
import io
from pathlib import Path
import tarfile
import tempfile

from package import LAUNCHER, check_identity, checked, native_digest, payload

ROOT = Path(__file__).resolve().parents[1]
ICON = ROOT / "launcher/src-tauri/icons/icon.png"
HOME = "usr/lib/orion"
# What linux/README.md asks for. The runner and the graphics driver belong to
# the player. WebKitGTK 4.1 starts with Ubuntu 22.04 and Debian 12.
DEPENDS = ("libc6 (>= 2.35), libgtk-3-0t64 | libgtk-3-0, libwebkit2gtk-4.1-0, bash, coreutils, "
           "grep, curl, cabextract, xdg-utils")
DESKTOP = """[Desktop Entry]
Type=Application
Name=Orion
Comment=Launcher for a copy of the title you supply
Comment[es]=Launcher para una copia del título que tú aportas
Exec=/usr/bin/orion-launcher
Icon=orion-launcher
Terminal=false
Categories=Game;
"""


def control(version: str, size: int) -> str:
    return f"""Package: orion-launcher
Version: {version}
Section: contrib/games
Priority: optional
Architecture: amd64
Maintainer: Orion <orion@localhost>
Installed-Size: {-(-size // 1024)}
Depends: {DEPENDS}
Suggests: vulkan-tools
Description: Launcher and Windows engine for a copy of the title you supply
 Experimental. The engine is a Windows program and needs Proton or Wine, which
 this package does not include. It contains no game files.
"""


def tar_gz(entries: dict[str, tuple[int, bytes | str]]) -> bytes:
    """Regular files as (mode, bytes) and links as (0, target), owned by root."""
    raw = io.BytesIO()
    with gzip.GzipFile(filename="", mode="wb", fileobj=raw, mtime=0) as compressed:
        with tarfile.open(fileobj=compressed, mode="w", format=tarfile.GNU_FORMAT) as archive:
            parents = {str(p) for name in entries for p in Path(name).parents if str(p) != "."}
            for name in ["", *sorted(p.replace("\\", "/") for p in parents)]:
                item = tarfile.TarInfo(f"./{name}" if name else "./")
                item.type, item.mode, item.uname, item.gname = tarfile.DIRTYPE, 0o755, "root", "root"
                archive.addfile(item)
            for name, (mode, content) in entries.items():
                item = tarfile.TarInfo(f"./{name}")
                item.mode, item.uname, item.gname = mode or 0o777, "root", "root"
                if isinstance(content, str):
                    item.type, item.linkname = tarfile.SYMTYPE, content
                    archive.addfile(item)
                else:
                    item.size = len(content)
                    archive.addfile(item, io.BytesIO(content))
    return raw.getvalue()


def ar(members: dict[str, bytes]) -> bytes:
    out = bytearray(b"!<arch>\n")
    for name, blob in members.items():
        out += f"{name:<16}{0:<12}{0:<6}{0:<6}{'100644':<8}{len(blob):<10}`\n".encode("ascii")
        out += blob + b"\n" * (len(blob) % 2)
    return bytes(out)


def package(root: Path, output: Path, native: Path, sha256: str,
            commit: str, version: str, build_id: str) -> None:
    launcher = checked(native).read_bytes()
    native_digest(launcher, sha256, commit, version, build_id)
    if root.resolve() in output.resolve().parents:
        raise ValueError("Choose a package path outside the portable directory")
    entries: dict[str, tuple[int, bytes | str]] = {f"{HOME}/{LAUNCHER}": (0o755, launcher)}
    for name, path in payload(root).items():
        blob = path.read_bytes()
        if name == "orion.exe":
            check_identity(blob, build_id)
        script = name.endswith(".sh")
        entries[f"{HOME}/engine/{name}"] = (
            0o755 if script else 0o644, blob.replace(b"\r\n", b"\n") if script else blob)
    entries["usr/share/applications/orion-launcher.desktop"] = (0o644, DESKTOP.encode())
    entries["usr/share/icons/hicolor/512x512/apps/orion-launcher.png"] = (0o644, checked(ICON).read_bytes())
    entries["usr/share/doc/orion-launcher/copyright"] = (0o644, checked(root / "LICENSE").read_bytes())
    files = {name: blob for name, (_, blob) in entries.items() if isinstance(blob, bytes)}
    entries[f"usr/bin/{LAUNCHER}"] = (0, f"../lib/orion/{LAUNCHER}")
    sums = "".join(f"{hashlib.md5(blob, usedforsecurity=False).hexdigest()}  {name}\n"
                   for name, blob in files.items())
    blob = ar({
        "debian-binary": b"2.0\n",
        "control.tar.gz": tar_gz({
            "control": (0o644, control(version, sum(map(len, files.values()))).encode()),
            "md5sums": (0o644, sums.encode()),
        }),
        "data.tar.gz": tar_gz(entries),
    })
    with tempfile.NamedTemporaryFile(dir=output.parent, delete=False) as staging:
        staging.write(blob)
    temp = Path(staging.name)
    try:
        temp.chmod(0o644)
        temp.replace(output)
    finally:
        temp.unlink(missing_ok=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("portable", type=Path, help="extracted orion-win64.zip directory")
    parser.add_argument("output", type=Path, help="destination .deb file")
    parser.add_argument("--native", type=Path, required=True, help="Tauri launcher from the matching Linux build")
    for name in ("sha256", "commit", "version", "build-id"):
        parser.add_argument(f"--{name}", required=True)
    args = parser.parse_args()
    try:
        package(args.portable, args.output, args.native, args.sha256, args.commit, args.version, args.build_id)
    except (OSError, ValueError) as error:
        parser.error(str(error))
