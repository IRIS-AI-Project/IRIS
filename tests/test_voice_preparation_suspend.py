from __future__ import annotations

import asyncio

from apps.backend.app.voice.preparation import VoicePreparation


def test_suspend_waits_for_current_step_and_clears_only_unloaded_results() -> None:
    started = asyncio.Event()
    release = asyncio.Event()
    calls: list[str] = []

    async def stt() -> bool:
        calls.append("stt")
        started.set()
        await release.wait()
        return True

    async def tts() -> bool:
        calls.append("tts")
        return True

    preparation = VoicePreparation(
        {"stt": stt, "tts": tts},
        lambda: "ask",
        fast_startup=False,
        disabled=False,
    )

    async def verify() -> None:
        preparation.command("start")
        await started.wait()
        suspend = asyncio.create_task(preparation.suspend(unloaded_steps={"stt"}))
        await asyncio.sleep(0)
        assert preparation.snapshot()["phase"] == "suspending"
        assert preparation.snapshot()["suspended"] is True
        assert calls == ["stt"]
        assert preparation.task is not None and not preparation.task.cancelled()

        release.set()
        await suspend
        assert preparation.snapshot()["phase"] == "suspended"
        assert preparation.snapshot()["completed"] == 0
        assert calls == ["stt"]

        await preparation.resume()
        assert preparation.snapshot()["phase"] == "loading"
        assert preparation.task is not None
        await preparation.task
        assert preparation.snapshot()["phase"] == "ready"
        assert calls == ["stt", "stt", "tts"]

    asyncio.run(verify())


def test_suspend_before_start_gates_startup_and_resume_uses_latest_mode() -> None:
    calls: list[str] = []
    current_mode = ["startup"]

    async def runtime() -> bool:
        calls.append("runtime")
        return True

    preparation = VoicePreparation(
        {"runtime": runtime},
        lambda: current_mode[0],
        fast_startup=True,
        disabled=False,
    )

    async def verify() -> None:
        await preparation.suspend(unloaded_steps={"runtime"})
        preparation.preferences_changed()
        assert preparation.snapshot()["phase"] == "suspended"
        assert calls == []

        current_mode[0] = "ask"
        await preparation.resume()
        assert preparation.snapshot()["phase"] == "waiting"
        assert calls == []

        preparation.command("start")
        assert preparation.task is not None
        await preparation.task
        assert preparation.snapshot()["phase"] == "ready"
        assert calls == ["runtime"]

    asyncio.run(verify())


def test_suspend_and_resume_preserve_manual_pause() -> None:
    started = asyncio.Event()
    release = asyncio.Event()
    calls: list[str] = []

    async def stt() -> bool:
        calls.append("stt")
        started.set()
        await release.wait()
        return True

    async def tts() -> bool:
        calls.append("tts")
        return True

    preparation = VoicePreparation(
        {"stt": stt, "tts": tts},
        lambda: "ask",
        fast_startup=False,
        disabled=False,
    )

    async def verify() -> None:
        preparation.command("start")
        await started.wait()
        preparation.command("stop")
        suspend = asyncio.create_task(preparation.suspend(unloaded_steps={"stt"}))
        release.set()
        await suspend
        assert preparation.snapshot()["phase"] == "suspended"

        await preparation.resume()
        assert preparation.snapshot()["phase"] == "paused"
        assert calls == ["stt"]

    asyncio.run(verify())
