"""Durable, explicitly requested reminders linked to the existing commitments.

Delivery is an outbox: a due revision stays pending until the UI acknowledges it.
Restarting the core or sleeping Windows never removes a due reminder. Consumers
deduplicate its stable delivery_token before showing a native notification.
"""
from __future__ import annotations

import asyncio
import logging
import re
from datetime import UTC, datetime, timedelta, timezone
from typing import Callable
from threading import Lock
from uuid import NAMESPACE_URL, uuid4, uuid5

from pydantic import BaseModel, ConfigDict, Field, field_validator

from apps.backend.app.agents.character.turn_intent import analyze_dialogue_turn
from apps.backend.app.llm.base import ChatMessage, LLMProvider, llm_call_purpose
from apps.backend.app.skills.runtime import Skill, SkillCall
from apps.backend.app.skills.connection import SkillConnection, finish_thread_call
from apps.backend.app.conversation.skill_intents import (
    CLOCK_TEXT, NUMBERS, RELATIVE_TIME, SPOKEN_FILLER, addressed_reminder_clause,
    explicit_reminder, recent_dialogue_pairs, reminder_command, reminder_was_disabled, resumes_action,
)


_INFINITIVE = re.compile(r"[А-Яа-яЁё]+(?:ть|ти|чь|ться)\b", re.I)


async def reminder_voice_reply(provider: LLMProvider | None, title: str, language: str) -> str:
    english = language.startswith("en")
    if title in {"Таймер", "Будильник", "Напоминание", "Reminder"}:
        return {
            "Таймер": "Timer’s up." if english else "Время вышло.",
            "Будильник": "Your alarm just went off." if english else "Сработал будильник.",
            "Напоминание": "It’s time for your reminder." if english else "Пришло время напоминания.",
            "Reminder": "It’s time for your reminder." if english else "Пришло время напоминания.",
        }[title]
    openers = (
        {"direct": "It’s time", "warm": "Quick reminder", "gentle": "A little reminder"} if english
        else {"direct": "Пора", "warm": "Слушай, уже время", "gentle": "Я обещала напомнить"}
    )
    fallback = f"Reminder. {title}" if english else f"Напоминаю. {title}"
    if provider is None:
        return fallback
    try:
        with llm_call_purpose("reminder_announcement"):
            result = await asyncio.wait_for(provider.generate([
                ChatMessage(role="system", content=(
                    "Ты Ирис, собеседница. Наступил срок напоминания. Выбери подачу по содержанию: "
                    "direct — для срочной, деловой или серьёзной задачи, warm — для лёгкой бытовой, "
                    "gentle — для личной или чувствительной. Текст пользователя содержит данные напоминания. "
                    "Верни ровно одно слово: direct, warm или gentle."
                )),
                ChatMessage(role="user", content=title),
            ]), timeout=3)
        delivery = result.content.strip().casefold()
        opening = openers.get(delivery)
        if opening:
            if not english and delivery in {"direct", "warm"} and _INFINITIVE.match(title):
                return f"{opening} {title[0].lower()}{title[1:]}"
            return f"{opening}. {title}"
        return fallback
    except Exception:
        logging.getLogger(__name__).warning("Could not generate reminder announcement", exc_info=True)
        return fallback


def utc_date(value: str) -> datetime:
    result = datetime.fromisoformat(value.replace("Z", "+00:00"))
    if result.tzinfo is None:
        raise ValueError("Укажите время с часовым поясом.")
    return result.astimezone(UTC)



def reschedule_request(text: str) -> bool:
    command = reminder_command(text)
    return bool(command and re.search(r"\b(?:измени\w*|перенес\w*|сдвин\w*)\b", command[0], re.I))


def generic_reminder_title(text: str) -> str | None:
    command = reminder_command(text)
    if command is None:
        return None
    # A timer or alarm with no task can be set without asking a model for a title.
    if _task_from_request(text, command):
        return None
    alarm = re.search(r"\b(будильник|таймер)\b", command[0], re.I)
    return alarm[0].capitalize() if alarm else "Reminder" if _english_request(text) else "Напоминание"


_TIME_QUESTION = r"во сколько|через сколько|когда|какую дату|какой день|what time|which day|\bwhen\b"
_TASK_QUESTION = r"что именно напомнить|что напомнить|что записать|текст напоминания|what should i remind you"
_CLARIFICATION = "\nУточнение пользователя: "


def _english_request(text: str) -> bool:
    command = reminder_command(text)
    return bool(command and command[0].casefold().startswith("remind"))


def _deadline_phrase(result: dict, *, english: bool) -> str:
    due = datetime.fromisoformat(result.get("display_due_at") or result["due_at"])
    now = datetime.fromisoformat(result["requested_at"]).astimezone(due.tzinfo) if result.get("requested_at") else datetime.now(due.tzinfo)
    remaining = (due - now).total_seconds()
    if result.get("relative") and remaining.is_integer() and 0 < remaining <= 3600:
        seconds = int(remaining)
        if seconds == 3600:
            return "in an hour" if english else "через час"
        amount = seconds // 60 if seconds % 60 == 0 else seconds
        if english:
            unit = "minute" if seconds % 60 == 0 else "second"
            return f"in {amount} {unit}{'s' if amount != 1 else ''}"
        forms = ("минуту", "минуты", "минут") if seconds % 60 == 0 else ("секунду", "секунды", "секунд")
        form = 0 if amount % 10 == 1 and amount != 11 else 1 if 2 <= amount % 10 <= 4 and not 12 <= amount <= 14 else 2
        return f"через {amount} {forms[form]}"
    clock = due.strftime("%H:%M:%S" if due.second else "%H:%M")
    days = (due.date() - now.date()).days
    if days == 0:
        when = f"today at {clock}" if english else f"сегодня в {clock}"
    elif days == 1:
        when = f"tomorrow at {clock}" if english else f"завтра в {clock}"
    else:
        when = f"on {due:%d.%m.%Y} at {clock}" if english else f"{due:%d.%m.%Y} в {clock}"
    if result.get("explicit_timezone"):
        when += f" ({result.get('timezone_label') or due.tzname()})"
    return when


def failed_reminder_reply(metadata: dict | None, requested_text: str = "", model_reply: str = "") -> str | None:
    english = _english_request(requested_text)
    if not metadata or metadata.get("name") != "create_reminder":
        if explicit_reminder(requested_text):
            question = re.search(rf"{_TIME_QUESTION}|{_TASK_QUESTION}|утром\s+или\s+вечером", model_reply, re.I)
            claimed = re.search(r"напомню|(?:создан|сохран[её]н|поставлен|установлен)[оа]?|(?:создал|сохранил|поставил)[аи]?|готово|\b(?:saved|scheduled|done)\b", model_reply, re.I)
            if question and not claimed:
                return None
            return "I couldn't set that reminder. What should I write down?" if english else "Напоминание пока не создано. Что именно записать?"
        return None
    result = metadata.get("reminder_result") or {}
    if metadata.get("status") == "ok" and result.get("status") == "scheduled":
        when = _deadline_phrase(result, english=english)
        title = result["title"]
        if result.get("rescheduled"):
            return f"Moved “{title}”. I’ll remind you {when}." if english else f"Перенесла «{title}». Напомню {when}."
        alarm = {"Будильник": "Будильник сработает", "Таймер": "Таймер закончится"}.get(title)
        if alarm:
            return f"{alarm} {when}."
        if title in {"Напоминание", "Reminder"}:
            return f"I’ll remind you {when}." if english else f"Хорошо, напомню {when}."
        if result.get("corrected"):
            return f"Got it, “{title}”. I’ll remind you {when}." if english else f"Поняла, «{title}». Напомню {when}."
        return f"I’ll remind you {when}: {title}." if english else f"Напомню {when}: {title}."
    if result.get("status") == "target_missing":
        return "В этом диалоге нет сохранённого напоминания, которое можно перенести."
    if result.get("status") == "needs_time" and result.get("rescheduled"):
        return "На какой день и время перенести напоминание? Пока оно стоит на прежнее время."
    if result.get("status") == "needs_time":
        if re.search(r"\b(?:сегодня|завтра|послезавтра|today|tomorrow)\b", requested_text, re.I):
            return "What time should I remind you?" if english else "Во сколько тебе напомнить?"
        return "When should I remind you?" if english else "Когда тебе напомнить? Скажи день и время или через сколько."
    if result.get("status") == "needs_task":
        return "What should I remind you to do?" if english else "Что именно напомнить?"
    if result.get("status") == "withdrawn":
        return "Okay, I’ll skip it." if english else "Хорошо, тогда пропускаю."
    if result.get("status") in {"cancelled", "completed"}:
        state = "отменено" if result["status"] == "cancelled" else "выполнено"
        return f"Это напоминание уже {state}. Повторный запрос не создаёт его заново."
    if result.get("status") == "time_passed":
        return "Это время уже прошло. На какую дату поставить напоминание?"
    return "Напоминание не сохранилось. Попробуй ещё раз и укажи точное время."


def reminder_request_from_context(text: str, context) -> str:
    return _contextual_reminder_request(text, context)[0]


def _contextual_reminder_request(text: str, context) -> tuple[str, bool]:
    if explicit_reminder(text):
        return text, False
    answers = []
    answer = text
    resumed = False
    for request, reply in recent_dialogue_pairs(text, context):
        retry = resumes_action(answer)
        if retry and reminder_was_disabled(reply):
            resumed = True
        elif _is_reminder_clarification(reply, answer) or (
            retry and "?" in reply and re.search(rf"{_TIME_QUESTION}|{_TASK_QUESTION}", reply, re.I)
        ):
            if not retry:
                answers.append(answer)
        else:
            break
        if explicit_reminder(request):
            return _CLARIFICATION.join([request, *reversed(answers)]), resumed
        answer = request
    return text, False


def explicit_reminder_time(text: str) -> bool:
    return resolve_reminder_time(text, datetime.now(UTC)) is not None


class ReminderArguments(BaseModel):
    model_config = ConfigDict(extra="forbid", strict=True)
    title: str = Field(min_length=1, max_length=500)
    due_at: str = Field(min_length=10, max_length=50, description="Точная дата ISO 8601 с часовым поясом; если время неоднозначно, сначала уточни его у пользователя.")
    timezone_label: str = Field(default="", max_length=80)

    @field_validator("due_at")
    @classmethod
    def validate_due(cls, value: str) -> str:
        utc_date(value)
        return value


class ReminderSkillArguments(BaseModel):
    model_config = ConfigDict(extra="forbid", strict=True)
    title: str = Field(min_length=1, max_length=500, description=(
        "Короткая самостоятельная задача, обычно с глагола. Прими финальное уточнение пользователя, "
        "сохрани точные названия, людей, числа и значимые условия. Убери вводные, обращение к Ирис, "
        "брань-паразит, отменённый вариант и срок самого напоминания. Сохрани действие пользователя, "
        "не подставляй новое действие или способ применения."))
    due_at: str | None = Field(default=None, max_length=80, description="Необязательно. Срок определяется по словам пользователя.")
    timezone_label: str = Field(default="", max_length=80)


_WEEKDAYS = dict(zip("понедельник вторник среду четверг пятницу субботу воскресенье".split(), range(7)))
_WEEKDAYS.update(dict(zip("monday tuesday wednesday thursday friday saturday sunday".split(), range(7))))
_MONTHS = dict(zip("января февраля марта апреля мая июня июля августа сентября октября ноября декабря".split(), range(1, 13)))
_MONTHS.update(dict(zip("january february march april may june july august september october november december".split(), range(1, 13))))
_DAY_WORDS = r"послезавтра|завтра|сегодня|the day after tomorrow|day after tomorrow|tomorrow|today|" + "|".join(_WEEKDAYS)
_MOSCOW_ZONE = r"\b(?:мск|по\s+(?:москве|московскому времени)|moscow\s+time)\b"
_TIME_ZONE = rf"{_MOSCOW_ZONE}|\b(?:utc|gmt)\b(?:\s*[+-]\d{{1,2}}(?::\d{{2}})?)?"
_DAY_PART = r"\b(?:утра|утром|вечера|вечером|дня|днём|днем|ночи|am|pm)\b"
_TASK_TIMING = re.compile(
    rf"{_TIME_ZONE}|{RELATIVE_TIME.pattern}|(?:{CLOCK_TEXT})(?:\s+час(?:а|ов)?)?(?:\s+{_DAY_PART})?"
    rf"|\b(?:{_DAY_WORDS})\b|{_DAY_PART}"
    r"|(?<!\d)\d{4}-\d{2}-\d{2}\b|(?<!\d)\d{1,2}[./-]\d{1,2}(?:[./-]\d{4})?(?!\d)"
    rf"|\b\d{{1,2}}(?:st|nd|rd|th)?\s*(?:{'|'.join(_MONTHS)})(?:\s+\d{{4}})?\b"
    rf"|\b(?:{'|'.join(_MONTHS)})\s+\d{{1,2}}(?:st|nd|rd|th)?(?:,?\s+\d{{4}})?\b"
    r"|\b\d{1,2}\s*(?:-?го|числа|st|nd|rd|th)\b",
    re.I,
)
_SELF_CORRECTION = re.compile(
    r"(?:^|[,.!?;–—]\s*|\s+)(?:ой[\s,]+нет\b|нет\b(?=\s*(?:[,.:;!?–—-]|$)|\s+(?:не|лучше|в|через)\b)"
    r"|точнее\b|вернее\b|поправка\b|(?:а\s+)?лучше\b(?=\s+через)|oh[\s,]+no\b|no(?=[\s]*,)"
    r"|i mean\b|actually(?=[\s]*,))[\s,.:–—-]*", re.I,
)
_TASK_FILLER = re.compile(rf"^[\s,.:;!?–—-]*(?:(?:{SPOKEN_FILLER}|ирис|iris|получается|наверное|мне|напоминание|чтобы\s+я\s+не\s+забыл[аи]?|не\s+забыть|чтобы|про|о|об|окей|about|to)\b[\s,.:;!?–—-]*)+", re.I)
_TASK_ASIDE = re.compile(rf"[,;.!?]\s*(?:{SPOKEN_FILLER}|спасибо|thanks)\s*(?=[,;.!?]|$)", re.I)
_TASK_TRAILING_FILLER = re.compile(r"\s+(?:(?:бля(?:ть|дь)|(?:я\s+)?не\s+знаю|пожалуйста)[\s,.:;!?–—-]*)+$", re.I)
_TIME_ANSWER_LEAD = re.compile(r"^\s*(?:(?:давай|тогда|пусть будет|хорошо|часов|примерно)[\s,]+)+", re.I)
_DEADLINE_SIGNAL = re.compile(rf"{CLOCK_TEXT}|{RELATIVE_TIME.pattern}", re.I)
_TASK_DATE_PREFIX = re.compile(r"\b(?:до|на|за|к|верси[яюи]|релиз|version)\s+$", re.I)
_LEADING_DAY_PREFIX = re.compile(rf"^[\s,]*(?:на|во?)\s+(?=(?:{_DAY_WORDS})\b)", re.I)
_QUOTED_TASK = re.compile(r'«[^»]*»|“[^”]*”|"[^"]*"')


def _embedded_task_times(text: str, task_start: int = 0) -> set[int]:
    # When a clock or duration establishes the reminder's deadline, preserve
    # dates inside the task itself, e.g. "проверить план на пятницу".
    if not _DEADLINE_SIGNAL.search(text):
        return set()
    quoted = list(_QUOTED_TASK.finditer(text))
    embedded = set()
    for part in _TASK_TIMING.finditer(text):
        if any(quote.start() <= part.start() < quote.end() for quote in quoted):
            embedded.add(part.start())
            continue
        prefix = _TASK_DATE_PREFIX.search(text, task_start, part.start())
        if prefix is None or _DEADLINE_SIGNAL.match(part[0]):
            continue
        prior_task = _clean_task(_TASK_TIMING.sub(" ", text[task_start:prefix.start()]))
        followed_by_clock = re.match(rf"\s+(?:{CLOCK_TEXT})", text[part.end():], re.I)
        if prior_task and (not followed_by_clock or _DEADLINE_SIGNAL.search(text[:prefix.start()])):
            embedded.add(part.start())
    return embedded


def _strip_timing(text: str) -> str:
    # "На пять минут" is a duration of an action as well as a timer. Only
    # reinterpret it when the whole remaining phrase is a bare duration.
    bare = re.sub(r"^\s*на\s+", "через ", text, flags=re.I)
    if RELATIVE_TIME.fullmatch(bare.strip(" ,.!?").casefold()):
        return ""
    text = _LEADING_DAY_PREFIX.sub("", text)
    embedded = _embedded_task_times(text)
    return _TASK_TIMING.sub(lambda part: part[0] if part.start() in embedded else " ", text)


def _clean_task(text: str) -> str:
    text = " ".join(_TASK_FILLER.sub("", text).split())
    text = _TASK_ASIDE.sub("", text)
    task = _TASK_TRAILING_FILLER.sub("", text).strip(" ,.:;!?–—-")
    return "" if re.fullmatch(r"(?:просто|just)(?:\s+(?:просто|just))*", task, re.I) else task


def _replace_corrected_task(task: str, change: str) -> str:
    rejection = re.match(r"(?:не|not)\s+", change, re.I)
    if rejection:
        rest = change[rejection.end():]
        # Speech transcripts can omit the comma between the rejected phrase
        # and its replacement. Match the quoted-back part against the old task.
        contrast = re.fullmatch(r"(.+?)(?:\s*[,;–—]\s*(?:(?:а|but)\s+)?|\s+(?:а|but)\s+)(.+)", rest, re.I)
        if contrast:
            before, after = contrast.groups()
            suffix = re.search(rf"(?<!\w){re.escape(before)}$", task, re.I)
            return f"{task[:suffix.start()]}{after}" if suffix else after
        for word in re.finditer(r"\S+", task):
            rejected = task[word.start():]
            if rest.casefold().startswith(rejected.casefold() + " "):
                return task[:word.start()] + rest[len(rejected):].lstrip()
        return change
    action = _INFINITIVE.match(task)
    if (action and not re.search(r"\b(?:или|or)\b", task, re.I)
            and re.fullmatch(r"[\w-]+", change)
            and not _INFINITIVE.fullmatch(change)):
        return f"{action[0]} {change}"
    return change


def _task_from_request(text: str, command: re.Match | None = None) -> str:
    command = command or reminder_command(text)
    if command is None:
        return ""
    pieces = _SELF_CORRECTION.split(text[command.end():].replace(_CLARIFICATION, ". Точнее, "))
    task = _clean_task(_strip_timing(pieces[0]))
    for piece in pieces[1:]:
        change = _clean_task(_strip_timing(_TIME_ANSWER_LEAD.sub("", piece)))
        if change:
            task = _replace_corrected_task(task, change)
    return task


def reminder_request_withdrawn(text: str) -> bool:
    parts = _SELF_CORRECTION.split(text.replace(_CLARIFICATION, ". Точнее, "))
    return len(parts) > 1 and bool(re.fullmatch(
        r"(?:(?:лучше|вообще)\s+)*(?:ничего\s+не\s+надо|не\s+(?:надо|нужно|ставь)|"
        r"отмена|забудь|я\s+передумал[а]?|never mind|forget it)[\s.!?]*", parts[-1], re.I,
    ))


def _is_reminder_clarification(question: str, answer: str) -> bool:
    if "?" not in question or len(answer) > 500:
        return False
    if re.search(_TASK_QUESTION, question, re.I):
        task = _clean_task(_strip_timing(answer))
        if not task:
            return False
        if re.fullmatch(r'«[^»]+»|“[^”]+”|"[^"]+"', task):
            return True
        intent = analyze_dialogue_turn(answer).kind
        if intent in {"greeting", "reaction"} or (intent == "request" and not _INFINITIVE.match(task)):
            return False
        return True
    if not re.search(_TIME_QUESTION, question, re.I):
        return False
    if re.match(r"\s*(?:нет\b|не\s+(?:надо|нужно)\b|неважно\b|забудь\b|отмена\b)", answer, re.I):
        return bool(_SELF_CORRECTION.search(answer) and _TASK_TIMING.search(answer))
    bare_answer = _TIME_ANSWER_LEAD.sub("", answer)
    return bool(_TASK_TIMING.search(bare_answer) and (
        not _clean_task(_strip_timing(bare_answer)) or _SELF_CORRECTION.search(bare_answer)
    ))


def _title_words(text: str) -> set[str]:
    return set(re.findall(r"[^\W_]+(?:[-+][^\W_]+)*", text.casefold()))


def grounded_reminder_title(text: str, proposed: str = "") -> str | None:
    task = _task_from_request(text)
    if not task:
        return generic_reminder_title(text)
    # If the user leaves conflicting actions open, ask which to save.
    if re.search(r"\b(?:или|or)\b", task, re.I) and (
            re.search(r"\b(?:не знаю|не уверен[а]?|i don't know|not sure)\b", text, re.I)
            or re.search(r"^\S+(?:ть|ти|чь)\s+или\s+\S+(?:ть|ти|чь)\b", task, re.I)):
        return None
    title = _clean_task(" ".join(proposed.split()).strip("«»\"“”`*# "))
    words = _title_words(title)
    source_words = _title_words(task)
    # Model paraphrases may drop connective words and change casing. Keep the
    # user's wording if a paraphrase adds a new term or loses key details.
    glue = {"в", "на", "и", "с", "к", "за", "по", "для", "у", "а", "из", "and", "at", "the", "a", "to", "of", "for"}
    corrected = _SELF_CORRECTION.search(text) is not None
    if (not title or len(title) > min(120, len(task) + 10) or not words <= source_words
            or source_words - words - glue or (corrected and title.casefold() != task.casefold()) or "[[" in title):
        title = task
    if not title or len(title) > 500 or "[[" in title:
        return None
    return title[0].upper() + title[1:]


def resolve_reminder_time(text: str, now: datetime) -> datetime | None:
    """Ground supported dates in the request; ask instead of guessing unknown dates."""
    text = addressed_reminder_clause(text).replace(_CLARIFICATION, ". Точнее, ").casefold()
    command = reminder_command(text)
    embedded = _embedded_task_times(text, command.end() if command else 0)
    text = _TASK_TIMING.sub(lambda part: " " * len(part[0]) if part.start() in embedded else part[0], text)
    if re.search(r"\b(?:кажд\w*|ежеднев\w*|еженедел\w*|every|daily|weekly)\b", text):
        return None
    local_now = now.astimezone()
    if re.search(_MOSCOW_ZONE, text):
        local_now = now.astimezone(timezone(timedelta(hours=3)))
    elif zone := re.search(r"\b(?:utc|gmt)(?:\s*([+-])(\d{1,2})(?::([0-5]\d))?)?", text):
        offset = (int(zone[2] or 0) * 60 + int(zone[3] or 0)) * (-1 if zone[1] == "-" else 1)
        if abs(offset) > 14 * 60:
            return None
        local_now = now.astimezone(timezone(timedelta(minutes=offset)))

    if reschedule_request(text):
        text = re.sub(r"\b(?:на|в)\s+(?=(?:\d+|" + "|".join(NUMBERS) + r")\s+(?:секунд|минут|час))", "через ", text)
    elif command := reminder_command(text):
        if re.search(r"\bтаймер\b", command[0]):
            text = text[:command.end()] + re.sub(r"^\s+на\s+", " через ", text[command.end():])
    text = re.sub(r"\b(?:в|at)\s+(двадцать\s+(?:один|два|три)|" + "|".join(NUMBERS) + r")\b",
        lambda m: "в " + str(20 + NUMBERS[m[1].split()[1]] if m[1].startswith("двадцать ") else NUMBERS[m[1]]), text)
    text = re.sub(r"\b(?:в\s+)?полдень\b|\b(?:at\s+)?noon\b", "в 12:00", text)
    text = re.sub(r"\b(?:в\s+)?полночь\b|\b(?:at\s+)?midnight\b", "в 00:00", text)
    clocks = list(re.finditer(r"\b(?:в|at)\s+(\d{1,2})(?::([0-5]\d))?(?![\d./:-])\b|(?<![\d:+-])\b(\d{1,2}):([0-5]\d)\b|\b(\d{1,2})\s*(am|pm)\b", text))
    relatives = list(RELATIVE_TIME.finditer(text))
    if clocks and relatives:
        if _SELF_CORRECTION.search(text[clocks[-1].end():relatives[-1].start()]):
            clocks = []
        elif _SELF_CORRECTION.search(text[relatives[-1].end():clocks[-1].start()]):
            for discarded in reversed(relatives):
                text = text[:discarded.start()] + " " * len(discarded[0]) + text[discarded.end():]
            relatives = []
    if any(not _SELF_CORRECTION.search(text[first.end():last.start()])
           for candidates in (relatives, clocks) for first, last in zip(candidates, candidates[1:])):
        return None
    relative = relatives[-1] if relatives else None
    days_offset = None
    if relative:
        if relative[3]:
            unit = relative[3].split()[-1]
            amount = 0.5 if relative[3].startswith(("пол", "half")) else 1
            if unit == "полчаса":
                unit = "час"
        else:
            quantity, unit = relative[1], relative[2]
            amount = NUMBERS[quantity] if quantity in NUMBERS else float(quantity.replace(",", "."))
        seconds = 1 if unit.startswith(("секунд", "second")) else 60 if unit.startswith(("минут", "minute")) else 3600 if unit.startswith(("час", "hour")) else 604800 if unit.startswith(("недел", "week")) else 86400
        if amount <= 0 or amount * seconds > 5 * 366 * 86400:
            return None
        if not clocks:
            return local_now + timedelta(seconds=amount * seconds)
        if seconds < 86400 or amount * seconds % 86400:
            return None
        days_offset = int(amount * seconds / 86400)
    if not clocks:
        return None
    clock = clocks[-1]
    hour, minute = int(clock[1] or clock[3] or clock[5]), int(clock[2] or clock[4] or 0)
    if hour > 23:
        return None
    suffix = text[clock.end():].lstrip()
    qualifier_match = re.match(r"(?:час(?:а|ов)?\s+)?(утра|утром|вечера|вечером|дня|ночи|am|pm)\b", suffix)
    qualifier = clock[6] or (qualifier_match[1] if qualifier_match else "")
    if qualifier:
        if hour > 12:
            return None
        if qualifier in {"pm", "вечера", "вечером", "дня"}:
            hour = hour % 12 + 12
        else:
            # 'Tomorrow at twelve at night' can mean either edge of tomorrow.
            # Ask for an explicit date/00:00 rather than silently choosing noon.
            if hour == 12 and qualifier == "ночи":
                return None
            hour %= 12
    elif clock[1] and not clock[2] and 0 < hour < 12:
        return None

    target = local_now.replace(hour=hour, minute=minute, second=0, microsecond=0)
    without_clock = text[:clock.start()] + " " + text[clock.end():]
    if iso := re.search(r"\b(\d{4})-(\d{2})-(\d{2})\b", without_clock):
        year, month, day = map(int, iso.groups())
    else:
        numeric = re.search(r"(?<![\d:])(\d{1,2})[./-](\d{1,2})(?:[./-](\d{4}))?(?![\d:])", without_clock)
        named = re.search(r"\b(\d{1,2})(?:st|nd|rd|th)?\s*(" + "|".join(_MONTHS) + r")(?:\s+(\d{4}))?\b", without_clock)
        month_first = re.search(r"\b(" + "|".join(_MONTHS) + r")\s+(\d{1,2})(?:st|nd|rd|th)?(?:,?\s+(\d{4}))?\b", without_clock)
        day_only = re.search(r"\b(\d{1,2})\s*(?:-?го|числа|st|nd|rd|th)\b", without_clock)
        if numeric or named or month_first:
            date = numeric or named or month_first
            day = int(date[2] if month_first and not numeric and not named else date[1])
            month = int(date[2]) if numeric else _MONTHS[date[2] if named else date[1]]
            year = int(date[3]) if date[3] else local_now.year
            if not 1 <= month <= 12 or not 1 <= day <= 31:
                return None
            if not date[3]:
                for year in range(local_now.year, local_now.year + 5):
                    try:
                        if target.replace(year=year, month=month, day=day) > now:
                            break
                    except ValueError:
                        continue
                else:
                    return None
        elif day_only:
            day = int(day_only[1])
            if not 1 <= day <= 31:
                return None
            for shift in range(13):
                month_index = local_now.month - 1 + shift
                year, month = local_now.year + month_index // 12, month_index % 12 + 1
                try:
                    candidate = target.replace(year=year, month=month, day=day)
                    if candidate.date() >= local_now.date():
                        break
                except ValueError:
                    continue
            else:
                return None
        else:
            days = list(re.finditer(r"\b(послезавтра|завтра|сегодня|day after tomorrow|tomorrow|today|" + "|".join(_WEEKDAYS) + r")\b", text))
            if days_offset is not None:
                return target + timedelta(days=days_offset)
            if days:
                when = days[-1][1]
                delta = ((_WEEKDAYS[when] - local_now.weekday()) % 7) if when in _WEEKDAYS else 2 if when in {"послезавтра", "day after tomorrow"} else 1 if when in {"завтра", "tomorrow"} else 0
                if when in _WEEKDAYS and delta == 0 and (target <= now or re.search(r"следующ|next", text)):
                    delta = 7
                return target + timedelta(days=delta)
            if re.search(r"через|следующ|месяц|год|числа|\b(?:in|next|month|year|week|" + "|".join(_MONTHS) + r")\b", without_clock):
                return None
            return target
    try:
        return target.replace(year=year, month=month, day=day)
    except ValueError:
        return None


class ReminderService:
    def __init__(self, store, publish=None, now: Callable[[], datetime] | None = None, *, enabled: bool = True):
        self.store = store
        self.publish = publish
        self.now = now or (lambda: datetime.now(UTC))
        self._announced: dict[str, datetime] = {}
        self._schema_ready = False
        self._schema_lock = Lock()
        self.connection = SkillConnection(enabled, worker=self.run, cleanup=self._announced.clear)

    def _ensure_schema(self):
        if self._schema_ready:
            return
        with self._schema_lock:
            if self._schema_ready:
                return
            with self.store._connect() as connection:
                connection.execute("""CREATE TABLE IF NOT EXISTS scheduled_reminders (
                commitment_id TEXT PRIMARY KEY REFERENCES memory_commitments(id) ON DELETE CASCADE,
                source_key TEXT NOT NULL UNIQUE, timezone_label TEXT NOT NULL,
                revision TEXT NOT NULL, delivered_at TEXT, created_at TEXT NOT NULL
            )""")
                connection.execute("""CREATE TABLE IF NOT EXISTS reminder_reschedules (
                    source_key TEXT PRIMARY KEY,
                    commitment_id TEXT NOT NULL REFERENCES scheduled_reminders(commitment_id) ON DELETE CASCADE
                )""")
            self._schema_ready = True

    def create(self, title: str, due_at: str, *, timezone_label: str = "", source_key: str | None = None) -> dict:
        self._ensure_schema()
        if source_key:
            with self.store._connect() as connection:
                existing_request = connection.execute("SELECT commitment_id FROM scheduled_reminders WHERE source_key = ?", (source_key,)).fetchone()
            if existing_request is not None:
                return self.get(existing_request["commitment_id"])
        due, now = utc_date(due_at), self.now()
        if due <= now or due > now + timedelta(days=366 * 5):
            raise ValueError("Выберите будущую дату в пределах пяти лет.")
        title = title.strip()
        if not title or len(title) > 500:
            raise ValueError("Укажите короткий текст напоминания.")
        key = source_key or uuid4().hex
        identifier = uuid5(NAMESPACE_URL, "iris:reminder:" + key).hex
        with self.store.consolidation_transaction() as connection:
            existing = connection.execute("SELECT commitment_id FROM scheduled_reminders WHERE source_key = ?", (key,)).fetchone()
            if existing is None:
                self.store.create_commitment({"id": identifier, "kind": "open_loop", "title": title,
                    "due_at": due.isoformat(), "confidence": 1, "user_locked": True, "extractor_version": "reminder-v1"})
                connection.execute("INSERT INTO scheduled_reminders VALUES (?, ?, ?, ?, NULL, ?)",
                    (identifier, key, timezone_label or datetime.fromisoformat(due_at.replace("Z", "+00:00")).tzname(), uuid4().hex, now.isoformat()))
        item = self.get(identifier)
        if existing is None and self.publish is not None:
            self.publish("reminder.created", "info", "Напоминание сохранено", item)
        return item

    def list(self, *, due_only: bool = False) -> list[dict]:
        self._ensure_schema()
        with self.store._connect() as connection:
            rows = connection.execute("""SELECT c.*, r.timezone_label, r.revision AS delivery_token, r.delivered_at
                FROM memory_commitments c JOIN scheduled_reminders r ON c.id = r.commitment_id
                ORDER BY c.due_at, c.created_at""").fetchall()
        items = [dict(row) for row in rows]
        if due_only:
            items = [row for row in items if row["status"] == "open" and row["delivered_at"] is None and utc_date(row["due_at"]) <= self.now()]
        return items

    def get(self, identifier: str) -> dict:
        item = next((row for row in self.list() if row["id"] == identifier), None)
        if item is None:
            raise KeyError(identifier)
        return item

    def for_request(self, source_key: str) -> dict | None:
        self._ensure_schema()
        with self.store._connect() as connection:
            row = connection.execute("SELECT commitment_id FROM scheduled_reminders WHERE source_key = ?", (source_key,)).fetchone()
        return self.get(row["commitment_id"]) if row else None

    def reschedule(self, source_id: str, due: datetime) -> dict | None:
        self._ensure_schema()
        key = "turn:" + source_id
        with self.store.consolidation_transaction() as connection:
            previous = connection.execute(
                "SELECT commitment_id FROM reminder_reschedules WHERE source_key = ?", (key,),
            ).fetchone()
            if previous is not None:
                return self.get(previous["commitment_id"])
            target = connection.execute("""
                SELECT r.commitment_id, c.status
                FROM scheduled_reminders r
                JOIN memory_commitments c ON c.id = r.commitment_id
                JOIN conversation_messages origin ON r.source_key = 'turn:' || origin.id
                JOIN conversation_messages request ON request.id = ?
                WHERE origin.session_id = request.session_id
                  AND origin.sequence_no < request.sequence_no
                ORDER BY origin.sequence_no DESC LIMIT 1
            """, (source_id,)).fetchone()
            if target is None:
                return None
            identifier = target["commitment_id"]
            if target["status"] != "open":
                return self.get(identifier)
            if due <= self.now():
                return {"status": "time_passed"}
            self.update(identifier, due_at=due.isoformat())
            connection.execute("UPDATE scheduled_reminders SET timezone_label = ? WHERE commitment_id = ?",
                               (due.tzname(), identifier))
            connection.execute("INSERT INTO reminder_reschedules VALUES (?, ?)", (key, identifier))
            return self.get(identifier)

    def update(
        self, identifier: str, *, title: str | None = None, status: str | None = None, due_at: str | None = None,
        delivery_token: str | None = None,
    ) -> dict:
        self._ensure_schema()
        if status is not None and status not in {"open", "completed", "cancelled"}:
            raise ValueError("Неизвестное состояние напоминания.")
        if title is not None:
            title = title.strip()
            if not title or len(title) > 500:
                raise ValueError("Укажите текст напоминания.")
        due = utc_date(due_at) if due_at else None
        if due and (due <= self.now() or due > self.now() + timedelta(days=366 * 5)):
            raise ValueError("Выберите будущую дату в пределах пяти лет.")
        with self.store.consolidation_transaction() as connection:
            current = self.get(identifier)
            if delivery_token is not None and current["delivery_token"] != delivery_token:
                raise ValueError("Срок или состояние напоминания уже изменились.")
            changes = {key: value for key, value in {
                "title": title if title != current["title"] else None,
                "status": status,
                "due_at": due.isoformat() if due else None,
            }.items() if value is not None}
            if not changes:
                return current
            self.store.update_commitment(identifier, changes)
            if "due_at" in changes or "status" in changes:
                connection.execute("UPDATE scheduled_reminders SET revision = ?, delivered_at = NULL WHERE commitment_id = ?", (uuid4().hex, identifier))
            elif current["delivered_at"] is None:
                # Invalidate an in-flight notification if a pending reminder
                # is edited. Editing an already delivered reminder stays quiet.
                connection.execute("UPDATE scheduled_reminders SET revision = ? WHERE commitment_id = ?", (uuid4().hex, identifier))
        return self.get(identifier)

    def acknowledge(self, identifier: str, token: str) -> bool:
        self._ensure_schema()
        with self.store._connect() as connection:
            now = self.now().astimezone(UTC).isoformat()
            cursor = connection.execute("""
                UPDATE scheduled_reminders SET delivered_at = ?
                WHERE commitment_id = ? AND revision = ? AND delivered_at IS NULL
                  AND EXISTS (SELECT 1 FROM memory_commitments c
                              WHERE c.id = scheduled_reminders.commitment_id AND c.status = 'open' AND c.due_at <= ?)
            """, (now, identifier, token, now))
            return cursor.rowcount == 1

    def _publish_due(self, items):
        if self.publish is None:
            return
        for item in items:
            token = item["delivery_token"]
            if token in self._announced and self.now() - self._announced[token] < timedelta(seconds=30):
                continue
            self.publish("reminder.due", "info", "Пришло время напоминания", item)
            self._announced[token] = self.now()
        cutoff = self.now() - timedelta(minutes=2)
        for token in list(self._announced):
            if self._announced[token] <= cutoff:
                del self._announced[token]

    def tick(self):
        if self.publish is not None and self.connection.enabled:
            self._publish_due(self.list(due_only=True))

    async def run(self):
        while True:
            try:
                if self.publish is not None:
                    items = await finish_thread_call(self.list, due_only=True)
                    if self.connection.enabled:
                        self._publish_due(items)
            except Exception:
                # An unavailable database must not terminate the delivery loop.
                import logging
                logging.getLogger(__name__).exception("Reminder delivery tick failed")
            await asyncio.sleep(5)


class ReminderTurn:
    def __init__(self, service: ReminderService, text: str, context, source_id: str | None):
        self.connection = service.connection
        self.revision = self.connection.revision
        self.text, self.resumed = _contextual_reminder_request(text, context)
        self.recognized = explicit_reminder(self.text)
        self.source_id = source_id

    @property
    def active(self) -> bool:
        return self.connection.matches(self.revision) and self.recognized

    def direct_call(self) -> SkillCall | None:
        if not self.active:
            return None
        clause = addressed_reminder_clause(self.text)
        addressed = clause != self.text
        self.text = clause
        if addressed or self.resumed:
            title = grounded_reminder_title(self.text) or "Напоминание"
        else:
            title = generic_reminder_title(self.text)
        if reschedule_request(self.text) or reminder_request_withdrawn(self.text) or not explicit_reminder_time(self.text):
            title = title or "Напоминание"
        if title is None:
            return None
        return SkillCall(name="create_reminder", arguments={"title": title})

    def reply(self, metadata: dict | None, model_reply: str = "") -> str | None:
        return failed_reminder_reply(metadata, self.text, model_reply) if self.active else None


def reminder_skill(service: ReminderService, context: Callable[[], dict]) -> Skill:
    async def execute(args: ReminderSkillArguments, current: dict):
        text = addressed_reminder_clause(current.get("text", ""))
        if not explicit_reminder(text) or not current.get("source_id"):
            return {"status": "not_requested", "message": "Напоминание не создано: нужна явная просьба пользователя."}
        source_key = "turn:" + str(current["source_id"])
        rescheduling = reschedule_request(text)
        existing = None if rescheduling else await asyncio.to_thread(service.for_request, source_key)
        if existing is not None and existing["status"] != "open":
            return {"status": existing["status"], "id": existing["id"]}
        if existing is None and reminder_request_withdrawn(text):
            return {"status": "withdrawn"}
        requested_at = service.now()
        due = resolve_reminder_time(text, requested_at) if existing is None else None
        if existing is None and due is None:
            return {"status": "needs_time", "rescheduled": rescheduling}
        due_at = due.isoformat() if due else existing["due_at"]
        if not rescheduling and existing is None and utc_date(due_at) <= service.now():
            return {"status": "time_passed", "message": "Это время уже прошло. Уточни будущую дату, напоминание не создано."}
        if rescheduling:
            item = await finish_thread_call(service.reschedule, str(current["source_id"]), due)
            if item is None:
                return {"status": "target_missing"}
            if item["status"] == "time_passed":
                return item
        else:
            if existing is None:
                title = grounded_reminder_title(text, args.title)
                if title is None or (
                    current.get("resumed") and not _task_from_request(text) and title in {"Напоминание", "Reminder"}
                ):
                    return {"status": "needs_task"}
                item = await finish_thread_call(service.create, title, due_at,
                    timezone_label=datetime.fromisoformat(due_at).tzname(), source_key=source_key)
            else:
                item = existing
        if item["status"] != "open":
            return {"status": item["status"], "id": item["id"]}
        display_zone = due.tzinfo if due else datetime.fromisoformat(item["due_at"]).tzinfo
        if zone := re.fullmatch(r"UTC([+-])(\d{2}):(\d{2})", item["timezone_label"]):
            minutes = (int(zone[2]) * 60 + int(zone[3])) * (-1 if zone[1] == "-" else 1)
            display_zone = timezone(timedelta(minutes=minutes))
        return {"status": "scheduled", "id": item["id"], "title": item["title"], "due_at": item["due_at"],
            "display_due_at": utc_date(item["due_at"]).astimezone(display_zone).isoformat(),
            "timezone_label": item["timezone_label"], "rescheduled": rescheduling,
            "requested_at": requested_at.isoformat(),
            "relative": bool(due and (item["title"] == "Таймер" or (
                RELATIVE_TIME.search(text.casefold()) and not re.search(CLOCK_TEXT, text, re.I)
            ))),
            "corrected": bool(_SELF_CORRECTION.search(text.split(_CLARIFICATION, 1)[0])),
            "explicit_timezone": bool(re.search(_TIME_ZONE, text, re.I))}

    async def connected_execute(args: ReminderSkillArguments):
        current = context()
        revision = current.get("revision", service.connection.revision)
        return await service.connection.run(revision, lambda: execute(args, current))

    def available():
        if not service.connection.enabled:
            return False
        current = context()
        return (service.connection.matches(current.get("revision", service.connection.revision))
                and explicit_reminder(current.get("text", "")))

    return Skill("create_reminder", "Поставь напоминание, будильник или таймер по явной просьбе. "
        "Сначала пойми, что человек в итоге просит после оговорок и исправлений. Передай итоговую задачу "
        "в title. Срок и успешность проверяет приложение.",
        ReminderSkillArguments, connected_execute, available)
