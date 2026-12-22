"""Verify the staged app directory and identify the exact source and binary candidate."""
from __future__ import annotations
import argparse
import hashlib
import json
import subprocess
from datetime import UTC, datetime
from pathlib import Path
try:
    from .check_release_artifact import ROOT, private_paths, retired_dependency_paths, download_only_model_paths, sha256
    from .avatar_assets import raw_model_paths, player_findings
except ImportError:
    from check_release_artifact import ROOT, private_paths, retired_dependency_paths, download_only_model_paths, sha256
    from avatar_assets import raw_model_paths, player_findings

UNITY_PLAYER_NAMES = frozenset({
    "neuroasistavatar.exe",
    "unityplayer.dll",
    "unitycrashhandler64.exe",
    "neuroasistavatar_data",
    "monobleedingedge",
    "gameassembly.dll",
    "mono-2.0-bdwgc.dll",
})
UNITY_SOURCE_SUFFIXES = frozenset({
    ".vrm", ".glb", ".gltf", ".fbx", ".blend", ".psd", ".unitypackage",
    ".unity", ".prefab", ".meta", ".anim", ".mat", ".asset",
})


def source_snapshot() -> dict:
    source_files = subprocess.check_output(["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"], cwd=ROOT, text=True, encoding="utf-8").split("\0")
    sources = {name: sha256(ROOT / name) for name in source_files if name and (ROOT / name).is_file()}
    return {"source_tree_sha256": hashlib.sha256(json.dumps(sources, sort_keys=True).encode()).hexdigest(), "source_files": sources}


def manifest(directory: Path, source_record: Path | None = None, avatar_profile: str = "2D") -> dict:
    if avatar_profile not in {"2D", "3D"}:
        raise ValueError(f"Unsupported avatar profile: {avatar_profile}")
    expected = ["Iris.exe", "core/neuroasist-core.exe"]
    if (directory / "core/iris-core.exe").is_file():
        try:
            from .stage_native_runtime import RUNTIME_HASHES, VC_HASHES
        except ImportError:
            from stage_native_runtime import RUNTIME_HASHES, VC_HASHES
        expected = ["Iris.exe", "IrisTiny.exe", "core/iris-core.exe", "core/iris-model.exe",
                    "LICENSE", "THIRD_PARTY_NOTICES.txt", "THIRD_PARTY_ASSETS.md", "PRIVACY.md",
                    "Geologica-Variable.ttf", "licenses/native/ONNXRuntime-LICENSE.txt",
                    "licenses/native/ONNXRuntime-ThirdPartyNotices.txt", "licenses/native/onnx-asr-LICENSE.txt",
                    "licenses/models/GigaAM-MIT.txt", "licenses/models/Silero-VAD-MIT.txt",
                    "licenses/fonts/Geologica-OFL.txt"]
        for name, digest in (RUNTIME_HASHES | VC_HASHES).items():
            file = directory / "core" / name
            if not file.is_file() or sha256(file) != digest:
                raise ValueError(f"Unverified runtime: {name}")
            expected.append("core/" + name)
        for file in directory.rglob("*"):
            if file.is_symlink() or file.is_junction() or (file.is_file() and file.relative_to(directory).as_posix() not in expected):
                raise ValueError(f"Unexpected native resource: {file}")
    if avatar_profile == "3D":
        expected.append("avatar/NeuroAsistAvatar.exe")
    for path in expected:
        if not (directory / path).is_file():
            raise ValueError(f"Missing application resource: {path}")
    unity_paths = [
        path.relative_to(directory).as_posix()
        for path in directory.rglob("*")
        if path.name.lower() in UNITY_PLAYER_NAMES
    ]
    if avatar_profile == "2D" and unity_paths:
        raise ValueError("Unity Player files are present in the 2D profile: " + ", ".join(unity_paths))
    unity_source_paths = [
        path.relative_to(directory).as_posix()
        for path in directory.rglob("*")
        if path.is_file() and path.suffix.lower() in UNITY_SOURCE_SUFFIXES
    ]
    if avatar_profile == "2D" and unity_source_paths:
        raise ValueError("Unity source assets are present in the 2D profile: " + ", ".join(unity_source_paths))
    avatar_roots = [directory / "avatar"] if avatar_profile == "3D" else []
    avatar_findings = raw_model_paths([directory])
    if avatar_profile == "3D":
        avatar_findings += player_findings(directory / "avatar")
    if avatar_findings:
        raise ValueError("Source avatar assets or unexpected Player files: " + ", ".join(avatar_findings))
    resource_roots = [directory / "core", *avatar_roots]
    findings = private_paths(resource_roots) + retired_dependency_paths([directory / "core"])
    if findings:
        raise ValueError("Unexpected runtime data: " + ", ".join(findings))
    model_files = download_only_model_paths([directory])
    if model_files:
        raise ValueError("Download-only model resources are present: " + ", ".join(model_files))
    files = {path.relative_to(directory).as_posix(): {"bytes": path.stat().st_size, "sha256": sha256(path)} for path in sorted(directory.rglob("*")) if path.is_file()}
    source = source_snapshot()
    if source_record and source != json.loads(source_record.read_text(encoding="utf-8")):
        raise ValueError("Sources changed while building. Build a new candidate.")
    return {"schema_version": 1, "product": "Iris", "version": (ROOT / "VERSION").read_text().strip(),
            "avatar_profile": avatar_profile,
            "created_at_utc": datetime.now(UTC).isoformat(), "commit": subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip(),
            "source_dirty": bool(subprocess.check_output(["git", "status", "--porcelain"], cwd=ROOT)),
            "source_tree_sha256": source["source_tree_sha256"], "files": files, "installer": False, "distribution_approved": False}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", type=Path)
    parser.add_argument("--record-source", action="store_true")
    parser.add_argument("--source-record", type=Path)
    parser.add_argument("--avatar-profile", choices=("2D", "3D"), default="2D")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    result = source_snapshot() if args.record_source else manifest(args.app, args.source_record, args.avatar_profile)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(result, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print("Build source snapshot recorded." if args.record_source else f"Application verified: {len(result['files'])} files; source_dirty={result['source_dirty']}; installer=False")
