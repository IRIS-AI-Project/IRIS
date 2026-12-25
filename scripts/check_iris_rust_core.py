"""Exercise Rust and Python cores on disposable profiles with a local LLM server."""
import argparse
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import time
import uuid

import httpx
import psutil

ROOT = Path(__file__).resolve().parents[1]


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def isolated_environment(profile):
    env = os.environ.copy()
    for key in list(env):
        if key.upper().endswith("_PROXY") or key.startswith(("NEUROASIST_", "DEEPSEEK_", "VOICE_", "SEMANTIC_")):
            del env[key]
    env.update({
        "NEUROASIST_APP_DATA_DIR": str(profile),
        "IRIS_IPC_PIPE_NAME": r"\\.\pipe\iris-contract-" + uuid.uuid4().hex,
        "SQLITE_PATH": str(profile / "data/neuroasist.sqlite3"),
        "VOICE_AUDIO_DIR": str(profile / "audio"),
        "SEMANTIC_RETRIEVAL_ENABLED": "false",
        "VOICE_PRELOAD_STT_MODEL": "false",
        "VOICE_PRELOAD_TTS_MODEL": "false",
        "VOICE_TTS_ENABLED": "false",
        "NEUROASIST_SAFE_MODE": "1",
        "LOG_TO_FILE": "false",
        "NO_PROXY": "127.0.0.1,localhost",
    })
    return env


def process_tree(process):
    root = psutil.Process(process.pid)
    return [root, *root.children(recursive=True)]


def stop_process(process):
    try:
        children = process_tree(process)
    except psutil.NoSuchProcess:
        children = []
    for child in reversed(children):
        try:
            child.terminate()
        except psutil.NoSuchProcess:
            pass
    _, alive = psutil.wait_procs(children, timeout=5)
    for child in alive:
        child.kill()
    process.wait(timeout=5)


def wait_ready(process, url, headers=None):
    with httpx.Client(trust_env=False, timeout=1) as client:
        for _ in range(120):
            if process.poll() is not None:
                raise RuntimeError(f"Core exited with code {process.returncode}")
            try:
                if client.get(url + "/status", headers=headers).status_code == 200:
                    return
            except httpx.TransportError:
                pass
            time.sleep(0.25)
    raise TimeoutError("Core did not become ready")


def resource_sample(process, seconds=5):
    time.sleep(3)
    members = process_tree(process)
    before = {member.pid: sum(member.cpu_times()[:2]) for member in members}
    time.sleep(seconds)
    members = process_tree(process)
    cpu = sum(sum(member.cpu_times()[:2]) - before.get(member.pid, 0) for member in members)
    private = sum(member.memory_info().private for member in members)
    pids = ",".join(str(member.pid) for member in members)
    command = (
        "Get-CimInstance Win32_PerfFormattedData_PerfProc_Process | "
        f"Where-Object {{ $_.IDProcess -in @({pids}) }} | "
        "Measure-Object -Property WorkingSetPrivate -Sum | Select-Object -ExpandProperty Sum"
    )
    working_set = int(subprocess.check_output(["powershell", "-NoProfile", "-Command", command], text=True).strip())
    return {
        "private_mib": round(private / 1024**2, 2),
        "private_working_set_mib": round(working_set / 1024**2, 2),
        "cpu_percent_one_core": round(cpu / seconds * 100, 2),
        "threads": sum(member.num_threads() for member in members),
        "processes": len(members),
    }


def benchmark_python(profile):
    port = free_port()
    process = subprocess.Popen(
        [sys.executable, "-m", "uvicorn", "apps.backend.main:app", "--host", "127.0.0.1", "--port", str(port), "--no-access-log"],
        cwd=ROOT, env=isolated_environment(profile), stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )
    try:
        wait_ready(process, f"http://127.0.0.1:{port}")
        return resource_sample(process)
    finally:
        stop_process(process)


from contextlib import closing, contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import hashlib
import shutil
import sqlite3
import tempfile
import threading
from urllib.parse import quote

sys.path.insert(0, str(ROOT))

PYTHON_SERVER = """
import sys, threading
from apps.backend.app.core.config import configure_runtime_credentials
configure_runtime_credentials(deepseek_api_key="fixture-key", coding_api_key=None)
from apps.backend.main import app
import uvicorn
server = uvicorn.Server(uvicorn.Config(app, host="127.0.0.1", port=int(sys.argv[1]), log_level="error"))
def stop_on_eof():
    sys.stdin.buffer.read()
    server.should_exit = True
threading.Thread(target=stop_on_eof, daemon=True).start()
server.run()
"""


class FixtureProvider(BaseHTTPRequestHandler):
    def log_message(self, format, *args):
        pass

    def do_DELETE(self):
        self.server.deleted_file = self.path
        self.send_response(204)
        self.end_headers()

    def do_POST(self):
        if self.path == "/files":
            payload = self.rfile.read(int(self.headers["Content-Length"]))
            assert b"rich_layout_recognition" in payload and b"test-file" in payload
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(b'{"id":"file-test"}')
            return
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        messages = request.get("messages", [])
        self.server.last_messages = messages
        user = next((str(message.get("content", "")) for message in reversed(messages) if message.get("role") == "user"), "")
        if "fixture-fail" in user:
            self.send_error(500)
            return
        if request.get("stream"):
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            parts = ["[[avatar emotion=happy gesture=auto intensity=1.0]]", "Fixture ", "reply."]
            if "fixture-slow" in user:
                parts += [" more"] * 100
            try:
                for part in parts:
                    self.send_event({"id": "fixture", "object": "chat.completion.chunk", "model": "deepseek-flash",
                                     "choices": [{"index": 0, "delta": {"content": part}, "finish_reason": None}]})
                    if "fixture-slow" in user:
                        time.sleep(0.05)
                self.send_event({"id": "fixture", "object": "chat.completion.chunk", "model": "deepseek-flash",
                                 "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
                                 "usage": {"prompt_tokens": 10, "completion_tokens": 4, "total_tokens": 14}})
                self.wfile.write(b"data: [DONE]\n\n")
                self.wfile.flush()
            except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
                pass
        else:
            body = json.dumps({
                "id": "fixture", "object": "chat.completion", "created": 1, "model": "deepseek-flash",
                "choices": [{"index": 0, "message": {"role": "assistant", "content": json.dumps(
                    {"reply": "Fixture reply.", "emotion": "happy", "intent": "casual_chat",
                     "memory_candidates": [{"kind": "preference", "subject": "user", "predicate": "likes",
                        "value_text": "калина", "confidence": 0.96, "importance": 0.8, "sensitivity": "normal"}]
                     if "калина" in user else []}, ensure_ascii=False)},
                             "finish_reason": "stop"}],
                "usage": {"prompt_tokens": 10, "completion_tokens": 4, "total_tokens": 14},
            }).encode()
            if "editor-fixture" in user:
                body = json.dumps({"choices": [{"message": {"content": json.dumps({"text": "edited"})},
                                               "finish_reason": "stop"}]}).encode()
            tools = request.get("tools", [])
            if tools and tools[0].get("type") == "function":
                spec = tools[0]["function"]
                params = {name: field["enum"][0] for name, field in spec["parameters"]["properties"].items()}
                call = {"id": "test-call", "type": "function",
                        "function": {"name": spec["name"], "arguments": json.dumps(params)}}
                body = json.dumps({"choices": [{"message": {"role": "assistant", "content": None,
                                   "tool_calls": [call]}, "finish_reason": "tool_calls"}]}).encode()
            if tools and tools[0].get("type") == "deepseek_web_search":
                body = json.dumps({"choices": [{"message": {"role": "assistant",
                    "content": "[[avatar emotion=happy gesture=auto intensity=1.0]] Local result.",
                    "annotations": [{"type": "url_citation", "url_citation": {"url": "https://example.invalid/"}}]},
                    "finish_reason": "stop"}]}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    def send_event(self, value):
        self.wfile.write(b"data: " + json.dumps(value).encode() + b"\n\n")
        self.wfile.flush()


@contextmanager
def local_provider():
    server = ThreadingHTTPServer(("127.0.0.1", 0), FixtureProvider)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        yield f"http://127.0.0.1:{server.server_port}"
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=5)


def initialize_profile(profile):
    from apps.backend.app.storage.backups import snapshot_database
    from apps.backend.app.storage.timeline import TimelineStore

    profile.mkdir()
    database = profile / "data/neuroasist.sqlite3"
    snapshot_database(ROOT / "tests/fixtures/v0.4.1-history.sqlite3", database)
    TimelineStore(database).init_db()
    settings = {"schema_version": 1, "settings": {
        "interface_locale": "ru", "web_search_enabled": False, "weather_enabled": False,
        "news_enabled": False, "memory_enabled": False, "voice_preparation_mode": "ask",
    }}
    (profile / "settings.json").write_text(json.dumps(settings), encoding="utf-8")
    return database


def database_state(database):
    with closing(sqlite3.connect(database.resolve().as_uri() + "?mode=ro", uri=True)) as connection:
        assert connection.execute("PRAGMA quick_check").fetchone()[0] == "ok"
        rows = connection.execute(
            "SELECT id, role, content, turn_id, reply_to_message_id FROM conversation_messages ORDER BY sequence_no"
        ).fetchall()
        return rows


@contextmanager
def running_core(kind, profile, provider, binary=None, allow_crash=False, semantic=False, coding_fixture=None):
    port = free_port()
    token = "local-contract-fixture"
    env = isolated_environment(profile)
    env.update({"NEUROASIST_DESKTOP_TOKEN": token, "DEEPSEEK_BASE_URL": provider})
    if coding_fixture:
        env["PATH"] = str(coding_fixture)
        env["CODING_ALLOWED_PROJECT_ROOTS"] = ""
    if semantic:
        env["SEMANTIC_RETRIEVAL_ENABLED"] = "true"
    if kind == "rust":
        env.update({"NEUROASIST_PORT": str(port), "NEUROASIST_CREDENTIALS_STDIN": "1"})
        command = [str(binary)]
    else:
        command = [sys.executable, "-c", PYTHON_SERVER, str(port)]
    process = subprocess.Popen(command, cwd=ROOT, env=env, stdin=subprocess.PIPE,
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    if kind == "rust":
        credentials = {"deepseek_api_key": "fixture-key"}
        if coding_fixture:
            credentials["coding_api_key"] = "coding-fixture"
        process.stdin.write(json.dumps(credentials).encode() + b"\n")
        process.stdin.close()
    headers = {"x-neuroasist-token": token}
    url = f"http://127.0.0.1:{port}"
    try:
        wait_ready(process, url, headers)
        with httpx.Client(base_url=url, headers=headers, trust_env=False, timeout=30) as client:
            yield client, process, url, token
    finally:
        if process.poll() is None:
            if kind == "rust":
                try:
                    httpx.post(url + "/internal/shutdown", headers=headers, timeout=3, trust_env=False)
                except httpx.TransportError:
                    pass
            else:
                process.stdin.close()
            try:
                process.wait(timeout=8)
            except subprocess.TimeoutExpired:
                stop_process(process)
                if kind == "rust":
                    raise AssertionError("Rust did not exit after shutdown")
        if process.returncode not in (0, None) and not allow_crash:
            raise RuntimeError(f"{kind} core exited with code {process.returncode}")


def checked_json(client, method, path, expected=200, **kwargs):
    response = client.request(method, path, **kwargs)
    assert response.status_code == expected, f"{method} {path}: {response.status_code} {response.text[:400]}"
    return response.json()


def check_contract(client):
    fixture = json.loads((ROOT / "tests/fixtures/iris-python-contracts.json").read_text(encoding="utf-8"))
    status = checked_json(client, "GET", "/status")
    assert status["version"] == (ROOT / "VERSION").read_text().strip()
    for key in ("app_name", "backend", "llm_provider", "llm_model", "database"):
        assert status[key] == fixture["/status"]["body"][key], key
    settings = checked_json(client, "GET", "/settings/public")
    assert set(fixture["/settings/public"]["body"]) <= set(settings)
    assert settings["interface_locale"] == "ru"
    assert "deepseek_api_key" not in settings
    assert client.get("/status", headers={"x-neuroasist-token": "wrong"}).status_code == 401
    assert client.post("/chat", json={"message": ""}).status_code == 422


def check_writer_exclusion(profile, binary, provider):
    from apps.backend.app.storage.profile_writer import profile_writer

    env = isolated_environment(profile)
    env.update({"NEUROASIST_DESKTOP_TOKEN": "fixture", "NEUROASIST_PORT": str(free_port()),
                "DEEPSEEK_BASE_URL": provider})
    with profile_writer(profile):
        blocked = subprocess.run([str(binary)], cwd=ROOT, env=env, capture_output=True, timeout=15)
        assert blocked.returncode != 0, "Rust acquired a profile already owned by Python"


def check_sqlite_exclusion(database):
    with closing(sqlite3.connect(database, timeout=0, isolation_level=None)) as connection:
        try:
            connection.execute("BEGIN IMMEDIATE")
        except sqlite3.OperationalError as error:
            assert error.sqlite_errorcode in (sqlite3.SQLITE_BUSY, sqlite3.SQLITE_LOCKED)
        else:
            connection.rollback()
            raise AssertionError("An uncooperative SQLite writer acquired the profile")


def check_invalid_backup(profile, database):
    from apps.backend.app.storage.backups import BackupService
    from apps.backend.app.storage.recovery import restore_archive

    invalid_name = "neuroasist-20000101T000000Z.zip"
    invalid = profile / "backups" / invalid_name
    invalid.write_bytes(b"invalid archive fixture")
    protected = (database, profile / "settings.json")
    before = [hashlib.sha256(path.read_bytes()).digest() for path in protected]
    service = BackupService(profile / "backups", database, profile / "settings.json")
    try:
        service.validate(invalid, profile.parent / "invalid-validation")
    except ValueError:
        pass
    else:
        raise AssertionError("Corrupt archive validated")
    try:
        restore_archive(profile, invalid_name)
    except ValueError:
        pass
    else:
        raise AssertionError("Corrupt archive restored")
    assert before == [hashlib.sha256(path.read_bytes()).digest() for path in protected]


def check_crash_recovery(profile, provider, binary, session):
    from websockets.sync.client import connect

    with running_core("rust", profile, provider, binary, allow_crash=True) as (client, process, url, token):
        address = url.replace("http://", "ws://") + f"/ws/voice/{quote(session)}?version=1&token={quote(token)}"
        with connect(address, proxy=None, open_timeout=10, close_timeout=3) as socket:
            turn = checked_json(client, "POST", "/chat/live", json={
                "session_id": session, "message": "fixture-slow-crash",
            })
            for _ in range(100):
                if json.loads(socket.recv(timeout=10))["type"] == "voice.text.delta":
                    break
            else:
                raise AssertionError("Crash fixture did not begin streaming")
            process.kill()
            process.wait(timeout=5)
    with running_core("rust", profile, provider, binary) as (client, _, _, _):
        history = checked_json(client, "GET", "/timeline/messages", params={"session_id": session, "limit": 200})
        messages = {message["id"]: message for message in history["items"]}
        assistant = messages[turn["assistant_message_id"]]
        assert assistant["status"] == "interrupted"
        assert assistant["reply_to_message_id"] == turn["message_id"]
        reply = checked_json(client, "POST", "/chat", json={"session_id": session, "message": "fixture-recovered"})
        assert reply["status"] == "completed"


def check_events(client, url, token, session):
    from websockets.sync.client import connect

    address = url.replace("http://", "ws://") + f"/ws/events?token={quote(token)}"
    with connect(address, open_timeout=10, close_timeout=3, proxy=None) as socket:
        first = json.loads(socket.recv(timeout=10))
        assert first["type"] == "backend.status"
        checked_json(client, "POST", "/chat", json={"session_id": session, "message": "fixture-events"})
        types = []
        for _ in range(100):
            event = json.loads(socket.recv(timeout=10))
            assert {"id", "type", "level", "message", "created_at", "metadata"} <= set(event)
            types.append(event["type"])
            if event["type"] == "chat.completed":
                break
        assert "chat.started" in types and types[-1] == "chat.completed", types


def check_stream(client, url, token, session):
    from websockets.sync.client import connect

    with connect(url.replace("http://", "ws://") + f"/ws/voice/{quote(session)}?version=1&token={quote(token)}",
                 open_timeout=10, close_timeout=3, proxy=None) as socket:
        result = checked_json(client, "POST", "/chat/live", json={"session_id": session, "message": "fixture-stream"})
        deltas = []
        for _ in range(100):
            event = json.loads(socket.recv(timeout=10))
            if event["type"] == "voice.text.delta":
                deltas.append(event["delta"])
            if event["type"] == "voice.text.completed":
                break
        else:
            raise AssertionError("Stream did not complete")
        assert "".join(deltas) == "Fixture reply.", deltas
        assert result["session_id"] == session
        history = checked_json(client, "GET", "/timeline/messages", params={"session_id": session, "limit": 200})
        messages = {message["id"]: message for message in history["items"]}
        assert messages[result["assistant_message_id"]]["reply_to_message_id"] == result["message_id"]
        assert messages[result["assistant_message_id"]]["turn_id"] == result["turn_id"]
        checked_json(client, "POST", "/chat/live", json={"session_id": session, "message": "fixture-slow"})
        for _ in range(100):
            event = json.loads(socket.recv(timeout=10))
            if event["type"] == "voice.text.delta":
                break
        else:
            raise AssertionError("Slow stream did not start")
        checked_json(client, "POST", "/voice/interrupt", json={"session_id": session})
        for _ in range(100):
            event = json.loads(socket.recv(timeout=10))
            if event["type"] in ("voice.cancelled", "voice.interrupted", "voice.text.cancelled", "voice.utterance.cancelled", "voice.ended"):
                break
        else:
            raise AssertionError("Stream cancellation was not reported")


def check_integration(binary):
    with tempfile.TemporaryDirectory(prefix="core-check-", dir=ROOT / ".venv") as temporary:
        root = Path(temporary)
        profile = root / "profile"
        database = initialize_profile(profile)
        original = database_state(database)
        assert original, "Legacy fixture has no imported messages"
        with local_provider() as provider:
            check_writer_exclusion(profile, binary, provider)
            with running_core("rust", profile, provider, binary) as (client, process, url, token):
                from apps.backend.app.storage.profile_writer import profile_writer
                try:
                    with profile_writer(profile):
                        raise AssertionError("Python acquired a profile already owned by Rust")
                except RuntimeError as error:
                    assert "Профиль" in str(error)
                check_sqlite_exclusion(database)
                check_contract(client)
                session = checked_json(client, "POST", "/conversation/session")["session_id"]
                check_events(client, url, token, session)
                sample = resource_sample(process)
                response = checked_json(client, "POST", "/chat", json={
                    "session_id": session, "message": "fixture-hello", "client_message_id": "fixture-id",
                })
                assert response["reply"] == "Fixture reply."
                replay = checked_json(client, "POST", "/chat", json={
                    "session_id": session, "message": "fixture-hello", "client_message_id": "fixture-id",
                })
                assert replay["message_id"] == response["message_id"]
                checked_json(client, "POST", "/chat", expected=502,
                             json={"session_id": session, "message": "fixture-fail"})
                check_stream(client, url, token, session)
                assert checked_json(client, "POST", "/voice/mute", json={"muted": True})["muted"]
                checked_json(client, "PATCH", "/settings/runtime", json={"interface_locale": "en"})
                assert checked_json(client, "GET", "/voice/state")["muted"]
                backup = checked_json(client, "POST", "/backups", expected=201)
                samples = []
                for batch in range(2):
                    for index in range(12):
                        checked_json(client, "POST", "/chat", json={
                            "session_id": session, "message": f"fixture-repeat-{batch}-{index}",
                        })
                    samples.append(resource_sample(process, seconds=2))
                assert samples[1]["threads"] <= samples[0]["threads"] + 4, samples
                assert samples[1]["private_mib"] <= samples[0]["private_mib"] + 32, samples
                reset = checked_json(client, "POST", "/conversation/session/reset")
                assert reset["session_id"] != session
                checked_json(client, "POST", "/chat", expected=409,
                             json={"session_id": session, "message": "fixture-stale"})
            with running_core("rust", profile, provider, binary) as (client, _, _, _):
                assert checked_json(client, "GET", "/voice/state")["muted"]
                assert not checked_json(client, "POST", "/voice/mute", json={"muted": False})["muted"]
            rows = database_state(database)
            assert rows[:len(original)] == original, "Legacy messages changed"
            by_id = {row[0]: row for row in rows}
            assert by_id[response["assistant_message_id"]][4] == response["message_id"]
            assert by_id[response["assistant_message_id"]][3] == by_id[response["message_id"]][3]
            with closing(sqlite3.connect(database)) as connection:
                matches = connection.execute(
                    "SELECT message_id FROM timeline_message_fts WHERE timeline_message_fts MATCH ?", ('"fixture"',)
                ).fetchall()
                assert matches, "Rust writes were not indexed"
            with running_core("python", profile, provider) as (client, _, _, _):
                history = checked_json(client, "GET", "/timeline/messages?limit=200")
                assert any(item["id"] == response["assistant_message_id"] for item in history["items"])
            from apps.backend.app.storage.backups import BackupService
            from apps.backend.app.storage.recovery import restore_archive
            service = BackupService(profile / "backups", database, profile / "settings.json")
            archive = service.path_for(backup["name"])
            service.validate(archive, root / "validated")
            check_invalid_backup(profile, database)
            restore_archive(profile, backup["name"])
            restored = database_state(database)
            assert len(restored) < len(rows), "Restore did not roll back subsequent writes"
            with running_core("python", profile, provider) as (client, _, _, _):
                settings = checked_json(client, "GET", "/settings/public")
                assert settings["interface_locale"] == "en"
                history = checked_json(client, "GET", "/timeline/messages?limit=200")
                assert any(item["id"] == response["assistant_message_id"] for item in history["items"])
                legacy_reply = checked_json(client, "POST", "/chat", json={
                    "session_id": session, "message": "fixture-python",
                })
                assert legacy_reply["reply"] == "Fixture reply."
            with running_core("rust", profile, provider, binary) as (client, _, _, _):
                history = checked_json(client, "GET", "/timeline/messages?limit=200")
                assert any(item["id"] == legacy_reply["assistant_message_id"] for item in history["items"])
            check_crash_recovery(profile, provider, binary, session)
            corrupt = root / "corrupt"
            shutil.copytree(profile, corrupt)
            broken = corrupt / "data/neuroasist.sqlite3"
            broken.write_bytes(b"invalid sqlite fixture")
            before = hashlib.sha256(broken.read_bytes()).digest()
            env = isolated_environment(corrupt)
            env.update({"NEUROASIST_DESKTOP_TOKEN": "fixture", "NEUROASIST_PORT": str(free_port())})
            failed = subprocess.run([str(binary)], cwd=ROOT, env=env, capture_output=True, timeout=10)
            assert failed.returncode != 0, "Corrupt database was accepted"
            assert hashlib.sha256(broken.read_bytes()).digest() == before, "Corrupt database was modified"
            return {"rust_idle": sample, "rust_after_turns": samples, "legacy_rows": len(original),
                    "restored_rows": len(restored), "checks": "passed"}

if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--python-benchmark", action="store_true")
    parser.add_argument("--rust-binary", type=Path)
    args = parser.parse_args()
    if args.python_benchmark:
        print(json.dumps(benchmark_python(ROOT / ".venv" / "benchmark-profile"), indent=2))
    elif args.rust_binary:
        print(json.dumps(check_integration(args.rust_binary.resolve()), indent=2))
    else:
        parser.error("Specify --rust-binary or --python-benchmark")
