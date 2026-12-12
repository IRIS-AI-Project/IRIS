import asyncio
import json
from threading import Event
from time import monotonic, sleep

from fastapi.testclient import TestClient
from pydantic import BaseModel

from apps.backend import main as backend_main
from apps.backend.app.agents.character.agent import CharacterAgent
from apps.backend.app.coding.service import CodingAgentService
from apps.backend.app.core.config import Settings
from apps.backend.app.llm.base import LLMProvider, LLMResponse
from apps.backend.app.runtime.settings import RuntimeSettings, RuntimeSettingsStore
from apps.backend.app.skills import builtins
from apps.backend.app.skills.plugins import BuiltinSkill, SkillPlugin
from apps.backend.app.skills.runtime import Skill, SkillCall, SkillRegistry

PLUGIN_URL = "/skills/plugins/coding-agent"


def status(client):
    return client.get("/skills").json()["plugins"]["coding-agent"]


def wait_disabled(client):
    deadline = monotonic() + 5
    while status(client)["disabling"] and monotonic() < deadline:
        sleep(0.05)
    assert status(client) == {
        "id": "coding-agent", "title": "Coding Agent", "experimental": True,
        "enabled": False, "disabling": False,
    }


class RecordingProvider(LLMProvider):
    supports_native_tools = True

    def __init__(self):
        self.requests = []

    async def generate(self, messages):
        return await self.generate_with_tools(messages, tools=[])

    async def generate_with_tools(self, messages, *, tools):
        self.requests.append((messages, tools))
        return LLMResponse(content='{"reply":"Я здесь.","emotion":"neutral","intent":"casual_chat"}', model="test")


def test_coding_plugin_default_off_wait_restart_and_stop(tmp_path, monkeypatch):
    settings = Settings(
        deepseek_api_key="test-key",
        coding_api_key="test-coding-key",
        app_data_dir=str(tmp_path / "profile"),
        sqlite_path=str(tmp_path / "timeline.sqlite3"),
        coding_workspace_root=str(tmp_path / "workspaces"),
        voice_preload_stt_model=False, voice_preload_tts_model=False,
        voice_stt_provider="mock", voice_tts_provider="mock", weather_default_location_city="",
        log_to_file=False,
    )
    monkeypatch.setattr(backend_main, "get_settings", lambda: settings)
    profile = RuntimeSettingsStore(settings.app_data_path / "settings.json")
    profile.path.parent.mkdir(parents=True)
    profile.path.write_text(json.dumps({
        "schema_version": 1,
        "settings": {"coding_workspace_name": "old-workspace", "web_search_deepseek_migrated": True},
    }), encoding="utf-8")
    initializations = []
    worker_started = Event()
    simulate_running_task = Event()
    task_running = Event()
    init = CodingAgentService.__init__

    def record_init(service, *args, **kwargs):
        initializations.append(service)
        init(service, *args, **kwargs)

    async def controlled_worker(service):
        worker_started.set()
        if not simulate_running_task.is_set():
            return False
        for task in await asyncio.to_thread(service.store.list_coding_tasks):
            if task["status"] != "pending":
                continue
            task_id = str(task["id"])
            await asyncio.to_thread(service.store.update_coding_task, task_id, status="running")
            task_running.set()
            while not await service._record_cancellation(task_id):
                await asyncio.sleep(0.01)
            return True
        return False

    monkeypatch.setattr(CodingAgentService, "__init__", record_init)
    monkeypatch.setattr(CodingAgentService, "run_once", controlled_worker)

    app = backend_main.create_app()
    with TestClient(app) as client:
        assert status(client)["enabled"] is False
        for method, path, body in (
            ("POST", "/coding/tasks", {"objective": "Create a calculator"}),
            ("POST", "/coding/image/prepare", None),
            ("POST", "/coding/tasks/old/retry", None),
            ("GET", "/coding/tasks/old", None),
        ):
            assert client.request(method, path, json=body).status_code == 409
        assert not initializations
        assert not worker_started.is_set()

        provider = RecordingProvider()
        agent = CharacterAgent(provider, app.state.history, 5, skill_plugins=app.state.skill_plugins)
        for text in ("Привет!", "Сделай калькулятор для списка покупок"):
            assert asyncio.run(agent.handle_user_message("ordinary-chat", text))["reply"] == "Я здесь."
        assert len(provider.requests) == 2
        for messages, tools in provider.requests:
            assert all("coding" not in tool["function"]["name"].lower() for tool in tools)
            assert all("coding_delegation" not in message.content for message in messages)
        reply = asyncio.run(agent.handle_user_message("explicit", "Запусти Coding Agent")).get("reply", "")
        assert "выключен" in reply and "Навыки" in reply
        assert len(provider.requests) == 2

        key = settings.coding_api_key
        settings.coding_api_key = None
        unavailable = client.patch(PLUGIN_URL, json={"enabled": True})
        assert unavailable.status_code == 409 and unavailable.json()["detail"]["code"] == "skill_unavailable"
        assert not initializations
        settings.coding_api_key = key

        enabled = client.patch(PLUGIN_URL, json={"enabled": True})
        assert enabled.status_code == 200 and enabled.json()["enabled"] is True
        assert worker_started.wait(2)
        assert client.get("/coding/tasks").json() == []
        assert client.patch(PLUGIN_URL, json={"enabled": True}).status_code == 200
        assert len(initializations) == 1
        routed_provider = RecordingProvider()
        routed_agent = CharacterAgent(routed_provider, app.state.history, 5, skill_plugins=app.state.skill_plugins)
        asyncio.run(routed_agent.handle_user_message("routing", "Сделай калькулятор для списка покупок"))
        assert any("coding_delegation" in m.content for m in routed_provider.requests[0][0])

        task = client.post("/coding/tasks", json={"objective": "Create a calculator"})
        assert task.status_code == 201
        task_id = task.json()["id"]
        assert task.json()["workspace_name"] == "old-workspace"
        needs_choice = client.patch(PLUGIN_URL, json={"enabled": False})
        assert needs_choice.status_code == 409 and needs_choice.json()["detail"]["code"] == "skill_busy"
        assert status(client)["disabling"] is False
        assert client.patch(PLUGIN_URL, json={"enabled": False, "when_active": "wait"}).json()["disabling"]
        assert client.post("/coding/tasks", json={"objective": "Create another tool"}).status_code == 409

    app = backend_main.create_app()
    with TestClient(app) as client:
        assert status(client)["disabling"]
        assert client.get(f"/coding/tasks/{task_id}").status_code == 200
        app.state.timeline_store.update_coding_task(task_id, status="review_ready")
        wait_disabled(client)

    worker_started.clear()
    app = backend_main.create_app()
    with TestClient(app) as client:
        assert status(client)["enabled"] is False
        assert not worker_started.is_set()
        assert len(initializations) == 2
        assert client.patch(PLUGIN_URL, json={"enabled": True}).json()["enabled"]
        assert client.get(f"/coding/tasks/{task_id}").json()["status"] == "review_ready"
        simulate_running_task.set()
        second_task = client.post("/coding/tasks", json={"objective": "Create a simple unit test"}).json()
        assert task_running.wait(4)
        assert client.patch(PLUGIN_URL, json={"enabled": False, "when_active": "stop"}).json()["disabling"]
        wait_disabled(client)
        assert app.state.timeline_store.get_coding_task(second_task["id"])["status"] == "cancelled"
        assert client.post(f"/coding/tasks/{second_task['id']}/retry").status_code == 409


def test_legacy_explicit_choice_migrates_but_new_choice_wins(tmp_path):
    store = RuntimeSettingsStore(tmp_path / "settings.json")
    old = {"coding_agent_enabled": True, "coding_workspace_name": "old", "web_search_deepseek_migrated": True}
    store.path.write_text(json.dumps({"schema_version": 1, "settings": old}), encoding="utf-8")
    settings = store.load(RuntimeSettings())
    assert settings.skill_plugins == {"coding-agent": True}
    assert settings.coding_workspace_name == "old"
    settings.skill_plugins["coding-agent"] = False
    store.save(settings)
    assert store.load(RuntimeSettings()).skill_plugins == {"coding-agent": False}


def test_another_builtin_can_register_a_tool_with_the_same_contract(tmp_path, monkeypatch):
    class Arguments(BaseModel):
        text: str

    async def echo(arguments):
        return arguments.text

    class TestPlugin(SkillPlugin):
        tools = (Skill("fixture_echo", "Echo text in a test", Arguments, echo, lambda: True),)

    settings = Settings(
        app_data_dir=str(tmp_path / "profile"), sqlite_path=str(tmp_path / "timeline.sqlite3"),
        voice_preload_stt_model=False, voice_preload_tts_model=False,
        voice_stt_provider="mock", voice_tts_provider="mock", log_to_file=False,
    )
    monkeypatch.setattr(backend_main, "get_settings", lambda: settings)
    monkeypatch.setattr(builtins, "_FACTORIES", (
        *builtins._FACTORIES, lambda _host: BuiltinSkill("fixture", "Fixture", False, TestPlugin),
    ))

    app = backend_main.create_app()
    with TestClient(app) as client:
        plugins = app.state.skill_plugins
        fixture_url = "/skills/plugins/fixture"
        assert not client.get("/skills").json()["plugins"]["fixture"]["enabled"]
        assert plugins.tools() == ()
        for _ in range(2):
            assert client.patch(fixture_url, json={"enabled": True}).json()["enabled"]
        registry = SkillRegistry()
        for tool in plugins.tools():
            registry.register(tool)
        assert [item["function"]["name"] for item in registry.tools()] == ["fixture_echo"]
        call = SkillCall(name="fixture_echo", arguments={"text": "works"})
        assert asyncio.run(registry.execute(call)).value == "works"
        assert not client.patch(fixture_url, json={"enabled": False}).json()["enabled"]
        assert registry.tools() == []
        assert asyncio.run(registry.execute(call)).status == "disabled"
        assert plugins.tools() == ()
