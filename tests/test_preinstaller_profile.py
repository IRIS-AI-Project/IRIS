from __future__ import annotations

from pathlib import Path

import pytest

from scripts import check_preinstaller_app
from scripts.check_release_artifact import build_manifest as release_manifest


@pytest.fixture
def mock_preinstaller_git_metadata(monkeypatch) -> None:
    def check_output(command: list[str], **_kwargs: object) -> str:
        if command == ["git", "rev-parse", "HEAD"]:
            return "test-commit"
        if command == ["git", "status", "--porcelain"]:
            return ""
        pytest.fail(f"Unexpected Git metadata command: {command!r}")

    monkeypatch.setattr(check_preinstaller_app.subprocess, "check_output", check_output)


def _app_directory(root: Path) -> Path:
    app = root / "app"
    (app / "core").mkdir(parents=True)
    (app / "Iris.exe").write_bytes(b"desktop")
    (app / "core" / "neuroasist-core.exe").write_bytes(b"core")
    return app


def test_2d_app_manifest_accepts_application_without_avatar_directory(
    tmp_path: Path, monkeypatch, mock_preinstaller_git_metadata
) -> None:
    monkeypatch.setattr(check_preinstaller_app, "source_snapshot", lambda: {})
    result = check_preinstaller_app.manifest(_app_directory(tmp_path), avatar_profile="2D")

    assert result["avatar_profile"] == "2D"
    assert "avatar/NeuroAsistAvatar.exe" not in result["files"]


def test_2d_app_manifest_rejects_unity_player_files(tmp_path: Path, monkeypatch) -> None:
    monkeypatch.setattr(check_preinstaller_app, "source_snapshot", lambda: {})
    app = _app_directory(tmp_path)
    unity = app / "avatar" / "UnityPlayer.dll"
    unity.parent.mkdir()
    unity.write_bytes(b"Unity")

    with pytest.raises(ValueError, match="Unity Player files are present in the 2D profile"):
        check_preinstaller_app.manifest(app, avatar_profile="2D")


def test_3d_app_manifest_still_accepts_checked_player(
    tmp_path: Path, monkeypatch, mock_preinstaller_git_metadata
) -> None:
    monkeypatch.setattr(check_preinstaller_app, "source_snapshot", lambda: {})
    app = _app_directory(tmp_path)
    avatar = app / "avatar"
    avatar.mkdir()
    (avatar / "NeuroAsistAvatar.exe").write_bytes(b"player")
    (avatar / "UnityPlayer.dll").write_bytes(b"Unity")

    result = check_preinstaller_app.manifest(app, avatar_profile="3D")

    assert result["avatar_profile"] == "3D"
    assert "avatar/NeuroAsistAvatar.exe" in result["files"]


def test_2d_nsis_manifest_rejects_unity_player_files(tmp_path: Path) -> None:
    installer = tmp_path / "Iris_0.9.1_x64-setup.exe"
    installer.write_bytes(b"installer")
    core = tmp_path / "core"
    core.mkdir()
    (core / "neuroasist-core.exe").write_bytes(b"core")
    (core / "UnityPlayer.dll").write_bytes(b"Unity")

    with pytest.raises(ValueError, match="Unity Player files are present in the 2D profile"):
        release_manifest(
            artifact=installer,
            version="0.9.1",
            staging_roots=[core],
            signing_status="unsigned",
            avatar_profile="2D",
        )
