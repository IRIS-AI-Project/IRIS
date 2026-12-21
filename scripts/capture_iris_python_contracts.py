"""Capture the Python text contract using a disposable profile and a fake LLM.

Run from the repository root with the backend dependencies installed.
"""
import json
import os
import re
from pathlib import Path
from tempfile import TemporaryDirectory


def main():
    with TemporaryDirectory(prefix="contract-", dir=Path(__file__).resolve().parents[1] / ".venv") as directory:
        profile = Path(directory)
        os.environ.update({
            "NEUROASIST_APP_DATA_DIR": str(profile),
            "SQLITE_PATH": str(profile / "data/neuroasist.sqlite3"),
            "VOICE_AUDIO_DIR": str(profile / "audio"),
            "LOG_TO_FILE": "false",
            "SEMANTIC_RETRIEVAL_ENABLED": "false",
            "VOICE_PRELOAD_STT_MODEL": "false",
            "VOICE_PRELOAD_TTS_MODEL": "false",
            "VOICE_TTS_ENABLED": "false",
        })
        from fastapi.testclient import TestClient
        from apps.backend.main import app
        from apps.backend.app.api.routes import chat
        from apps.backend.app.llm.base import LLMResponse, LLMProviderError

        class FakeProvider:
            def __init__(self, settings, model=None):
                self.model = model

            async def generate(self, messages):
                return LLMResponse(content='{"reply":"Привет","emotion":"happy","intent":"casual_chat"}', model=self.model or "test-model")

        class FailingProvider(FakeProvider):
            async def generate(self, messages):
                raise LLMProviderError("provider failed")

        chat.DeepSeekProvider = FakeProvider
        with TestClient(app) as client:
            result = {}
            for path in ("/status", "/settings/public", "/timeline", "/timeline/messages", "/events?limit=10"):
                response = client.get(path)
                result[path] = {"status": response.status_code, "body": response.json()}
            with client.websocket_connect("/ws/events") as socket:
                result["/ws/events:initial"] = socket.receive_json()
                response = client.post("/chat", json={"session_id": "fixture", "message": "hello", "client_message_id": "fixture-1"})
                result["/chat"] = {"status": response.status_code, "body": response.json()}
                event = socket.receive_json()
                events = [event]
                while event["type"] != "chat.completed" and len(events) < 40:
                    event = socket.receive_json()
                    events.append(event)
                result["/ws/events:chat"] = events
            response = client.get("/timeline/messages")
            result["/timeline/messages:after"] = {"status": response.status_code, "body": response.json()}
            response = client.patch("/settings/runtime", json={"interface_locale": "en"})
            result["/settings/runtime"] = {"status": response.status_code, "body": response.json()}
            chat.DeepSeekProvider = FailingProvider
            response = client.post("/chat", json={"session_id": "fixture", "message": "fail"})
            result["/chat:failure"] = {"status": response.status_code, "body": response.json()}
        return result


def normalize(value):
    identifiers = {}

    def replace(item):
        if isinstance(item, dict):
            return {key: replace(child) for key, child in item.items()}
        if isinstance(item, list):
            return [replace(child) for child in item]
        if isinstance(item, str):
            if re.fullmatch(r"neuroasist-\d{8}T\d{6}(?:\d{6})?Z\.zip", item):
                return "neuroasist-<timestamp>.zip"
            if re.fullmatch(r"[0-9a-f]{32}", item):
                return identifiers.setdefault(item, f"id-{len(identifiers) + 1}")
            if re.fullmatch(r"[0-9a-f]{8}-\d+", item):
                return identifiers.setdefault(item, f"event-{len(identifiers) + 1}")
            if re.fullmatch(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?(?:Z|[+-]\d\d:\d\d)", item):
                return "<timestamp>"
        return item

    return replace(value)


if __name__ == "__main__":
    destination = Path(__file__).resolve().parents[1] / "tests/fixtures/iris-python-contracts.json"
    destination.parent.mkdir(parents=True, exist_ok=True)
    destination.write_text(json.dumps(normalize(main()), ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
