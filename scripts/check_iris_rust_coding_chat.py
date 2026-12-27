"""Exercise coding chat, draining and stopping with disposable local fixtures."""
import argparse
from contextlib import closing
import io
import json
import os
from pathlib import Path
import subprocess
import sqlite3
import tempfile
import threading
import time
from unittest.mock import patch

import check_iris_rust_core as base


def wait_for(check, seconds=15):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        value = check()
        if value:
            return value
        time.sleep(0.05)
    raise AssertionError("Timed out waiting for fixture")


class Provider(base.FixtureProvider):
    def do_POST(self):
        body = self.rfile.read(int(self.headers["Content-Length"]))
        request = json.loads(body)
        if "You are the Coding Agent" not in request["messages"][0]["content"]:
            self.rfile = io.BytesIO(body)
            return super().do_POST()
        objective = json.loads(request["messages"][1]["content"])["objective"]
        marker = "waitfixture" if "waitfixture" in objective else "stopfixture"
        self.server.started[marker].set()
        self.server.release[marker].wait(20)
        answer = {"action": "wait_for_input", "question": "Fixture question"}
        try:
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(json.dumps({"choices": [{"message": {
                "content": json.dumps(answer)}, "finish_reason": "stop"}]}).encode())
        except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
            pass


def check_missing_key(root, docker, server, binary):
    profile = root / "no-key-profile"
    database = base.initialize_profile(profile)
    (profile / "settings.json").write_text(json.dumps({
        "schema_version": 1, "settings": {
            "skill_plugins": {"coding-agent": True}, "coding_auto_delegate": True,
            "web_search_enabled": False, "weather_enabled": False, "news_enabled": False,
            "memory_enabled": False,
        }}), encoding="utf-8")
    task = "a" * 32
    with closing(sqlite3.connect(database)) as db, db:
        db.execute("""INSERT INTO coding_tasks
            (id,objective,model,project_root,workspace_name,status,created_at,updated_at)
            VALUES (?, 'fixture', 'deepseek-flash', '', 'fixture', 'pending', datetime('now'), datetime('now'))""", (task,))
        db.execute("""INSERT INTO background_jobs
            (id,type,status,payload_json,idempotency_key,available_at,created_at,updated_at)
            VALUES (?, 'coding_task', 'pending', ?, ?, datetime('now'), datetime('now'), datetime('now'))""",
                   ("b" * 32, json.dumps({"task_id": task}), "coding-task:" + task))
    # No coding credential is passed. Restrict PATH to the fake executable.
    with patch.dict(os.environ, {"PATH": str(root), "DOCKER_CLI": str(docker)}):
        with base.running_core("rust", profile, f"http://127.0.0.1:{server.server_port}",
                               binary) as (client, *_):
            def api(method, path, **kwargs):
                return base.checked_json(client, method, path, **kwargs)

            plugin = "/skills/plugins/coding-agent"
            time.sleep(0.3)
            assert api("GET", "/coding/tasks/" + task)["status"] == "pending"
            assert client.post("/coding/tasks", json={"objective": "write code"}).status_code == 409
            assert client.patch(plugin, json={"enabled": False, "when_active": "wait"}).status_code == 409
            stopped = api("PATCH", plugin, json={"enabled": False, "when_active": "stop"})
            assert not stopped["enabled"]
            api("PATCH", plugin, json={"enabled": True})
            assert api("GET", "/coding/tasks/" + task)["status"] == "cancelled"
            session = api("POST", "/conversation/session")["session_id"]
            denied = api("POST", "/chat", json={"session_id": session,
                "message": "Передай Coding Agent задачу написать скрипт"})
            assert "не передана" in denied["reply"]


def run(binary):
    with tempfile.TemporaryDirectory(prefix="iris-coding-chat-") as directory, \
            base.ThreadingHTTPServer(("127.0.0.1", 0), Provider) as server:
        root = Path(directory)
        source = root / "fake.rs"
        source.write_text(r'''
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    assert!(args == ["image", "inspect", "neuroasist-coding:1.0.0"],
        "Unexpected Docker invocation: {:?}", args);
}
''', encoding="utf-8")
        docker = root / "docker.exe"
        subprocess.run(["rustc", str(source), "-o", str(docker)], check=True)
        profile = root / "profile"
        base.initialize_profile(profile)
        (profile / "settings.json").write_text(json.dumps({
            "schema_version": 1, "settings": {
                "skill_plugins": {"coding-agent": True}, "coding_auto_delegate": True,
                "web_search_enabled": False, "weather_enabled": False, "news_enabled": False,
                "memory_enabled": False,
            }}), encoding="utf-8")
        server.started = {k: threading.Event() for k in ("waitfixture", "stopfixture")}
        server.release = {k: threading.Event() for k in server.started}
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            with patch.dict(os.environ, {"DOCKER_CLI": str(docker)}):
                with base.running_core("rust", profile, f"http://127.0.0.1:{server.server_port}",
                                       binary, coding_fixture=root) as (client, *_):
                    def api(method, path, **kwargs):
                        return base.checked_json(client, method, path, **kwargs)

                    session = api("POST", "/conversation/session")["session_id"]

                    def chat(message):
                        return api("POST", "/chat", json={"session_id": session, "message": message})

                    def task_status(task_id):
                        return api("GET", "/coding/tasks/" + task_id)["status"]

                    plugin = "/skills/plugins/coding-agent"
                    assert api("GET", "/skills")["plugins"]["coding-agent"]["enabled"]
                    api("PATCH", "/settings/runtime", json={"coding_auto_delegate": False})
                    assert chat("Напиши функцию на Python")["reply"] == "Fixture reply."
                    assert "не передана" in chat("Передай Coding Agent задачу написать скрипт")["reply"]
                    assert api("GET", "/coding/tasks") == []
                    api("PATCH", "/settings/runtime", json={"coding_auto_delegate": True})
                    api("PATCH", plugin, json={"enabled": False})
                    assert chat("Напиши функцию на Python")["reply"] == "Fixture reply."
                    assert "не передана" in chat("Передай Coding Agent задачу написать скрипт")["reply"]
                    api("PATCH", plugin, json={"enabled": True})
                    assert chat("Напиши код подтверждения")["reply"] == "Fixture reply."
                    assert api("GET", "/coding/tasks") == []
                    turn = chat("Передай Coding Agent задачу написать скрипт waitfixture")
                    history = api("GET", "/timeline/messages", params={"session_id": session})["items"]
                    saved = next(m for m in history if m["id"] == turn["assistant_message_id"])
                    task = saved["metadata"]["coding_task_id"]
                    assert server.started["waitfixture"].wait(10)
                    assert task_status(task) == "running"
                    status = chat("Статус задачи Coding Agent")
                    assert "выполняется" in status["reply"], status
                    waiting = api("PATCH", plugin, json={"enabled": False, "when_active": "wait"})
                    assert waiting == api("GET", "/skills")["plugins"]["coding-agent"]
                    assert waiting["disabling"] and waiting["disabling_mode"] == "wait"
                    assert client.post("/coding/tasks", json={"objective": "write code"}).status_code == 409
                    denied = chat("Передай Coding Agent задачу написать скрипт")
                    assert "не передана" in denied["reply"], denied
                    server.release["waitfixture"].set()
                    wait_for(lambda: not api("GET", "/skills")["plugins"]["coding-agent"]["enabled"])
                    assert not api("GET", "/skills")["plugins"]["coding-agent"]["disabling"]

                    api("PATCH", plugin, json={"enabled": True})
                    assert task_status(task) == "waiting_for_input"
                    turn = chat("Передай Coding Agent задачу написать скрипт stopfixture")
                    history = api("GET", "/timeline/messages", params={"session_id": session})["items"]
                    task = next(m for m in history if m["id"] == turn["assistant_message_id"])["metadata"]["coding_task_id"]
                    assert server.started["stopfixture"].wait(10)
                    stopped = api("PATCH", plugin, json={"enabled": False, "when_active": "stop"})
                    assert stopped == api("GET", "/skills")["plugins"]["coding-agent"]
                    assert not stopped["enabled"]
                    server.release["stopfixture"].set()
                    api("PATCH", plugin, json={"enabled": True})
                    wait_for(lambda: task_status(task) == "cancelled")
                    server.started["stopfixture"].clear()
                    server.release["stopfixture"].clear()
                    # The prior waiting task remains saved. Use a fresh session
                    # so a chat stop has exactly one unambiguous active task.
                    session = api("POST", "/conversation/session")["session_id"]
                    turn = chat("Передай Coding Agent задачу написать скрипт stopfixture")
                    history = api("GET", "/timeline/messages", params={"session_id": session})["items"]
                    task = next(m for m in history if m["id"] == turn["assistant_message_id"])["metadata"]["coding_task_id"]
                    assert server.started["stopfixture"].wait(10)
                    stop = chat("Останови Coding Agent")
                    assert "остановку" in stop["reply"], stop
                    wait_for(lambda: task_status(task) == "cancelled")
                    server.release["stopfixture"].set()
                check_missing_key(root, docker, server, binary)
        finally:
            for event in server.release.values():
                event.set()
            server.shutdown()
            thread.join(timeout=5)
    print("Coding chat delegation, status, wait and stop OK (fake Docker only)")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", type=Path, default=base.ROOT / "apps/iris-core/target/debug/iris-core.exe")
    run(parser.parse_args().binary.resolve())
