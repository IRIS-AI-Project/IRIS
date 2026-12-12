from datetime import UTC, datetime, timedelta
import asyncio

import pytest

from apps.backend.app.reminders import ReminderArguments, ReminderService, explicit_reminder, reminder_skill, resolve_reminder_time, failed_reminder_reply, reminder_request_from_context, reminder_voice_reply
from apps.backend.app.storage.timeline import TimelineStore


@pytest.fixture
def reminders(tmp_path):
    clock = [datetime(2026, 10, 19, 12, tzinfo=UTC)]
    store = TimelineStore(tmp_path / "reminders.sqlite3")
    store.init_db()
    return ReminderService(store, now=lambda: clock[0]), clock


def test_reminder_survives_restart_until_current_revision_is_acknowledged(reminders):
    service, clock = reminders
    item = service.create("Сборка", "2026-10-19T16:00:00+03:00", source_key="turn-1")
    assert service.create("Повтор сетевого запроса", "2026-10-19T16:00:00+03:00", source_key="turn-1")["id"] == item["id"]
    assert len(service.list()) == 1
    assert not service.list(due_only=True)
    clock[0] += timedelta(hours=2)
    restarted = ReminderService(service.store, now=lambda: clock[0])
    assert restarted.list(due_only=True)[0]["id"] == item["id"]
    assert not restarted.acknowledge(item["id"], "stale")
    assert restarted.acknowledge(item["id"], item["delivery_token"])
    assert not restarted.list(due_only=True)
    assert not restarted.acknowledge(item["id"], item["delivery_token"])


def test_cancelled_request_is_not_recreated_by_a_retried_tool_call(reminders):
    service, _ = reminders
    skill = reminder_skill(service, lambda: {"text": "Напомни через пять минут", "source_id": "cancelled-turn"})
    args = ReminderArguments(title="Сборка", due_at="2026-10-19T19:00:00+03:00")
    item = asyncio.run(skill.execute(args))
    service.update(item["id"], status="cancelled")
    replay = asyncio.run(skill.execute(args))
    assert replay["status"] == "cancelled"
    assert len(service.list()) == 1
    assert "отменено" in failed_reminder_reply({"name": "create_reminder", "status": "ok", "reminder_result": replay})


def test_snoozing_invalidates_old_ack_and_completion_prevents_delivery(reminders):
    service, clock = reminders
    old = service.create("Проверить", "2026-10-19T16:00:00+03:00")
    updated = service.update(old["id"], due_at="2026-10-19T18:00:00+03:00")
    assert updated["delivery_token"] != old["delivery_token"]
    assert not service.acknowledge(old["id"], old["delivery_token"])
    with pytest.raises(ValueError, match="уже изменились"):
        service.update(old["id"], status="completed", delivery_token=old["delivery_token"])
    service.update(old["id"], status="completed")
    clock[0] += timedelta(days=1)
    assert not service.list(due_only=True)
    assert service.store.get_commitment(old["id"])["status"] == "completed"


def test_invalid_dates_and_non_requests_do_not_schedule(reminders):
    service, _ = reminders
    for due in ("2026-10-19T15:00:00", "2026-10-18T15:00:00+03:00", "invalid"):
        with pytest.raises(ValueError):
            service.create("Тест", due)
    assert not service.list()
    assert explicit_reminder("Напомни завтра в 19:00 проверить сборку")
    assert not explicit_reminder("Хочу как-нибудь проверить сборку")
    assert not explicit_reminder("Не напоминай про сборку")
    assert not explicit_reminder("Как создать напоминание?")
    assert not explicit_reminder("В документе написано «Напомни завтра в 19:00», объясни эту фразу")
    assert explicit_reminder("Ирис, пожалуйста, напомни завтра в 19:00")
    assert explicit_reminder("Можешь мне напомнить завтра в 19:00?")
    assert explicit_reminder("Можешь поставить напоминание, что надо проверить сборку?")


def test_skill_needs_explicit_current_request_and_is_idempotent(reminders):
    service, _ = reminders
    context = {"text": "Думаю о сборке", "source_id": "turn-2"}
    skill = reminder_skill(service, lambda: context)
    args = ReminderArguments(title="Сборка", due_at="2026-10-19T19:00:00+03:00")
    assert not skill.available()
    assert asyncio.run(skill.execute(args))["status"] == "not_requested"
    context["text"] = "Напомни в 19:00 про сборку"
    assert skill.available()
    assert asyncio.run(skill.execute(args))["status"] == "scheduled"
    asyncio.run(skill.execute(args))
    assert len(service.list()) == 1


def test_direct_address_after_aside_scopes_the_reminder_to_the_new_request(reminders):
    service, clock = reminders
    text = (
        "они обсуждают отчёт завтра в 19:00 это не тебе ирис можешь пожалуйста поставить "
        "напоминание ирис получается ну наверное через час сходить в магазин"
    )
    skill = reminder_skill(service, lambda: {"text": text, "source_id": "after-aside"})
    assert skill.available()
    result = asyncio.run(skill.execute(ReminderArguments(title="Сходить в магазин", due_at="2026-10-19T15:00:00+03:00")))
    assert result["title"] == "Сходить в магазин"
    assert datetime.fromisoformat(result["due_at"]) == clock[0] + timedelta(hours=1)
    assert not explicit_reminder("это не тебе ирис не ставь напоминание")
    assert not explicit_reminder("он не сказал ирис можешь поставить напоминание через час")
    assert not explicit_reminder('это не тебе «ирис можешь поставить напоминание через час»')


def test_due_delivery_retries_without_ack_and_does_not_publish_completed(reminders):
    service, clock = reminders
    events = []
    item = service.create("Проверить", "2026-10-19T16:00:00+03:00")
    service.publish = lambda *args: events.append(args)
    clock[0] += timedelta(hours=2)
    service.tick(); service.tick()
    assert len(events) == 1
    clock[0] += timedelta(seconds=31)
    service.tick()
    assert len(events) == 2
    service.update(item["id"], status="cancelled")
    clock[0] += timedelta(minutes=1)
    service.tick()
    assert len(events) == 2


@pytest.mark.parametrize("text,expected", [
    ("Напомни 23-го в 19:00 мск", "2026-10-23T19:00:00+03:00"),
    ("Remind me tomorrow at 19:00 UTC+03:00", "2026-10-21T19:00:00+03:00"),
    ("Remind me tomorrow at 7 pm UTC+03:00", "2026-10-21T19:00:00+03:00"),
    ("Напомни завтра в семь вечера мск", "2026-10-21T19:00:00+03:00"),
    ("Напомни завтра в 00:00 мск", "2026-10-21T00:00:00+03:00"),
    ("Напомни 22 октября в полночь мск", "2026-10-22T00:00:00+03:00"),
    ("Напомни завтра в два ночи мск", "2026-10-21T02:00:00+03:00"),
    ("Напомни через пять минут", "2026-10-20T08:05:00+00:00"),
    ("Поставь таймер на 10 секунд", "2026-10-20T08:00:10+00:00"),
    ("Remind me in five minutes", "2026-10-20T08:05:00+00:00"),
    ("Напомни через полчаса", "2026-10-20T08:30:00+00:00"),
    ("Напомни через два дня в 19:00 мск", "2026-10-22T19:00:00+03:00"),
    ("Напомни 23.11 в 19:00 мск", "2026-11-23T19:00:00+03:00"),
    ("Напомни 23-11-2026 в 19:00 мск", "2026-11-23T19:00:00+03:00"),
    ("Напомни 23октября в 19:00 мск", "2026-10-23T19:00:00+03:00"),
    ("Remind me November 23rd at 7 pm UTC+03:00", "2026-11-23T19:00:00+03:00"),
    ("Напомни 2026-11-23 в 19:00 мск", "2026-11-23T19:00:00+03:00"),
    ("Напомни завтра в 19:00 UTC-05:00", "2026-10-21T19:00:00-05:00"),
])
def test_deadline_is_grounded_in_request_instead_of_a_model_default(text, expected):
    now = datetime(2026, 10, 20, 8, tzinfo=UTC)
    assert resolve_reminder_time(text, now) == datetime.fromisoformat(expected)


@pytest.mark.parametrize("text", [
    "Напомни завтра в двенадцать ночи", "Напомни завтра в семь", "Remind me tomorrow at 7",
    "Напомни 30.02.2027 в 19:00", "Напомни в следующем месяце в 19:00",
    "Напомни через пять минут в 19:00", "Напомни завтра в 25:00", "Напомни завтра в 19:00 UTC+15:00",
    "Remind me next November at 19:00", "Напомни каждый день в 19:00",
])
def test_ambiguous_or_unsupported_date_is_never_changed_to_today(text):
    assert resolve_reminder_time(text, datetime(2026, 10, 20, 8, tzinfo=UTC)) is None


@pytest.mark.parametrize("now,text,expected", [
    ("2026-12-31T18:00:00+03:00", "Напомни завтра в 19:00 мск", "2027-01-01T19:00:00+03:00"),
    ("2026-10-31T18:00:00+03:00", "Напомни 3-го в 19:00 мск", "2026-11-03T19:00:00+03:00"),
    ("2027-02-28T18:00:00+03:00", "Напомни 29.02 в 19:00 мск", "2028-02-29T19:00:00+03:00"),
])
def test_calendar_rollover_and_leap_day(now, text, expected):
    assert resolve_reminder_time(text, datetime.fromisoformat(now)) == datetime.fromisoformat(expected)


def test_english_spoken_clarification_keeps_the_original_reminder_request():
    from apps.backend.app.llm.base import ChatMessage
    history = [ChatMessage(role="user", content="Remind me tomorrow about the build"),
        ChatMessage(role="assistant", content="What time should I remind you?")]
    request = reminder_request_from_context("At seven pm UTC+03:00", history)
    assert explicit_reminder(request)
    assert resolve_reminder_time(request, datetime(2026, 10, 20, 8, tzinfo=UTC)) == datetime.fromisoformat("2026-10-21T19:00:00+03:00")


@pytest.mark.parametrize(("spoken", "title"), [
    ("Напомни через ну через пятьдесят минут сходить в магазин", "Сходить в магазин"),
    ("Напомни через, эм, пять минут перейти через мост", "Перейти через мост"),
    ("Напомни завтра в 19:00 мск выпить магний. Ой, нет, не магний, Мизил, блять, я не знаю.", "Выпить Мизил"),
    ("Напомни завтра в 19:00 мск выпить магний ой нет не магний Мизил блять я не знаю", "Выпить Мизил"),
    ("Напомни завтра в 19:00 мск выпить магний. Нет, намазать Мизил.", "Намазать Мизил"),
    ("Напомни через пять минут обновить Python до 3.11", "Обновить Python до 3.11"),
    ("Напомни завтра в 19:00 мск проверить план на послезавтра", "Проверить план на послезавтра"),
    ("Напомни на пятницу в 19:00 мск проверить план", "Проверить план"),
    ("Напомни через пять минут проверить, почему нет света", "Проверить, почему нет света"),
    ("Напомни через пять минут не открывать окно", "Не открывать окно"),
    ("Напомни через пять минут сказать спасибо", "Сказать спасибо"),
    ("Напомни завтра в 19:00 мск выпить или намазать Мизил", None),
])
def test_saved_title_uses_final_user_wording_and_keeps_task_details(reminders, spoken, title):
    service, _ = reminders
    skill = reminder_skill(service, lambda: {"text": spoken, "source_id": "spoken"})
    result = asyncio.run(skill.execute(ReminderArguments(title="Выпить магний", due_at="2026-10-20T19:00:00+03:00")))
    if title is None:
        assert result["status"] == "needs_task"
        assert not service.list()
    else:
        assert result["status"] == "scheduled"
        assert service.list()[0]["title"] == title


def test_reminder_clarification_carries_time_and_task_without_hijacking_chat():
    from apps.backend.app.llm.base import ChatMessage

    history = [
        ChatMessage(role="user", content="Напомни выпить или намазать Мизил"),
        ChatMessage(role="assistant", content="Когда тебе напомнить? Скажи день и время или через сколько."),
        ChatMessage(role="user", content="Давай завтра в 19:00"),
        ChatMessage(role="assistant", content="Что именно напомнить?"),
    ]
    assert reminder_request_from_context("Завтра я вообще весь день занят", history[:2]) == "Завтра я вообще весь день занят"
    assert reminder_request_from_context("Когда выйдет сборка?", history[:2]) == "Когда выйдет сборка?"
    for new_topic in ("Привет", "Расскажи анекдот", "Когда выйдет сборка?"):
        assert reminder_request_from_context(new_topic, history) == new_topic
    text = reminder_request_from_context("Намазать Мизил", history)
    assert explicit_reminder(text)
    assert resolve_reminder_time(text + " мск", datetime(2026, 10, 20, 8, tzinfo=UTC)) == datetime.fromisoformat("2026-10-21T19:00:00+03:00")
    assert not explicit_reminder("А можешь напомнить мне, о чём мы вчера говорили?")


def test_reminder_can_be_withdrawn_during_task_clarification():
    from apps.backend.app.llm.base import ChatMessage
    from apps.backend.app.reminders import reminder_request_withdrawn

    text = reminder_request_from_context("Не надо", [
        ChatMessage(role="user", content="Поставь напоминание через три минуты"),
        ChatMessage(role="assistant", content="Что именно напомнить?"),
    ])
    assert explicit_reminder(text)
    assert reminder_request_withdrawn(text)


def test_withdrawn_request_is_never_saved(reminders):
    service, _ = reminders
    text = "Напомни через минуту написать Лёше. Ой, нет, лучше вообще ничего не надо."
    skill = reminder_skill(service, lambda: {"text": text, "source_id": "withdrawn"})
    assert asyncio.run(skill.execute(ReminderArguments(title="Написать Лёше", due_at="2026-10-19T15:00:00+03:00"))) == {"status": "withdrawn"}
    assert not service.list()


@pytest.mark.parametrize("text,expected", [
    ("Напомни через ну через пятьдесят минут сходить в магазин", "2026-10-20T08:50:00+00:00"),
    ("Remind me in, um, in five minutes to call Max", "2026-10-20T08:05:00+00:00"),
    ("Напомни через пять минут через десять минут", None),
    ("Напомни забрать ключи через пять минут, ой, нет, в 19:00 мск", "2026-10-20T19:00:00+03:00"),
    ("Напомни завтра в 19:00 мск забрать ключи, нет, через 10 секунд", "2026-10-20T11:00:10+03:00"),
    ("Напомни завтра в семь часов вечера мск", "2026-10-21T19:00:00+03:00"),
    ("Напомни на пятницу в 19:00 мск проверить сборку", "2026-10-23T19:00:00+03:00"),
    ("Напомни завтра в 19:00 UTC-02:00 позвонить в Москву", "2026-10-21T19:00:00-02:00"),
    ("Напомни завтра в 19:00 или в 20:00 мск", None),
])
def test_spoken_time_corrections_use_the_selected_deadline(text, expected):
    due = resolve_reminder_time(text, datetime(2026, 10, 20, 8, tzinfo=UTC))
    assert due == (datetime.fromisoformat(expected) if expected else None)


def test_saved_deadline_is_replayed_after_it_has_passed_and_receipt_cannot_invent_time(reminders):
    service, clock = reminders
    skill = reminder_skill(service, lambda: {"text": "Напомни через пять минут", "source_id": "stable-turn"})
    args = ReminderArguments(title="Сборка", due_at="2026-12-25T19:00:00+03:00")
    first = asyncio.run(skill.execute(args))
    assert first["status"] == "scheduled"
    assert datetime.fromisoformat(first["due_at"]) == clock[0] + timedelta(minutes=5)
    clock[0] += timedelta(hours=1)
    replay = asyncio.run(skill.execute(args))
    assert replay["due_at"] == first["due_at"]
    assert replay["display_due_at"] == first["display_due_at"]
    receipt = failed_reminder_reply({"name": "create_reminder", "status": "ok", "reminder_result": replay})
    expected_clock = datetime.fromisoformat(first["display_due_at"]).strftime("%H:%M")
    assert expected_clock in receipt and "25.12.2026" not in receipt
    old_token = service.get(first["id"])["delivery_token"]
    service.update(first["id"], status="cancelled")
    assert not service.acknowledge(first["id"], old_token)
    assert not service.list(due_only=True)


def test_announcement_uses_a_dedicated_model_request_and_has_a_fallback():
    from apps.backend.app.llm.base import LLMResponse, current_llm_call_purpose

    class Provider:
        async def generate(self, messages):
            assert current_llm_call_purpose() == "reminder_announcement"
            assert messages[-1].content == "Сдать работу"
            return LLMResponse(content="direct", model="test")

    class RenamesTask:
        async def generate(self, messages):
            return LLMResponse(content="Отменить работу", model="test")

    class Unavailable:
        async def generate(self, messages):
            raise TimeoutError

    assert asyncio.run(reminder_voice_reply(Provider(), "Сдать работу", "ru")) == "Пора сдать работу"
    assert asyncio.run(reminder_voice_reply(RenamesTask(), "Сдать работу", "ru")) == "Напоминаю. Сдать работу"
    assert asyncio.run(reminder_voice_reply(Unavailable(), "Сдать работу", "ru")) == "Напоминаю. Сдать работу"
    assert asyncio.run(reminder_voice_reply(None, "Таймер", "ru")) == "Время вышло."
