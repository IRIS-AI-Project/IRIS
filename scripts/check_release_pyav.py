"""Verify pip's PyAV archive receipt and the installed native files."""

import argparse
import hashlib
from importlib import metadata
from importlib.util import find_spec
import json
from pathlib import Path
from zipfile import ZipFile


def sha256(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def verify(wheel, expected_hash):
    distribution = metadata.distribution("av")
    spec = find_spec("av")
    package_init = Path(distribution.locate_file("av/__init__.py"))
    if spec is None or spec.origin is None or Path(spec.origin).resolve() != package_init.resolve():
        raise ValueError("the importable PyAV package differs from the verified distribution")
    receipt = json.loads(distribution.read_text("direct_url.json") or "{}")
    if receipt.get("archive_info", {}).get("hashes", {}).get("sha256") != expected_hash:
        raise ValueError("pip's PyAV archive receipt does not match the release SHA-256")
    if sha256(wheel) != expected_hash:
        raise ValueError("the PyAV wheel on disk does not match the release SHA-256")

    suffixes = (".dll", ".pyd")
    installed = {
        file.as_posix(): Path(file.locate())
        for file in distribution.files or ()
        if file.suffix.lower() in suffixes
    }
    with ZipFile(wheel) as archive:
        native_files = {name for name in archive.namelist() if name.lower().endswith(suffixes)}
        if not native_files or native_files != installed.keys():
            raise ValueError("installed PyAV native file paths differ from the pinned wheel")
        for name in sorted(native_files):
            with archive.open(name) as file:
                expected_file_hash = hashlib.file_digest(file, "sha256").hexdigest()
            if sha256(installed[name]) != expected_file_hash:
                raise ValueError(f"installed PyAV native file differs from the pinned wheel: {name}")
    return len(native_files)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--wheel", type=Path, required=True)
    parser.add_argument("--sha256", required=True)
    args = parser.parse_args()
    try:
        count = verify(args.wheel, args.sha256)
    except (OSError, ValueError, metadata.PackageNotFoundError) as error:
        raise SystemExit(f"PyAV release verification failed: {error}") from error
    print(f"Verified PyAV wheel {args.wheel.name} (SHA-256 {args.sha256}) and {count} installed native files.")
