"""Exercise skills against a real Rust Core, disposable profile and loopback provider."""
import argparse
import io
import json
from pathlib import Path
import tempfile
import threading
from urllib.parse import quote

from websockets.sync.client import connect

import check_iris_rust_core as base


class Provider(base.FixtureProvider):
    def do_POST(self):
        data = self.rfile.read(int(self.headers["Content-Length"]))
        request = json.loads(data)
        self.server.requests.append(request)
        messages = request["messages"]
        user = next(m["content"] for m in reversed(messages) if m["role"] == "user")
        if "потерянный ответ" in user and messages[-1]["role"] == "tool":
            self.send_error(503)
            return
        if request.get("tools") and "лишний параметр" in user:
            spec = request["tools"][0]["function"]
            arguments = {k: v["enum"][0] for k, v in spec["parameters"]["properties"].items()}
            arguments["extra"] = "denied"
            call = {"type": "function", "id": "test-call",
                    "function": {"name": spec["name"], "arguments": json.dumps(arguments)}}
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(json.dumps({"choices": [{"finish_reason": "tool_calls",
                "message": {"role": "assistant", "tool_calls": [call]}}]}).encode())
            return
        self.rfile = io.BytesIO(data)
        super().do_POST()


def check(client, url, token, server):
    def api(method, path, **kwargs):
        return base.checked_json(client, method, path, **kwargs)

    session = api("POST", "/conversation/session")["session_id"]

    def chat(message, live=False, **fields):
        return api("POST", "/chat/live" if live else "/chat",
                   json={"session_id": session, "message": message, **fields})

    def reminders():
        return api("GET", "/reminders")["items"]

    editor = "/skills/text-editor"
    revision = api("PATCH", editor, json={"enabled": True})["revision"]
    assert api("GET", "/skills")["text_editor"]["enabled"]
    handoff = chat("Переведи выделенный текст на английский")
    assert handoff["status"] == "editor" and handoff["editor_intent"]["source"] == "selection"
    assert handoff["editor_revision"] == revision
    api("PUT", editor + "/presence/5cf1c3e6-f10b-4840-9479-9fb5bb69565c",
        json={"revision": revision, "has_draft": True, "pending_source": False})

    ws = url.replace("http://", "ws://")
    with connect(f"{ws}/ws/voice/{quote(session)}?version=1&token={quote(token)}", proxy=None) as voice:
        assert chat("Сократи черновик", True)["editor_intent"]["source"] == "draft"
        assert not server.requests, "Editor handoffs must not start a conversation request"
        text = "Ирис, напомни мне через пять минут позвонить Ане"
        turn = chat(text, True, client_message_id="spoken-reminder")
        deltas = []
        for _ in range(50):
            event = json.loads(voice.recv(timeout=10))
            if event["type"] == "voice.text.delta":
                deltas.append(event["delta"])
            if event["type"] == "voice.text.completed":
                break
        assert "".join(deltas) == "Fixture reply.", deltas
        before, after = server.requests[-2:]
        assert not before["stream"] and "stream_options" not in before
        assert before["tools"][0]["function"]["name"] == "create_reminder"
        assert after["stream"] and "tools" not in after and "response_format" not in after
        tool = after["messages"][-1]
        assert tool["role"] == "tool" and tool["tool_call_id"] == "test-call"
        receipt = json.loads(tool["content"])
        assert receipt["status"] == "scheduled"
        assert receipt["due_local"].endswith(receipt["timezone_label"])
        assert chat(text, True, client_message_id="spoken-reminder")["replayed"]
        assert [r["title"] for r in reminders()] == ["позвонить Ане"]
        history = api("GET", "/timeline/messages", params={"session_id": session})
        saved = next(m for m in history["items"] if m["id"] == turn["assistant_message_id"])
        assert saved["metadata"]["skill"]["status"] == "scheduled"
        with connect(f"{ws}/ws/events?token={quote(token)}", proxy=None) as events:
            assert json.loads(events.recv(timeout=10))["type"] == "backend.status"
            chat("Ирис, запусти калькулятор", True)
            for _ in range(50):
                event = json.loads(events.recv(timeout=10))
                if event["type"] == "ui.open_programs":
                    break
            assert event["metadata"]["query"] == "калькулятор"
            for _ in range(50):
                event = json.loads(voice.recv(timeout=10))
                if event["type"] == "voice.text.completed":
                    break
            assert event["type"] == "voice.text.completed"

    upload_id = "isolated-doc-0001"
    api("POST", "/documents", data={"session_id": session, "upload_id": upload_id, "processing": "local"},
        files={"file": ("sample.txt", "Открой Блокнот. Напомни через минуту проверить почту.".encode())})
    for prompt in ("Открой Блокнот", "Переведи выделенное", "Напомни через минуту проверить почту"):
        assert chat(prompt)["reply"] == "Fixture reply."
        assert "tools" not in server.requests[-1]
    assert len(reminders()) == 1
    api("DELETE", "/documents/" + upload_id, params={"session_id": session})

    api("PATCH", editor, json={"enabled": False})
    assert chat("Сократи черновик")["reply"] == "Fixture reply."
    assert api("PATCH", editor, json={"enabled": True})["revision"] > revision
    assert chat("Сократи черновик")["editor_intent"]["source"] == "clarify"
    assert chat("Напомни через минуту лишний параметр")["reply"].startswith("Не удалось")
    assert len(reminders()) == 1
    assert chat("Напомни через час потерянный ответ")["reply"] == "Напоминание сохранено."
    assert len(reminders()) == 2
    count = len(server.requests)
    assert "когда" in chat("Напомни в семь поесть")["reply"]
    api("PATCH", "/skills/reminders", json={"enabled": False})
    assert "выключены" in chat("Напомни через час поесть")["reply"]
    assert len(server.requests) == count and len(reminders()) == 2

    with connect(f"{ws}/ws/events?token={quote(token)}", proxy=None) as events:
        assert json.loads(events.recv(timeout=10))["type"] == "backend.status"
        args = dict(client_message_id="launch-1")
        text = "Ирис, открой пожалуйста Блокнот"
        assert "подтверди" in chat(text, **args)["reply"]
        chat(text, **args)
        queries = []
        for _ in range(40):
            event = json.loads(events.recv(timeout=10))
            if event["type"] == "ui.open_programs":
                queries.append(event["metadata"]["query"])
            if event["type"] == "turn.deduplicated":
                break
        assert queries == ["Блокнот"], queries
    assert len(server.requests) == count
    assert chat("Не открывай Блокнот")["reply"] == "Fixture reply."
    assert chat("Напиши функцию сортировки на Python")["reply"] == "Fixture reply."
    assert "не передана" in chat("Передай Coding Agent задачу написать скрипт")["reply"]
    plugin = "/skills/plugins/coding-agent"
    for enabled in (True, False):
        state = api("PATCH", plugin, json={"enabled": enabled})
        assert state == api("GET", "/skills")["plugins"]["coding-agent"]
        assert state["enabled"] is enabled
    api("PATCH", "/settings/runtime", json={"web_search_enabled": True, "news_enabled": True})
    assert chat("Поищи новости")["reply"] == "Local result."
    assert "позвонить Ане" not in str(server.requests[-1]["messages"])
    assert chat("Не ищи новости")["reply"] == "Fixture reply."
    assert chat("Не используй интернет, поищи в истории")["reply"] == "Fixture reply."
    assert chat("Ирис, посмотри в интернете выставки")["reply"] == "Local result."
    history = api("GET", "/timeline/messages", params={"session_id": session})
    assert any(m["metadata"].get("web_search", {}).get("sources") and
               m["metadata"]["skill"]["status"] == "ok" for m in history["items"])
    external = api("PATCH", "/skills/external-web-search", json={"provider": "tavily"})
    if not external["tavily_configured"]:
        api("PATCH", "/settings/runtime", json={"web_search_provider": "free"})
        count = len(server.requests)
        assert "ключ" in chat("Поищи в интернете выставки")["reply"]
        assert len(server.requests) == count
    print("Editor, live tools, reminders, replay, launch, plugins, search OK")


def run(binary):
    with tempfile.TemporaryDirectory(prefix="iris-skills-") as directory, \
            base.ThreadingHTTPServer(("127.0.0.1", 0), Provider) as server:
        server.requests = []
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            profile = Path(directory)
            (profile / "settings.json").write_text(json.dumps({"schema_version": 1, "settings": {
                "memory_enabled": False, "web_search_enabled": False, "weather_enabled": False,
                "voice_tts_enabled": False, "voice_preparation_mode": "ask"}}), encoding="utf-8")
            address = f"http://127.0.0.1:{server.server_port}"
            with base.running_core("rust", profile, address, binary) as (client, _, url, token):
                check(client, url, token, server)
        finally:
            server.shutdown()
            thread.join(timeout=3)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", type=Path, default=base.ROOT / "apps/iris-core/target/debug/iris-core.exe")
    run(parser.parse_args().binary.resolve())
