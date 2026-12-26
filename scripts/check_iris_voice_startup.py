#!/usr/bin/env python3
"""Verify packaged voice startup & model preparation scenarios in isolated profiles.

Never touches real microphone, speakers, paid APIs, user profile, or original model weights.
"""
from __future__ import annotations

import asyncio
import concurrent.futures
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
APP_DIR = Path(
    sys.argv[1]
    if len(sys.argv) > 1
    else ROOT / "artifacts" / "Iris-0.10.0-rc.3-voice-fix" / "Iris-0.10.0-rc.3-app"
)
MODELS_DIR = Path(sys.argv[2] if len(sys.argv) > 2 else r"D:\irisss\Iris-models")
CORE_EXE = APP_DIR / "core" / "iris-core.exe"
IRIS_EXE = APP_DIR / "Iris.exe"

OPENER = urllib.request.build_opener(urllib.request.ProxyHandler({}))
TOKEN = "iris-voice-startup-check-token"


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


def child_model_pids(core_pid: int) -> list[int]:
    cmd = (
        f"Get-CimInstance Win32_Process -ErrorAction Stop -Filter \"Name='iris-model.exe' AND ParentProcessId={core_pid}\" "
        "| Select-Object -ExpandProperty ProcessId"
    )
    res = subprocess.run(
        ["pwsh", "-NoProfile", "-Command", cmd],
        capture_output=True,
        text=True,
        check=True,
        timeout=15,
    )
    return [int(line.strip()) for line in res.stdout.splitlines() if line.strip().isdigit()]


def list_named_pids(name: str) -> list[int]:
    cmd = f"Get-Process -Name '{name}' -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Id"
    res = subprocess.run(
        ["pwsh", "-NoProfile", "-Command", cmd],
        capture_output=True,
        text=True,
        timeout=15,
    )
    return [int(line.strip()) for line in res.stdout.splitlines() if line.strip().isdigit()]


class CoreClient:
    def __init__(self, port: int, profile: Path, models_dir: Path, extra_settings: dict | None = None):
        self.port = port
        self.profile = profile
        self.base = f"http://127.0.0.1:{port}"
        profile.mkdir(parents=True, exist_ok=True)
        (profile / "models-location.json").write_text(
            json.dumps({"directory": str(models_dir)}, ensure_ascii=False),
            encoding="utf-8",
        )
        if extra_settings is not None:
            (profile / "settings.json").write_text(
                json.dumps({"schema_version": 1, "settings": extra_settings}, ensure_ascii=False),
                encoding="utf-8",
            )
        env = os.environ.copy()
        env.update(
            {
                "NEUROASIST_APP_DATA_DIR": str(profile),
                "NEUROASIST_PORT": str(port),
                "NEUROASIST_DESKTOP_TOKEN": TOKEN,
                "NEUROASIST_CREDENTIALS_STDIN": "0",
                "NEUROASIST_MANAGED_MODELS": "1",
            }
        )
        for k in ("VOICE_TTS_ENABLED", "IRIS_MODEL_DIR", "IRIS_STT_DEVICE", "IRIS_TTS_DEVICE", "ORT_GPU_DYLIB_PATH"):
            env.pop(k, None)
        self.proc = subprocess.Popen(
            [str(CORE_EXE)],
            cwd=str(CORE_EXE.parent),
            env=env,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        self._wait_health()

    def req(self, method: str, path: str, body: dict | None = None, timeout: float = 15.0):
        data = json.dumps(body).encode("utf-8") if body is not None else None
        headers = {"X-NeuroAsist-Token": TOKEN}
        if data is not None:
            headers["Content-Type"] = "application/json"
        r = urllib.request.Request(f"{self.base}{path}", data=data, method=method, headers=headers)
        try:
            with OPENER.open(r, timeout=timeout) as resp:
                return resp.status, json.loads(resp.read().decode("utf-8"))
        except urllib.error.HTTPError as e:
            raw = e.read().decode("utf-8", errors="replace")
            try:
                return e.code, json.loads(raw)
            except Exception:
                return e.code, {"detail": raw}

    def _wait_health(self):
        for _ in range(80):
            try:
                st, _ = self.req("GET", "/health", timeout=2.0)
                if st == 200:
                    return
            except Exception:
                time.sleep(0.1)
        raise RuntimeError("iris-core did not become healthy")

    def poll_until(self, pred, timeout: float = 60.0, interval: float = 0.2):
        deadline = time.time() + timeout
        last = None
        seen_steps: list[str] = []
        while time.time() < deadline:
            st, rd = self.req("GET", "/readiness?include_models=false", timeout=5.0)
            assert st == 200, f"/readiness returned {st}: {rd}"
            last = rd
            cur = (rd.get("voice_preparation") or {}).get("current")
            if cur and (not seen_steps or seen_steps[-1] != cur):
                seen_steps.append(cur)
            if pred(rd):
                return rd, seen_steps
            time.sleep(interval)
        raise AssertionError(f"Timed out waiting for readiness condition; last={json.dumps(last, ensure_ascii=False)}")

    def close(self):
        try:
            self.req("POST", "/internal/shutdown", timeout=3.0)
        except Exception:
            pass
        try:
            self.proc.wait(timeout=5)
        except Exception:
            self.proc.kill()
            self.proc.wait(timeout=3)


async def ws_voice_input_ready(port: int, session_id: str) -> dict:
    import websockets

    uri = f"ws://127.0.0.1:{port}/ws/voice-input/{session_id}?version=3&token={TOKEN}"
    async with websockets.connect(uri, proxy=None) as ws:
        await ws.send(json.dumps({"type": "voice.input.start"}))
        raw = await asyncio.wait_for(ws.recv(), timeout=5.0)
        msg = json.loads(raw)
        await ws.send(json.dumps({"type": "voice.input.stop"}))
        return msg


def check_desktop_cold_start(models_dir: Path) -> dict:
    print("[1/8] Cold start via Iris.exe (isolated profile) + background auto-prep...")
    before_iris = set(list_named_pids("Iris"))
    before_core = set(list_named_pids("iris-core"))
    with tempfile.TemporaryDirectory(prefix="iris-vs-desktop-") as tmp:
        profile = Path(tmp) / "profile"
        wv2 = Path(tmp) / "wv2"
        profile.mkdir(parents=True)
        wv2.mkdir(parents=True)
        (profile / "models-location.json").write_text(
            json.dumps({"directory": str(models_dir)}, ensure_ascii=False),
            encoding="utf-8",
        )
        (profile / "settings.json").write_text(
            json.dumps({"schema_version": 1, "settings": {"avatar_engine": "none"}}, ensure_ascii=False),
            encoding="utf-8",
        )
        env = os.environ.copy()
        env.update(
            {
                "NEUROASIST_APP_DATA_DIR": str(profile),
                "WEBVIEW2_USER_DATA_FOLDER": str(wv2),
                "IRIS_IPC_PIPE_NAME": f"iris-voice-check-{os.getpid()}",
            }
        )
        proc = subprocess.Popen([str(IRIS_EXE)], cwd=str(IRIS_EXE.parent), env=env)
        try:
            core_pid = None
            for _ in range(50):
                if proc.poll() is not None:
                    raise AssertionError(f"Iris.exe exited prematurely with code {proc.returncode}")
                new_cores = set(list_named_pids("iris-core")) - before_core
                if new_cores:
                    core_pid = sorted(new_cores)[0]
                    break
                time.sleep(0.2)
            assert core_pid is not None, "Iris.exe did not spawn iris-core.exe"
            time.sleep(2.0)
            assert proc.poll() is None, "Iris.exe exited during startup"
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=5)
                except Exception:
                    proc.kill()
            for pid in set(list_named_pids("iris-core")) - before_core:
                subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True)
            for pid in set(list_named_pids("Iris")) - before_iris:
                subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True)

    # Verify cold core starts at waiting and background auto-prep reaches ready with TTS enabled
    with tempfile.TemporaryDirectory(prefix="iris-vs-cold-") as tmp:
        c = CoreClient(free_port(), Path(tmp), models_dir)
        try:
            st, r0 = c.req("GET", "/readiness?include_models=false")
            assert st == 200
            assert r0["voice_preparation"]["phase"] == "waiting", f"Expected waiting, got {r0['voice_preparation']}"
            assert r0["stt"] not in ("unloaded", "busy", "suspended"), r0["stt"]
            assert r0["tts"] not in ("unloaded", "busy", "suspended"), r0["tts"]
            st, p = c.req("POST", "/voice/preparation/interface")
            assert st == 200 and p["phase"] == "loading", p
            rd, steps = c.poll_until(lambda d: d["voice_preparation"]["phase"] == "ready", timeout=60.0)
            assert rd["live_ready"] is True, rd
            assert rd["stt"] == "ready" and rd["vad"] == "ready" and rd["tts"] == "ready", rd
            return {"status": "passed", "steps_seen": steps, "desktop_core_pid": core_pid}
        finally:
            c.close()


def check_first_mic_boundary(models_dir: Path) -> dict:
    print("[2/8] First mic enable up to real device boundary (with TTS on & TTS off)...")
    # Subcase A: default voice_tts_enabled=true, mode=ask
    with tempfile.TemporaryDirectory(prefix="iris-vs-mic-on-") as tmp:
        c = CoreClient(free_port(), Path(tmp), models_dir, {"voice_preparation_mode": "ask"})
        try:
            st, s = c.req("GET", "/settings/public")
            assert st == 200 and s["voice_tts_enabled"] is True, s.get("voice_tts_enabled")
            st, p = c.req("POST", "/voice/preparation/start")
            assert st == 200 and p["phase"] == "loading", p
            rd, _ = c.poll_until(lambda d: d["voice_preparation"]["phase"] == "ready", timeout=60.0)
            assert rd["live_ready"] is True and rd["tts"] == "ready", rd
            st, sess = c.req("POST", "/conversation/session")
            assert st == 200
            msg = asyncio.run(ws_voice_input_ready(c.port, sess["session_id"]))
            assert msg.get("type") == "voice.input.ready", msg
        finally:
            c.close()

    # Subcase B: voice_tts_enabled=false -> TTS disabled, speech recognition still ready
    with tempfile.TemporaryDirectory(prefix="iris-vs-mic-off-") as tmp:
        c = CoreClient(
            free_port(),
            Path(tmp),
            models_dir,
            {"voice_preparation_mode": "ask", "voice_tts_enabled": False},
        )
        try:
            st, p = c.req("POST", "/voice/preparation/start")
            assert st == 200 and p["phase"] == "loading", p
            rd, _ = c.poll_until(lambda d: d["voice_preparation"]["phase"] == "ready", timeout=60.0)
            assert rd["live_ready"] is True and rd["tts"] == "disabled", rd
            assert rd["stt"] == "ready" and rd["vad"] == "ready", rd
            st, sess = c.req("POST", "/conversation/session")
            msg = asyncio.run(ws_voice_input_ready(c.port, sess["session_id"]))
            assert msg.get("type") == "voice.input.ready", msg
        finally:
            c.close()
    return {"status": "passed", "tts_on": "ready", "tts_off": "disabled+live_ready"}


def check_unload_restore(models_dir: Path) -> dict:
    print("[3/8] Manual unload and restore...")
    with tempfile.TemporaryDirectory(prefix="iris-vs-unload-") as tmp:
        c = CoreClient(free_port(), Path(tmp), models_dir, {"voice_preparation_mode": "ask"})
        try:
            c.req("POST", "/voice/preparation/start")
            c.poll_until(lambda d: d["voice_preparation"]["phase"] == "ready", timeout=60.0)
            assert len(child_model_pids(c.proc.pid)) >= 1
            st, un = c.req("POST", "/voice/unload")
            assert st == 200 and un["phase"] == "unloaded", un
            time.sleep(0.5)
            assert len(child_model_pids(c.proc.pid)) == 0, "Workers lingered after unload"
            st, p = c.req("POST", "/voice/preparation/start")
            assert st == 200 and p["phase"] == "loading", p
            rd, _ = c.poll_until(lambda d: d["voice_preparation"]["phase"] == "ready", timeout=60.0)
            assert rd["live_ready"] is True and rd["tts"] == "ready", rd
            return {"status": "passed", "workers_after_unload": 0}
        finally:
            c.close()


def check_reenable_and_single_flight(models_dir: Path) -> dict:
    print("[4/8] Concurrent request deduplication & re-enabling voice mode...")
    with tempfile.TemporaryDirectory(prefix="iris-vs-dedupe-") as tmp:
        c = CoreClient(free_port(), Path(tmp), models_dir, {"voice_preparation_mode": "ask"})
        try:
            with concurrent.futures.ThreadPoolExecutor(max_workers=3) as ex:
                futs = [ex.submit(c.req, "POST", "/voice/preparation/start") for _ in range(3)]
                results = [f.result() for f in futs]
            assert all(st == 200 for st, _ in results), results
            rd, _ = c.poll_until(lambda d: d["voice_preparation"]["phase"] == "ready", timeout=60.0)
            assert rd["live_ready"] is True, rd
            worker_count = len(child_model_pids(c.proc.pid))
            assert 1 <= worker_count <= 5, f"Unexpected worker count: {worker_count}"
            st, sess = c.req("POST", "/conversation/session")
            for _ in range(2):
                msg = asyncio.run(ws_voice_input_ready(c.port, sess["session_id"]))
                assert msg.get("type") == "voice.input.ready", msg
            return {"status": "passed", "worker_count": worker_count}
        finally:
            c.close()


def check_cancel_and_retry(models_dir: Path) -> dict:
    print("[5/8] Cancel during preparation and retry...")
    with tempfile.TemporaryDirectory(prefix="iris-vs-cancel-") as tmp:
        c = CoreClient(free_port(), Path(tmp), models_dir, {"voice_preparation_mode": "ask"})
        try:
            st, p = c.req("POST", "/voice/preparation/start")
            assert st == 200 and p["phase"] == "loading", p
            time.sleep(0.25)
            st, stop_res = c.req("POST", "/voice/preparation/stop")
            assert st == 200 and stop_res["phase"] in ("stopping", "paused"), stop_res
            rd_paused, _ = c.poll_until(lambda d: d["voice_preparation"]["phase"] == "paused", timeout=10.0)
            assert rd_paused["voice_preparation"]["current"] is None, rd_paused
            time.sleep(0.3)
            # Retry after cancel
            st, p2 = c.req("POST", "/voice/preparation/start")
            assert st == 200 and p2["phase"] == "loading", p2
            rd_ready, _ = c.poll_until(lambda d: d["voice_preparation"]["phase"] == "ready", timeout=60.0)
            assert rd_ready["live_ready"] is True and rd_ready["tts"] == "ready", rd_ready
            return {"status": "passed"}
        finally:
            c.close()


def check_single_worker_failure(models_dir: Path) -> dict:
    print("[6/8] Single worker failure (required STT missing + optional TTS missing)...")
    # Subcase A: missing required STT weights
    with tempfile.TemporaryDirectory(prefix="iris-vs-fail-stt-") as tmp:
        empty_models = Path(tmp) / "empty-models"
        empty_models.mkdir()
        c = CoreClient(free_port(), Path(tmp) / "profile", empty_models, {"voice_preparation_mode": "ask"})
        try:
            c.req("POST", "/voice/preparation/start")
            rd, _ = c.poll_until(lambda d: d["voice_preparation"]["phase"] == "failed", timeout=20.0)
            assert rd["live_ready"] is False, rd
            assert rd["stt"] == "failed", rd
            err = rd["voice_preparation"].get("error") or ""
            assert "GigaAM" in err or "STT" in err, f"Expected component name in error, got: {err}"
            stt_err = err
        finally:
            c.close()

    # Subcase B: optional TTS/Turn weights omitted via hardlinks on same drive (D:\)
    partial_dir = Path(tempfile.mkdtemp(prefix="iris-vs-partial-", dir=str(models_dir.parent)))
    try:
        for rel in ("gigaam-v3-rnnt-onnx", "silero-vad"):
            src = models_dir / rel
            if not src.exists():
                continue
            for file in src.rglob("*"):
                if file.is_file():
                    dest = partial_dir / file.relative_to(models_dir)
                    dest.parent.mkdir(parents=True, exist_ok=True)
                    os.link(file, dest)
        with tempfile.TemporaryDirectory(prefix="iris-vs-fail-tts-") as tmp:
            c = CoreClient(
                free_port(),
                Path(tmp),
                partial_dir,
                {"voice_preparation_mode": "ask", "voice_tts_enabled": True},
            )
            try:
                c.req("POST", "/voice/preparation/start")
                rd, _ = c.poll_until(lambda d: d["voice_preparation"]["phase"] == "failed", timeout=45.0)
                assert rd["stt"] == "ready", rd
                assert rd["vad"] == "ready", rd
                assert rd["live_ready"] is True, f"Optional TTS failure must NOT block speech recognition: {rd}"
                assert rd["tts"] == "failed", rd
                assert rd["turn"] == "fallback", rd
                tts_err = rd["voice_preparation"].get("error") or ""
                assert "RUAccent" in tts_err or "TeraTTSv2" in tts_err, tts_err
            finally:
                c.close()
    finally:
        shutil.rmtree(partial_dir, ignore_errors=True)
    return {"status": "passed", "stt_err": stt_err[:120], "tts_err": tts_err[:120]}


def check_missing_gpu_runtime(models_dir: Path) -> dict:
    print("[7/8] Missing optional GPU runtime fallback (DirectML -> CPU)...")
    assert not (models_dir / "runtime" / "directml" / "onnxruntime.dll").exists()
    with tempfile.TemporaryDirectory(prefix="iris-vs-nogpu-") as tmp:
        c = CoreClient(
            free_port(),
            Path(tmp),
            models_dir,
            {"voice_preparation_mode": "ask", "voice_stt_device": "directml", "voice_tts_device": "directml"},
        )
        try:
            c.req("POST", "/voice/preparation/start")
            rd, _ = c.poll_until(lambda d: d["voice_preparation"]["phase"] == "ready", timeout=60.0)
            assert rd["live_ready"] is True, rd
            rt = {m["id"]: m.get("device") for m in rd.get("models_runtime", [])}
            assert rt.get("stt") == "cpu", rt
            assert rt.get("tts") == "cpu", rt
            return {"status": "passed", "devices": rt}
        finally:
            c.close()


def check_game_restore(models_dir: Path) -> dict:
    print("[8/8] Automatic startup, game mode, release and manual restore...")
    with tempfile.TemporaryDirectory(prefix="iris-vs-game-") as tmp:
        c = CoreClient(free_port(), Path(tmp), models_dir, {"voice_preparation_mode": "startup"})
        try:
            def ready():
                rd, _ = c.poll_until(lambda d: d["voice_preparation"]["phase"] in {"ready", "failed"})
                assert rd["voice_preparation"]["phase"] == "ready", rd["voice_preparation"]
                assert rd["live_ready"] and rd["tts"] == "ready"
                assert all(m["loaded"] and not m["game"] and not m["manual"]
                           for m in rd["models_runtime"] if m["id"] != "e5"), rd["models_runtime"]

            def profile(name):
                st, result = c.req("PUT", "/internal/game-mode", {"profile": name})
                assert st == 200 and result["settled"] and not result["error"], result
                rd = c.req("GET", "/readiness?include_models=false")[1]
                assert rd["game_mode_profile"] == name, rd
                return rd["voice_preparation"]["phase"]

            ready()  # No POST from the WebView, even with fast startup enabled.
            assert profile("all") == "suspended"
            assert profile("voice") == "suspended"
            profile(None)
            ready()
            profile("tts")
            profile(None)
            ready()
            assert c.req("POST", "/voice/unload")[1]["phase"] == "unloaded"
            assert profile("voice") == "suspended"
            assert profile(None) == "unloaded"
            assert c.req("POST", "/voice/preparation/start")[1]["phase"] == "loading"
            ready()
            return {"status": "passed"}
        finally:
            c.close()


def main() -> int:
    assert CORE_EXE.is_file(), f"Missing {CORE_EXE}"
    assert IRIS_EXE.is_file(), f"Missing {IRIS_EXE}"
    assert MODELS_DIR.is_dir(), f"Missing {MODELS_DIR}"
    results = {}
    results["1_desktop_cold_start"] = check_desktop_cold_start(MODELS_DIR)
    results["2_first_mic_boundary"] = check_first_mic_boundary(MODELS_DIR)
    results["3_unload_restore"] = check_unload_restore(MODELS_DIR)
    results["4_reenable_single_flight"] = check_reenable_and_single_flight(MODELS_DIR)
    results["5_cancel_retry"] = check_cancel_and_retry(MODELS_DIR)
    results["6_single_worker_failure"] = check_single_worker_failure(MODELS_DIR)
    results["7_missing_gpu_runtime"] = check_missing_gpu_runtime(MODELS_DIR)
    results["8_game_restore"] = check_game_restore(MODELS_DIR)
    print(json.dumps({"ok": True, "app_dir": str(APP_DIR), "checks": results}, indent=2, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
