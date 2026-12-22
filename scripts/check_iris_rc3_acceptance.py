"""Comprehensive isolated acceptance & stability suite for Iris 0.10.0-rc.3.

Usage:
    python scripts/check_iris_rc3_acceptance.py --app-dir <Iris-app-dir> [--models-dir D:\\irisss\\Iris-models] [--soak-seconds 180] [--skip-desktop]

Strictly isolated: temporary profiles, mock local OpenAI-compatible LLM server,
read-only model directory. Never opens real microphones, speakers, or paid APIs.
"""

from __future__ import annotations

import argparse
import ctypes
import ctypes.wintypes as wt
import json
import os
import shutil
import socket
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
import uuid
import zipfile
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import httpx

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
from profile_iris import (  # noqa: E402
    _snapshot_desktop_tree,
    find_hwnd_for_pid,
    free_port,
    gpu_vram_used_mb,
    isolated_env,
    list_processes_by_name_and_cmd,
    sample_pid,
)

_user32 = ctypes.windll.user32


def make_mock_server():
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, format, *args):  # noqa: A002
            return

        def do_POST(self):
            length = int(self.headers.get("Content-Length", "0"))
            raw = self.rfile.read(length) if length else b"{}"
            body = json.loads(raw.decode("utf-8"))
            content = json.dumps(
                {"reply": "Принято, тест стабильности.", "emotion": "neutral", "intensity": 0.3},
                ensure_ascii=False,
            )
            resp = {
                "id": "rc3-mock",
                "object": "chat.completion",
                "model": body.get("model", "deepseek-flash"),
                "choices": [
                    {
                        "index": 0,
                        "message": {"role": "assistant", "content": content},
                        "finish_reason": "stop",
                    }
                ],
                "usage": {"prompt_tokens": 50, "completion_tokens": 15, "total_tokens": 65},
            }
            data = json.dumps(resp, ensure_ascii=False).encode("utf-8")
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

    port = free_port()
    srv = ThreadingHTTPServer(("127.0.0.1", port), Handler)
    t = threading.Thread(target=srv.serve_forever, daemon=True)
    t.start()
    return srv, port


def start_core(core_exe: Path, profile: Path, mock_port: int, models_dir: Path | None, extra_env: dict | None = None):
    port = free_port()
    token = uuid.uuid4().hex
    env = isolated_env(
        str(profile),
        NEUROASIST_APP_DATA_DIR=str(profile),
        NEUROASIST_DESKTOP_TOKEN=token,
        NEUROASIST_PORT=str(port),
        NEUROASIST_CREDENTIALS_STDIN="1",
        DEEPSEEK_BASE_URL=f"http://127.0.0.1:{mock_port}",
        DEEPSEEK_MODEL="deepseek-flash",
        SEMANTIC_RETRIEVAL_ENABLED="false",
        VOICE_TTS_ENABLED="false",
        IRIS_IPC_PIPE_NAME=r"\\.\pipe\iris-rc3-" + uuid.uuid4().hex,
    )
    if models_dir is not None:
        env["IRIS_MODEL_DIR"] = str(models_dir)
    if extra_env:
        env.update(extra_env)
    proc = subprocess.Popen(
        [str(core_exe)],
        cwd=str(core_exe.parent),
        env=env,
        stdin=subprocess.PIPE,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
    )
    assert proc.stdin is not None
    proc.stdin.write((json.dumps({"deepseek_api_key": "mock-key"}) + "\n").encode("utf-8"))
    proc.stdin.flush()
    proc.stdin.close()
    client = httpx.Client(
        base_url=f"http://127.0.0.1:{port}",
        headers={"x-neuroasist-token": token},
        trust_env=False,
        timeout=15.0,
    )
    for _ in range(250):
        assert proc.poll() is None, f"iris-core exited early: {proc.returncode}"
        try:
            if client.get("/health").status_code == 200:
                return proc, client
        except httpx.TransportError:
            pass
        time.sleep(0.05)
    client.close()
    proc.kill()
    raise TimeoutError("iris-core did not become healthy")


def stop_core(proc: subprocess.Popen, client: httpx.Client) -> None:
    try:
        client.post("/internal/shutdown")
    except Exception:
        pass
    client.close()
    try:
        proc.wait(timeout=10)
    except subprocess.TimeoutExpired:
        proc.terminate()
        proc.wait(timeout=5)


def child_model_pids(core_pid: int) -> list[int]:
    procs = list_processes_by_name_and_cmd({"iris-model.exe"})
    return [p["pid"] for p in procs if p["ppid"] == core_pid]


def wait_voice_ready(client, timeout: float = 60.0) -> dict:
    deadline = time.time() + timeout
    last = {}
    while time.time() < deadline:
        rd = client.get("/readiness").json()
        last = rd
        phase = (rd.get("voice_preparation") or {}).get("phase")
        if rd.get("live_ready") is True and phase == "ready":
            return rd
        if phase == "failed":
            raise AssertionError(f"voice preparation failed: {rd}")
        time.sleep(0.25)
    raise AssertionError(f"timed out waiting for voice readiness: {last}")


def check_load_unload_and_crash(core_exe: Path, mock_port: int, models_dir: Path) -> dict:
    print("[1/6] Load/unload + Game Mode cycles (5x) & worker crash recovery...")
    with tempfile.TemporaryDirectory(prefix="iris-rc3-cycles-") as tmp:
        profile = Path(tmp)
        vram_before = gpu_vram_used_mb()
        proc, client = start_core(core_exe, profile, mock_port, models_dir)
        try:
            base_priv = (sample_pid(proc.pid) or {})["private_bytes_mb"]
            for cycle in range(5):
                r = client.post("/voice/preparation/start")
                assert r.status_code == 200, f"cycle {cycle} prepare failed: {r.text}"
                rd = wait_voice_ready(client)
                assert rd["live_ready"] is True, f"cycle {cycle} not live_ready: {rd}"
                assert rd.get("hardware") is not None, "missing hardware info in /readiness"
                assert len(child_model_pids(proc.pid)) >= 1, "expected iris-model.exe children"

                if cycle % 2 == 0:
                    gm = client.put("/internal/game-mode", json={"profile": "voice"})
                    assert gm.status_code == 200
                    time.sleep(0.5)
                    assert len(child_model_pids(proc.pid)) == 0, "game mode left model worker alive"
                    assert client.put("/internal/game-mode", json={"profile": None}).status_code == 200
                else:
                    assert client.post("/voice/unload").status_code == 200
                    time.sleep(0.5)
                    assert len(child_model_pids(proc.pid)) == 0, "manual unload left model worker alive"

            # Crash recovery: warm -> kill all iris-model.exe children -> warm again
            assert client.post("/voice/preparation/start").status_code == 200
            wait_voice_ready(client)
            killed = child_model_pids(proc.pid)
            assert killed, "expected model workers before crash test"
            for pid in killed:
                subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True, timeout=5)
            time.sleep(0.4)
            assert client.post("/voice/preparation/start").status_code == 200
            assert wait_voice_ready(client)["live_ready"] is True
            assert client.post("/voice/unload").status_code == 200
            time.sleep(1.5)
            assert len(child_model_pids(proc.pid)) == 0

            after_priv = (sample_pid(proc.pid) or {})["private_bytes_mb"]
            delta_mb = round(after_priv - base_priv, 2)
            assert delta_mb <= 10.0, f"Core private bytes drifted too much after unload: {delta_mb} MiB"
            vram_after = gpu_vram_used_mb()
            return {
                "status": "passed",
                "cycles": 5,
                "core_base_priv_mb": base_priv,
                "core_after_priv_mb": after_priv,
                "core_delta_mb": delta_mb,
                "vram_before_mb": vram_before,
                "vram_after_mb": vram_after,
            }
        finally:
            stop_core(proc, client)


def check_backup_and_upgrade_091(core_exe: Path, mock_port: int) -> dict:
    print("[2/6] 0.9.1 synthetic profile upgrade & backup/restore integrity...")
    with tempfile.TemporaryDirectory(prefix="iris-rc3-upgrade-") as tmp:
        profile = Path(tmp)
        (profile / "data").mkdir(parents=True)
        # Bootstrap empty v22 DB via a quick core start/stop, then populate synthetic 0.9.1 records
        proc, client = start_core(core_exe, profile, mock_port, None)
        stop_core(proc, client)

        db_path = profile / "data" / "neuroasist.sqlite3"
        ts = "2026-12-13T10:00:00Z"
        conn = sqlite3.connect(db_path)
        try:
            conn.execute(
                "INSERT INTO conversation_episodes(id,timeline_id,title,started_at,last_activity_at,status,summary_status,message_count) "
                "VALUES('ep_091','primary-timeline','Старый диалог 0.9.1',?,?,'closed','pending',2)",
                (ts, ts),
            )
            conn.execute(
                "INSERT INTO conversation_messages(id,timeline_id,session_id,episode_id,role,content,sequence_no,status,input_mode,created_at,completed_at,metadata_json) "
                "VALUES('m_091_u','primary-timeline','s_091','ep_091','user','Привет из версии 0.9.1',1,'completed','text',?,?,'{}')",
                (ts, ts),
            )
            conn.execute(
                "INSERT INTO conversation_messages(id,timeline_id,session_id,episode_id,role,content,sequence_no,status,input_mode,created_at,completed_at,metadata_json) "
                "VALUES('m_091_a','primary-timeline','s_091','ep_091','assistant','Помню всё из 0.9.1!',2,'completed','text',?,?,'{}')",
                (ts, ts),
            )
            conn.execute(
                "INSERT INTO memory_items(id,relationship_id,scope,kind,subject,predicate,value_text,canonical_text,search_text,importance,confidence,sensitivity,status,user_locked,source_message_ids_json,extractor_version,slot_key,created_at,updated_at) "
                "VALUES('mem_091','primary','user_profile','preference','user','favorite_tea','улун','user prefers улун','чай улун',0.8,0.95,'normal','active',1,'[\"m_091_u\"]','0.9.1','pref.tea',?,?)",
                (ts, ts),
            )
            conn.commit()
        finally:
            conn.close()

        (profile / "settings.json").write_text(
            json.dumps(
                {
                    "schema_version": 1,
                    "settings": {
                        "interface_locale": "ru",
                        "personality": "default",
                        "voice_tts_enabled": False,
                        "memory_enabled": True,
                    },
                }
            ),
            encoding="utf-8",
        )
        (profile / "stt-terms.json").write_text(json.dumps({"Iris": ["ирис", "айрис"]}, ensure_ascii=False), encoding="utf-8")
        (profile / "tts-pronunciations.json").write_text(json.dumps({"Iris": "И+рис"}, ensure_ascii=False), encoding="utf-8")

        proc, client = start_core(core_exe, profile, mock_port, None)
        try:
            msgs = client.get("/timeline/messages?limit=10").json()["items"]
            assert any("0.9.1" in m["content"] for m in msgs), msgs
            mems = client.get("/memory?status=active").json()["items"]
            assert any(m["id"] == "mem_091" and m["value_text"] == "улун" for m in mems), mems
            eps = client.get("/episodes").json()["items"]
            assert any(e["id"] == "ep_091" for e in eps), eps
            stt = client.get("/settings/stt-terms").json()
            assert "Iris" in json.dumps(stt, ensure_ascii=False), stt
            bkp = client.post("/backups")
            assert bkp.status_code in (200, 201), bkp.text
            bkp_list = client.get("/backups").json()
            items = bkp_list if isinstance(bkp_list, list) else bkp_list.get("items", bkp_list.get("backups", []))
            assert len(items) >= 1
        finally:
            stop_core(proc, client)

        conn = sqlite3.connect(db_path)
        try:
            qc = conn.execute("PRAGMA quick_check").fetchone()[0]
            assert qc == "ok", f"PRAGMA quick_check failed: {qc}"
        finally:
            conn.close()
        return {"status": "passed", "quick_check": "ok"}


def check_cyrillic_and_catalog(core_exe: Path, mock_port: int) -> dict:
    print("[3/6] Model catalog validation & Cyrillic directory handling...")
    with tempfile.TemporaryDirectory(prefix="iris-rc3-cyr-") as tmp:
        profile = Path(tmp)
        cyr_models = profile / "Модели Ирис"
        cyr_models.mkdir(parents=True)
        e5_dir = cyr_models / "multilingual-e5-small"
        e5_dir.mkdir(parents=True)
        user_file = e5_dir / "model.onnx"
        user_file.write_bytes(b"corrupt-or-custom-user-bytes")
        proc, client = start_core(core_exe, profile, mock_port, cyr_models)
        try:
            models_resp = client.get("/models").json()
            assert "Модели Ирис" in str(models_resp.get("directory", "")), models_resp
            assert len(models_resp.get("models", [])) >= 3
            assert client.post("/models/../evil/install").status_code in (400, 404)
            assert client.delete("/models/nonexistent-pack").status_code == 404
            # Non-matching hash file must NOT be deleted by remove
            assert client.delete("/models/multilingual-e5-small").status_code == 200
            assert user_file.read_bytes() == b"corrupt-or-custom-user-bytes"
        finally:
            stop_core(proc, client)
        return {"status": "passed", "cyrillic_path": True, "corrupt_file_preserved": True}


def check_desktop_e2e(app_dir: Path) -> dict:
    print("[4/6] Desktop E2E lifecycle (Iris.exe + Core + WebView2 + Tray + Reopen)...")
    iris_exe = app_dir / "Iris.exe"
    with tempfile.TemporaryDirectory(prefix="iris-rc3-desk-") as tmp:
        wv_dir = str(Path(tmp) / "webview2")
        Path(tmp, "settings.json").write_text(
            json.dumps(
                {
                    "schema_version": 1,
                    "settings": {
                        "avatar_engine": "none",
                        "avatar_overlay_visible": False,
                        "voice_tts_enabled": False,
                        "fast_startup_enabled": True,
                    },
                }
            ),
            encoding="utf-8",
        )
        env = isolated_env(
            tmp,
            preserve_shell_paths=True,
            NEUROASIST_APP_DATA_DIR=tmp,
            WEBVIEW2_USER_DATA_FOLDER=wv_dir,
            IRIS_IPC_PIPE_NAME=r"\\.\pipe\iris-rc3-desk-" + uuid.uuid4().hex,
        )
        proc = subprocess.Popen([str(iris_exe)], cwd=str(app_dir), env=env)
        try:
            hwnd = None
            t0 = time.perf_counter()
            while time.perf_counter() - t0 < 20.0:
                if proc.poll() is not None:
                    raise RuntimeError(f"Iris.exe exited early: {proc.returncode}")
                tree = _snapshot_desktop_tree(proc.pid, wv_dir)
                if hwnd is None:
                    hwnd = find_hwnd_for_pid(proc.pid, "Iris")
                if tree["core"] and hwnd and len(tree["webview2"]) >= 3:
                    break
                time.sleep(0.1)
            open_tree = _snapshot_desktop_tree(proc.pid, wv_dir)
            assert len(open_tree["core"]) == 1, open_tree
            assert len(open_tree["webview2"]) >= 1, open_tree

            # Close main window to tray
            WM_CLOSE = 0x0010
            if hwnd:
                _user32.PostMessageW(hwnd, WM_CLOSE, 0, 0)
            time.sleep(8.0)
            tray_tree = _snapshot_desktop_tree(proc.pid, wv_dir)
            assert len(tray_tree["iris"]) == 1, "Iris shell exited on WM_CLOSE"
            assert len(tray_tree["core"]) == 1, "Core exited on WM_CLOSE"
            assert len(tray_tree["webview2"]) == 0, f"WebView2 leaked in tray: {len(tray_tree['webview2'])}"

            # Reopen main window
            subprocess.Popen([str(iris_exe)], cwd=str(app_dir), env=env)
            reopen_hwnd = None
            t1 = time.perf_counter()
            while time.perf_counter() - t1 < 15.0:
                reopen_hwnd = find_hwnd_for_pid(proc.pid, "Iris")
                if reopen_hwnd:
                    break
                time.sleep(0.05)
            assert reopen_hwnd is not None, "Main window did not reopen"
            time.sleep(2.0)
            reopen_tree = _snapshot_desktop_tree(proc.pid, wv_dir)
            assert len(reopen_tree["webview2"]) >= 1

            return {
                "status": "passed",
                "open_webview2": len(open_tree["webview2"]),
                "tray_webview2": len(tray_tree["webview2"]),
                "reopen_webview2": len(reopen_tree["webview2"]),
            }
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()
            time.sleep(1.5)
            leftover = _snapshot_desktop_tree(proc.pid, wv_dir)
            for group in leftover.values():
                for p in group:
                    subprocess.run(["taskkill", "/F", "/PID", str(p["pid"])], capture_output=True, timeout=5)


def check_coding_security(core_exe: Path, mock_port: int) -> dict:
    print("[5/6] Coding Agent security & boundaries...")
    with tempfile.TemporaryDirectory(prefix="iris-rc3-coding-") as tmp:
        profile = Path(tmp) / "profile"
        profile.mkdir()
        proj = Path(tmp) / "proj"
        proj.mkdir()
        (proj / "app.py").write_text("print('hi')\n", encoding="utf-8")
        (proj / ".env").write_text("SECRET=123\n", encoding="utf-8")
        (proj / "api_key.txt").write_text("sk-fake\n", encoding="utf-8")
        proc, client = start_core(core_exe, profile, mock_port, None)
        try:
            assert client.patch("/skills/plugins/coding-agent", json={"enabled": True}).status_code == 200
            img = client.get("/coding/image")
            assert img.status_code == 200
            # Traversal attempt in session/backup/coding
            assert client.delete("/backups/..%2Fsettings.json").status_code in (400, 404, 422)
            assert client.get("/coding/tasks/../../etc/passwd").status_code in (400, 404, 422)
            return {"status": "passed", "image_endpoint": img.status_code}
        finally:
            stop_core(proc, client)


def check_soak(core_exe: Path, mock_port: int, models_dir: Path | None, duration_s: int) -> dict:
    print(f"[6/6] Stability soak ({duration_s}s mixed workload)...")
    with tempfile.TemporaryDirectory(prefix="iris-rc3-soak-") as tmp:
        profile = Path(tmp)
        proc, client = start_core(core_exe, profile, mock_port, models_dir)
        try:
            session_id = client.post("/conversation/session").json()["session_id"]
            samples = []
            t_start = time.perf_counter()
            next_sample = t_start + 5.0
            i = 0
            while time.perf_counter() - t_start < duration_s:
                i += 1
                assert client.get("/status").status_code == 200
                assert client.get("/readiness?include_models=false").status_code == 200
                assert client.post(
                    "/chat",
                    json={"session_id": session_id, "message": f"Тестовое сообщение {i}"},
                ).status_code == 200
                assert client.get("/timeline/messages?limit=10").status_code == 200
                assert client.get("/memory?status=active").status_code == 200
                assert client.get("/episodes").status_code == 200
                if i % 5 == 0:
                    assert client.patch("/settings/runtime", json={"developer_mode_enabled": i % 10 == 0}).status_code == 200
                now = time.perf_counter()
                if now >= next_sample:
                    s = sample_pid(proc.pid) or {}
                    samples.append(
                        {
                            "t_s": round(now - t_start, 1),
                            "private_bytes_mb": s.get("private_bytes_mb"),
                            "working_set_mb": s.get("working_set_mb"),
                            "handles": s.get("handles"),
                        }
                    )
                    next_sample = now + 15.0
                time.sleep(0.25)

            assert len(samples) >= 2
            priv_drift = round(samples[-1]["private_bytes_mb"] - samples[0]["private_bytes_mb"], 2)
            handle_drift = samples[-1]["handles"] - samples[0]["handles"]
            assert priv_drift < 15.0, f"Memory leak suspected: {priv_drift} MiB drift"
            assert handle_drift < 50, f"Handle leak suspected: {handle_drift} handles drift"
            return {
                "status": "passed",
                "duration_s": duration_s,
                "iterations": i,
                "priv_start_mb": samples[0]["private_bytes_mb"],
                "priv_end_mb": samples[-1]["private_bytes_mb"],
                "priv_drift_mb": priv_drift,
                "handle_drift": handle_drift,
                "samples": samples,
            }
        finally:
            stop_core(proc, client)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app-dir", type=Path, required=True)
    parser.add_argument("--models-dir", type=Path, default=Path(r"D:\irisss\Iris-models"))
    parser.add_argument("--soak-seconds", type=int, default=60)
    parser.add_argument("--skip-desktop", action="store_true")
    parser.add_argument("--output", type=Path, default=None)
    args = parser.parse_args()

    app_dir = args.app_dir.resolve()
    core_exe = app_dir / "core" / "iris-core.exe"
    if not core_exe.is_file():
        print(f"Missing {core_exe}", file=sys.stderr)
        return 2

    srv, mock_port = make_mock_server()
    results: dict = {"timestamp": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()), "app_dir": str(app_dir)}
    try:
        results["load_unload_and_crash"] = check_load_unload_and_crash(
            core_exe, mock_port, args.models_dir.resolve()
        )
        results["upgrade_091_and_backup"] = check_backup_and_upgrade_091(core_exe, mock_port)
        results["cyrillic_and_catalog"] = check_cyrillic_and_catalog(core_exe, mock_port)
        if not args.skip_desktop:
            results["desktop_e2e"] = check_desktop_e2e(app_dir)
        results["coding_security"] = check_coding_security(core_exe, mock_port)
        results["soak"] = check_soak(core_exe, mock_port, args.models_dir.resolve(), args.soak_seconds)
    finally:
        srv.shutdown()
        srv.server_close()

    print("OK: check_iris_rc3_acceptance passed all assertions")
    if args.output:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(json.dumps(results, indent=2, ensure_ascii=False), encoding="utf-8")
    else:
        print(json.dumps(results, indent=2, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
