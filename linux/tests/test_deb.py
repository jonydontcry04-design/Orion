"""Offline checks of the Debian package. All inputs are fixtures."""

import hashlib
import io
from pathlib import Path
import sys
import tarfile
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import deb  # noqa: E402
import package  # noqa: E402

COMMIT = "a" * 40
BUILD = COMMIT[:12] + "-20260101000000"


def members(blob):
    """Read the ar container the way dpkg does."""
    assert blob[:8] == b"!<arch>\n"
    found, at = {}, 8
    while at < len(blob):
        header = blob[at:at + 60]
        assert header[58:] == b"`\n"
        size = int(header[48:58])
        found[header[:16].decode().strip()] = blob[at + 60:at + 60 + size]
        at += 60 + size + size % 2
    return found


class DebTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory(prefix="Orion deb ")
        self.addCleanup(scratch.cleanup)
        base = Path(scratch.name)
        self.portable, self.output, self.native = base / "portable", base / "orion.deb", base / "launcher"
        for name in (*package.REQUIRED, "shader-replace/0123456789abcdef.pixel.dxil",
                     "data/save", "d3dcompiler_47.dll", "orion-launcher.exe"):
            file = self.portable / name
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(name.encode() + b"\r\n")
        marker = f"ORION-BUILD-ID:{BUILD};".encode()
        (self.portable / "orion.exe").write_bytes(marker)
        header = b"\x7fELF\x02\x01\x01".ljust(16, b"\0") + b"\x03\x00\x3e\x00"
        self.native.write_bytes(header.ljust(64, b"\0") + marker + f"\0ORION-SOURCE:{COMMIT}:1.2.3;".encode())

    def build(self, version="1.2.3"):
        digest = hashlib.sha256(self.native.read_bytes()).hexdigest()
        deb.package(self.portable, self.output, self.native, digest, COMMIT, version, BUILD)
        found = members(self.output.read_bytes())
        self.assertEqual(list(found), ["debian-binary", "control.tar.gz", "data.tar.gz"])
        self.assertEqual(found["debian-binary"], b"2.0\n")
        return [tarfile.open(fileobj=io.BytesIO(found[name])) for name in ("control.tar.gz", "data.tar.gz")]

    def test_the_engine_is_apart_from_the_launcher_and_nothing_personal_ships(self):
        control, data = self.build()
        files = {item.name: item for item in data if item.isfile()}
        engine = {name.removeprefix("./usr/lib/orion/engine/") for name in files if "/engine/" in name}
        self.assertEqual(engine, {*package.REQUIRED, "shader-replace/0123456789abcdef.pixel.dxil"})
        self.assertEqual(files["./usr/lib/orion/orion-launcher"].mode, 0o755)
        self.assertEqual(files["./usr/lib/orion/engine/linux/run.sh"].mode, 0o755)
        self.assertNotIn(b"\r", data.extractfile("./usr/lib/orion/engine/linux/run.sh").read())
        self.assertEqual(data.getmember("./usr/bin/orion-launcher").linkname, "../lib/orion/orion-launcher")
        for item in data:
            self.assertEqual((item.uid, item.gid, item.mtime), (0, 0, 0))
            self.assertTrue(item.name.startswith("./") or item.name == ".", item.name)
        names = data.getnames()
        for item in data:
            parent = item.name.rpartition("/")[0]
            self.assertTrue(parent in ("", ".") or names.index(parent) < names.index(item.name), item.name)
        text = control.extractfile("./control").read().decode()
        self.assertIn("\nVersion: 1.2.3\n", text)
        self.assertTrue(text.endswith("\n"))
        for line in control.extractfile("./md5sums").read().decode().splitlines():
            digest, name = line.split("  ", 1)
            self.assertEqual(hashlib.md5(data.extractfile("./" + name).read()).hexdigest(), digest)

    def test_the_same_input_gives_the_same_bytes(self):
        self.build()
        first = self.output.read_bytes()
        self.build()
        self.assertEqual(self.output.read_bytes(), first)

    def test_a_mismatched_engine_or_version_keeps_the_previous_package(self):
        self.output.write_bytes(b"previous")
        with self.assertRaises(ValueError):
            self.build(version="1.2.4")
        (self.portable / "orion.exe").write_bytes(b"stale")
        with self.assertRaises(ValueError):
            self.build()
        self.assertEqual(self.output.read_bytes(), b"previous")


if __name__ == "__main__":
    unittest.main()
