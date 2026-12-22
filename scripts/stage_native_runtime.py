"""Stage pinned native runtime files and notices into an application directory.

Usage: python scripts/stage_native_runtime.py APP_DIR [--vc-redist-dir DIR]
VC redist files must come from a licensed Visual Studio installation.
The default is the pinned VS 2019 x64 CRT directory. Set IRIS_VC_REDIST_DIR
to use an equivalent local copy. No Python packages are required.
"""
import argparse
import hashlib
import os
from pathlib import Path
import shutil
import struct
import tempfile

ROOT = Path(__file__).resolve().parents[1]
RUNTIME = ROOT / "artifacts/iris-model-runtime"
RUNTIME_HASHES = {
    "onnxruntime.dll": "062c3fdac56d35bf0505c4404d853074dfbe82b2ac69e72570aaa85543204a05",
    "onnxruntime_providers_shared.dll": "2c294c518a5bb35979cdcda6c8848f3e0d3b61b0a590bbff50101a01a85ed046",
    "gigaam_v3.onnx": "919c3bc8a434b6e733e5fe5dcd247974d0a7b1f2bc5b6995b6ad55f7225e014d",
    "silero-vad/6.2.1/silero_vad.onnx": "1a153a22f4509e292a94e67d6f9b85e8deb25b4988682b7e174c65279d8788e3",
}
VC_HASHES = {
    "vcruntime140.dll": "270ba17bf89cc2eb6e6ce536eb78e4614ab5499f653ab7e07fe9e3d33bf3b6e3",
    "vcruntime140_1.dll": "f3754fc6ec87bcf84e05f3287b5de7bd305a30a0e1db7d478cb6353600682784",
    "msvcp140.dll": "75872c426555ac8af55b5a7f6d4aea8831af74353b22612850a2bfc40e3b67e1",
    "msvcp140_1.dll": "9d6a0264a41ef8b3e758cfcced8ab3270c76211b75af6981c991b50cb00f2a85",
}
VC_DEFAULT = Path("C:/Program Files (x86)/Microsoft Visual Studio/2019/BuildTools/VC/Redist/MSVC/14.29.30133/x64/Microsoft.VC142.CRT")
FONT_HASH = "9124d9e88ac6c11d761f35241713a51d68e2c4ebedce0edaca834717a00959ec"
SYSTEM_DLLS = {
    "kernel32.dll", "advapi32.dll", "dbghelp.dll", "setupapi.dll", "dxgi.dll",
    "ntdll.dll", "user32.dll", "ole32.dll", "oleaut32.dll", "bcrypt.dll",
}


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


class PE:
    """Read x64 PE import and export tables without loading the binary."""

    def __init__(self, path):
        self.data = path.read_bytes()
        self.path = path
        if self.data[:2] != b"MZ":
            raise ValueError(f"Not a PE file: {path}")
        pe = self.u32(0x3c)
        if self.data[pe:pe + 4] != b"PE\0\0" or self.u16(pe + 4) != 0x8664:
            raise ValueError(f"Expected x64 PE: {path}")
        count, optional_size = self.u16(pe + 6), self.u16(pe + 20)
        opt = pe + 24
        if self.u16(opt) != 0x20b or optional_size < 112 + 16 * 8:
            raise ValueError(f"Expected PE32+: {path}")
        self.dirs = [struct.unpack_from("<II", self.data, opt + 112 + 8 * i) for i in range(16)]
        self.sections = []
        for i in range(count):
            pos = opt + optional_size + 40 * i
            virtual_size, rva, raw_size, raw = struct.unpack_from("<IIII", self.data, pos + 8)
            self.sections.append((rva, max(virtual_size, raw_size), raw, raw_size))

    def u16(self, pos):
        return struct.unpack_from("<H", self.data, pos)[0]

    def u32(self, pos):
        return struct.unpack_from("<I", self.data, pos)[0]

    def offset(self, rva):
        for start, size, raw, raw_size in self.sections:
            if start <= rva < start + size and rva - start < raw_size:
                return raw + rva - start
        raise ValueError(f"Invalid PE RVA {rva:x} in {self.path}")

    def string(self, rva):
        pos = self.offset(rva)
        end = self.data.index(b"\0", pos)
        return self.data[pos:end].decode("ascii")

    def imports(self):
        rva, size = self.dirs[1]
        if not rva:
            return {}
        result = {}
        start = self.offset(rva)
        for pos in range(start, start + size, 20):
            original, stamp, chain, name, first = struct.unpack_from("<IIIII", self.data, pos)
            if not any((original, stamp, chain, name, first)):
                break
            dll = self.string(name).lower()
            thunk = self.offset(original or first)
            symbols = []
            while True:
                entry = struct.unpack_from("<Q", self.data, thunk)[0]
                if not entry:
                    break
                symbols.append(entry & 0xffff if entry >> 63 else self.string(entry + 2))
                thunk += 8
            result[dll] = symbols
        return result

    def exports(self):
        rva, size = self.dirs[0]
        if not rva:
            return set()
        pos = self.offset(rva)
        base, functions, names, _, name_table, _ = struct.unpack_from("<IIIIII", self.data, pos + 16)
        result = set(range(base, base + functions))
        if names:
            table = self.offset(name_table)
            result.update(self.string(self.u32(table + i * 4)) for i in range(names))
        return result


def verify_pe(paths):
    images = {name.lower(): PE(path) for name, path in paths.items()}
    for name, image in images.items():
        if image.dirs[13][0]:
            raise ValueError(f"{name} has delay imports requiring review")
        for dll, symbols in image.imports().items():
            if dll.startswith(("api-ms-win-", "ext-ms-win-")) or dll in SYSTEM_DLLS:
                continue
            if dll not in images:
                raise ValueError(f"{name} requires unstaged DLL {dll}")
            missing = set(symbols) - images[dll].exports()
            if missing:
                raise ValueError(f"{name} requires missing exports from {dll}: {sorted(map(str, missing))}")


def stage(destination, vc_dir):
    files = []
    for name, expected in RUNTIME_HASHES.items():
        files.append((RUNTIME / name, Path("core") / name, expected))
    for name, expected in VC_HASHES.items():
        files.append((vc_dir / name, Path("core") / name, expected))
    files.append((ROOT / "apps/web/src/fonts/Geologica-Variable.ttf", Path("Geologica-Variable.ttf"), FONT_HASH))
    for name in ("THIRD_PARTY_NOTICES.txt", "LICENSE", "PRIVACY.md", "THIRD_PARTY_ASSETS.md"):
        files.append((ROOT / name, Path(name), None))
    for source_dir, target_dir, names in (
        ("third-party/native-notices", "licenses/native", ("ONNXRuntime-LICENSE.txt", "ONNXRuntime-ThirdPartyNotices.txt", "onnx-asr-LICENSE.txt")),
        ("third-party/model-notices", "licenses/models", ("GigaAM-MIT.txt", "Silero-VAD-MIT.txt")),
        ("third-party/font-notices", "licenses/fonts", ("Geologica-OFL.txt",)),
    ):
        for name in names:
            files.append((ROOT / source_dir / name, Path(target_dir) / name, None))
    # Validate all inputs before changing the destination.
    for source, _, expected in files:
        if not source.is_file():
            raise FileNotFoundError(source)
        if expected and digest(source) != expected:
            raise ValueError(f"SHA-256 mismatch: {source}")
    verify_pe({name: RUNTIME / name for name in RUNTIME_HASHES if name.endswith(".dll")} |
              {name: vc_dir / name for name in VC_HASHES})
    for source, relative, _ in files:
        target = destination / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        if target.exists() and source.samefile(target):
            continue
        with tempfile.NamedTemporaryFile(dir=target.parent, delete=False) as tmp:
            temporary = Path(tmp.name)
        try:
            shutil.copyfile(source, temporary)
            os.replace(temporary, target)
        finally:
            temporary.unlink(missing_ok=True)
    print(f"Staged {len(files)} files in {destination}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app_dir", type=Path)
    parser.add_argument("--vc-redist-dir", type=Path, default=Path(os.environ.get("IRIS_VC_REDIST_DIR", str(VC_DEFAULT))))
    args = parser.parse_args()
    try:
        stage(args.app_dir.resolve(), args.vc_redist_dir.resolve())
    except (OSError, ValueError, struct.error) as error:
        parser.exit(1, f"Staging failed: {error}\n")


if __name__ == "__main__":
    main()
