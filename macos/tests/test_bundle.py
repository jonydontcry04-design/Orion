"""Offline checks of the application bundle. They run on any system."""

from pathlib import Path
import plistlib
import struct
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import bundle  # noqa: E402
import package  # noqa: E402

COMMIT = "a" * 40
BUILD = COMMIT[:12] + "-20260101000000"
MARKER = f"ORION-BUILD-ID:{BUILD};".encode()


def macho(cpu=bundle.CPUS["arm64"], kind=2, magic=0xFEEDFACF, version="1.2.3"):
    header = struct.pack("<IIII", magic, cpu, 0, kind).ljust(32, b"\0")
    return header + MARKER + f"\0ORION-SOURCE:{COMMIT}:{version};".encode()


class BundleTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory(prefix="Orion app ")
        self.addCleanup(scratch.cleanup)
        self.base = Path(scratch.name)
        self.app, self.native = self.base / "Orion.app", self.base / "native"
        self.native.write_bytes(macho())

    def build(self, arch="arm64", portable=None):
        bundle.bundle(self.app, self.native, arch, COMMIT, "1.2.3", BUILD, portable)

    def portable(self):
        root = self.base / "portable"
        for name in (*package.REQUIRED, "shader-replace/0123456789abcdef.pixel.dxil", "data/save",
                     "d3dcompiler_47.dll"):
            file = root / name
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(name.encode())
        (root / "orion.exe").write_bytes(MARKER)
        return root

    def test_a_launcher_without_an_engine_carries_none(self):
        self.build()
        info = plistlib.loads((self.app / "Contents/Info.plist").read_bytes())
        self.assertEqual((info["CFBundleShortVersionString"], info["CFBundleIdentifier"]),
                         ("1.2.3", "app.orion.launcher"))
        self.assertEqual((self.app / "Contents/MacOS" / info["CFBundleExecutable"]).read_bytes(), macho())
        self.assertFalse((self.app / "Contents/Resources/engine").exists())
        self.assertTrue((self.app / "Contents/Resources/LICENSE").stat().st_size)

    def test_the_icon_holds_every_size_it_names(self):
        self.build()
        icon = (self.app / "Contents/Resources/Orion.icns").read_bytes()
        self.assertEqual((icon[:4], struct.unpack_from(">I", icon, 4)[0]), (b"icns", len(icon)))
        sizes, at = {}, 8
        while at < len(icon):
            length = struct.unpack_from(">I", icon, at + 4)[0]
            self.assertEqual(icon[at + 8:at + 16], b"\x89PNG\r\n\x1a\n")
            sizes[icon[at:at + 4]] = struct.unpack_from(">I", icon, at + 24)[0]
            at += length
        self.assertEqual(sizes, {b"ic11": 32, b"ic12": 64, b"ic07": 128, b"ic13": 256, b"ic08": 256,
                                 b"ic14": 512, b"ic09": 512})

    def test_the_engine_ships_without_scripts_saves_or_the_compiler(self):
        self.build(portable=self.portable())
        engine = self.app / "Contents/Resources/engine"
        files = {p.relative_to(engine).as_posix() for p in engine.rglob("*") if p.is_file()}
        self.assertEqual(files, {name for name in package.REQUIRED if not name.startswith("linux/")}
                         | {"shader-replace/0123456789abcdef.pixel.dxil"})

    def test_wrong_programs_leave_nothing_behind(self):
        for blob in (macho(cpu=bundle.CPUS["x64"]), macho(kind=6), macho(magic=0xBEBAFECA),
                     macho(version="1.2.4"), macho().replace(MARKER, b""), b"short"):
            self.native.write_bytes(blob)
            with self.assertRaises(ValueError):
                self.build()
            self.assertFalse(self.app.exists())
        self.native.write_bytes(macho())
        root = self.portable()
        (root / "orion.exe").write_bytes(b"stale")
        with self.assertRaises(ValueError):
            self.build(portable=root)
        self.assertFalse(self.app.exists())

    def test_an_application_in_place_is_not_replaced(self):
        self.app.mkdir()
        with self.assertRaises(ValueError):
            self.build()


if __name__ == "__main__":
    unittest.main()
