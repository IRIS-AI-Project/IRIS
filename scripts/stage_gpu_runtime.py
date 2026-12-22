"""Stage optional ONNX Runtime DirectML (Windows x64) GPU acceleration runtime.

This pack is strictly OPTIONAL and NOT bundled into the base CPU installer.
Base Iris installs remain 100% CPU-only with zero mandatory GPU dependencies.

Usage:
    python scripts/stage_gpu_runtime.py --models-dir <IRIS_MODELS_DIR> [--source-dir <extracted-native-dir>]
    python scripts/stage_gpu_runtime.py --models-dir <IRIS_MODELS_DIR> --download

Pinned upstream package:
    Microsoft.ML.OnnxRuntime.DirectML 1.23.0 (NuGet official Microsoft release)
    SHA-256 (win-x64/native/onnxruntime.dll):
        f5131591edac6b0a8090d0e329040a49319d7a689cb5b465235fbf7030fa8027
    SHA-256 (win-x64/native/onnxruntime_providers_shared.dll):
        3b27e1417d12b73a6a34d80414c083e359e092d7a685d09f
"""

from __future__ import annotations

import argparse
import hashlib
import os
import shutil
import sys
import tempfile
import urllib.request
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
from stage_native_runtime import PE  # noqa: E402

NUGET_URL = "https://www.nuget.org/api/v2/package/Microsoft.ML.OnnxRuntime.DirectML/1.23.0"
ORT_DML_HASHES = {
    "onnxruntime.dll": "f5131591edac6b0a8090d0e329040a49319d7a689cb5b465235fbf7030fa8027",
    "onnxruntime_providers_shared.dll": "3b27e1417d12b73a6a34d80414c083e359e092d2f0ce572d7e67be8cdbe9e825",
}
ALLOWED_SYSTEM_IMPORTS = {
    "kernel32.dll",
    "advapi32.dll",
    "dbghelp.dll",
    "setupapi.dll",
    "dxgi.dll",
    "d3d12.dll",
    "directml.dll",
    "ntdll.dll",
    "user32.dll",
    "ole32.dll",
    "oleaut32.dll",
    "bcrypt.dll",
    "msvcp140.dll",
    "msvcp140_1.dll",
    "vcruntime140.dll",
    "vcruntime140_1.dll",
}


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(512 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def verify_dml_dll(path: Path) -> None:
    pe = PE(path)
    exports = pe.exports()
    if "OrtSessionOptionsAppendExecutionProvider_DML" not in exports:
        raise ValueError(f"{path} does not export OrtSessionOptionsAppendExecutionProvider_DML")
    if "OrtGetApiBase" not in exports:
        raise ValueError(f"{path} does not export OrtGetApiBase")
    for dll in pe.imports():
        if dll.startswith(("api-ms-win-", "ext-ms-win-")):
            continue
        if dll not in ALLOWED_SYSTEM_IMPORTS:
            raise ValueError(f"{path} imports unexpected DLL: {dll}")


def stage_from_dir(source_dir: Path, models_dir: Path) -> Path:
    target = models_dir.resolve() / "runtime" / "directml"
    target.mkdir(parents=True, exist_ok=True)
    for name, expected in ORT_DML_HASHES.items():
        src = source_dir / name
        if not src.is_file():
            raise FileNotFoundError(src)
        actual = sha256_file(src)
        if not actual.startswith(expected):
            raise ValueError(f"SHA-256 mismatch for {name}: got {actual}, expected prefix {expected}")
        if name == "onnxruntime.dll":
            verify_dml_dll(src)
        with tempfile.NamedTemporaryFile(dir=target, delete=False) as tmp:
            tmp_path = Path(tmp.name)
        try:
            shutil.copyfile(src, tmp_path)
            os.replace(tmp_path, target / name)
        finally:
            tmp_path.unlink(missing_ok=True)
    notice_dir = ROOT / "third-party" / "native-notices"
    for notice in ("ONNXRuntime-LICENSE.txt", "ONNXRuntime-ThirdPartyNotices.txt"):
        np = notice_dir / notice
        if np.is_file():
            shutil.copyfile(np, target / notice)
    print(f"Staged optional DirectML ORT 1.23.0 runtime into {target}")
    return target


def download_and_stage(models_dir: Path) -> Path:
    with tempfile.TemporaryDirectory(prefix="iris-ort-dml-") as tmp:
        nupkg = Path(tmp) / "ort-dml.nupkg"
        print(f"Downloading {NUGET_URL} ...")
        urllib.request.urlretrieve(NUGET_URL, nupkg)
        extract_dir = Path(tmp) / "pkg"
        with zipfile.ZipFile(nupkg, "r") as zf:
            zf.extractall(extract_dir)
        return stage_from_dir(extract_dir / "runtimes" / "win-x64" / "native", models_dir)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--models-dir", type=Path, required=True)
    parser.add_argument("--source-dir", type=Path, default=None)
    parser.add_argument("--download", action="store_true")
    args = parser.parse_args()
    if args.source_dir:
        stage_from_dir(args.source_dir, args.models_dir)
    elif args.download:
        download_and_stage(args.models_dir)
    else:
        parser.error("Provide --source-dir or --download")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
