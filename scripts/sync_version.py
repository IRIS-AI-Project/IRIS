"""Synchronize build metadata from VERSION without invoking package managers."""

from __future__ import annotations

import argparse
import re
import subprocess
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
NUMBER = r"(?:0|[1-9][0-9]*)"
VERSION_FORMAT = re.compile(rf"{NUMBER}\.{NUMBER}\.{NUMBER}(?:-(dev|rc)\.[1-9][0-9]*)?")
DESKTOP = "apps/desktop/src-tauri"
JSON_VERSION = r'^  "version": "(?P<value>[^"\r\n]+)"'
NPM_LOCK_ROOT = r'^  "packages": \{\r?\n    "": \{\r?\n(?:      "name": "[^"\r\n]+",\r?\n)?      "version": "(?P<value>[^"\r\n]+)"'


def read_version() -> str:
    version = (ROOT / "VERSION").read_text(encoding="utf-8").strip()
    if not VERSION_FORMAT.fullmatch(version):
        raise ValueError(f"VERSION: expected X.Y.Z, X.Y.Z-dev.N or X.Y.Z-rc.N (N >= 1), got {version!r}")
    return version


def sync_mirrors(version: str, *, write: bool = False) -> list[str]:
    mirrors: dict[str, tuple[str, ...]] = {}
    for package in ("", "apps/web/", "apps/desktop/"):
        mirrors[f"{package}package.json"] = (JSON_VERSION,)
        mirrors[f"{package}package-lock.json"] = (JSON_VERSION, NPM_LOCK_ROOT)
    mirrors.update({
        f"{DESKTOP}/tauri.conf.json": (JSON_VERSION,),
        f"{DESKTOP}/Cargo.toml": (r'^\[package\]\r?\nname = "neuroasist-desktop"\r?\nversion = "(?P<value>[^"\r\n]+)"',),
        f"{DESKTOP}/Cargo.lock": (r'^\[\[package\]\]\r?\nname = "neuroasist-desktop"\r?\nversion = "(?P<value>[^"\r\n]+)"',),
        "apps/iris-core/Cargo.toml": (r'^\[package\]\r?\nname = "iris-core"\r?\nversion = "(?P<value>[^"\r\n]+)"',),
        "apps/iris-core/Cargo.lock": (r'^\[\[package\]\]\r?\nname = "iris-core"\r?\nversion = "(?P<value>[^"\r\n]+)"',r'^\[\[package\]\]\r?\nname = "iris-ipc"\r?\nversion = "(?P<value>[^"\r\n]+)"',),
        "apps/iris-model/Cargo.toml": (r'^\[package\]\r?\nname="iris-model"\r?\nversion="(?P<value>[^"\r\n]+)"',),
        "apps/iris-model/Cargo.lock": (r'^\[\[package\]\]\r?\nname = "iris-model"\r?\nversion = "(?P<value>[^"\r\n]+)"',),
        "apps/iris-ipc/Cargo.toml": (r'^\[package\]\r?\nname = "iris-ipc"\r?\nversion = "(?P<value>[^"\r\n]+)"',),
        "apps/iris-ipc/Cargo.lock": (r'^\[\[package\]\]\r?\nname = "iris-ipc"\r?\nversion = "(?P<value>[^"\r\n]+)"',),
        "apps/iris-tiny/Cargo.lock": (r'^\[\[package\]\]\r?\nname = "iris-ipc"\r?\nversion = "(?P<value>[^"\r\n]+)"',),
    })

    errors = []
    changes = {}
    for relative_path, patterns in mirrors.items():
        path = ROOT / relative_path
        content = path.read_bytes().decode("utf-8")
        updated = content
        for pattern in patterns:
            matches = list(re.finditer(pattern, updated, re.MULTILINE))
            if len(matches) != 1:
                errors.append(f"{relative_path}: expected exactly one matching version field for {pattern!r}")
                continue
            match, = matches
            if match["value"] == version:
                continue
            if write:
                start, end = match.span("value")
                updated = updated[:start] + version + updated[end:]
            else:
                line = updated.count("\n", 0, match.start("value")) + 1
                errors.append(f"{relative_path}:{line}: expected {version}, found {match['value']}")
        if updated != content:
            changes[path] = updated

    if not errors:
        for path, content in changes.items():
            path.write_bytes(content.encode("utf-8"))
    return errors


def verify_release_tag(tag: str, version: str) -> None:
    if "-dev." in version or tag != f"v{version}":
        raise ValueError(f"Release tag must match a stable or rc VERSION, got {tag!r} for {version}")

    def git(*args: str) -> str:
        result = subprocess.run(["git", *args], cwd=ROOT, capture_output=True, text=True, check=True)
        return result.stdout.strip()

    ref = f"refs/tags/{tag}"
    if git("cat-file", "-t", ref) != "tag":
        raise ValueError(f"{tag} must be an annotated Git tag")
    if git("rev-parse", f"{ref}^{{commit}}") != git("rev-parse", "HEAD"):
        raise ValueError(f"{tag} does not point to the checked-out commit")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true", help="Check the mirrors without editing them")
    mode.add_argument("--release-tag", help="Check the mirrors and the annotated release tag at HEAD")
    args = parser.parse_args()
    try:
        version = read_version()
        errors = sync_mirrors(version, write=not (args.check or args.release_tag))
        if errors:
            raise ValueError("\n".join(errors))
        if args.release_tag:
            verify_release_tag(args.release_tag, version)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"Version check failed: {error}\n")
    print(f"Iris version metadata: {version}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
