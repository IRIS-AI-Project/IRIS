"""Local recognition of explicit actions, independent of skill activation."""

import re

from apps.backend.app.skills.connection import REMINDERS_TITLE, unavailable_reply


_REMINDER_OBJECT = r"(?:напоминание|будильник|таймер)"
SPOKEN_FILLER = r"(?:я\s+не\s+знаю|не\s+знаю|ну|там|типа|пожалуйста|бля(?:ть|дь))"
_REQUEST_FILLER = rf"(?:мне|еще|ещё|раз|просто|это|этот|его|ирис|iris|наверное|получается|{SPOKEN_FILLER})"
_ACTION_GAP = rf"(?:[\s,–—-]+{_REQUEST_FILLER})*[\s,–—-]+"
_REMINDER_PREAMBLE = re.compile(
    rf"[\s,–—-]*(?:(?:ирис|iris|слушай|эй|так|ага|да|и|а|ты|ещё|еще|тогда|лучше|{SPOKEN_FILLER})[\s,:–—-]+)*",
    re.I,
)
_REMINDER_REQUEST = re.compile(
    rf"\b(?:напомни(?:те)?|remind\s+me|"
    rf"(?:поставь|создай|заведи|измени|перенеси|сдвинь){_ACTION_GAP}{_REMINDER_OBJECT}|"
    rf"мож(?:ешь|ете){_ACTION_GAP}(?:напомнить|"
    rf"(?:поставить|создать|завести|изменить|перенести|сдвинуть){_ACTION_GAP}{_REMINDER_OBJECT}|"
    rf"{_REMINDER_OBJECT}{_ACTION_GAP}(?:поставить|создать|завести)))\b",
    re.I,
)
_INDIRECT_REQUEST = re.compile(r"\b(?:если|как|почему|что|цитата|фраз[ау]|слова|сказал[аи]?|спросил[аи]?)\b", re.I)
_IRIS_ADDRESS = re.compile(r"\b(?:ирис|iris)\b(?=[\s,:–—-])", re.I)
_NEGATION = re.compile(r"\bне\b", re.I)


def _request_prefix(text: str, end: int) -> str:
    return re.split(r"[.!?;\n]", text[:end])[-1]


def _address_boundary(prefix: str) -> int:
    # Speech recognition can omit punctuation between an aside and a new
    # address to Iris. Negation in that aside does not negate the new request.
    if not _NEGATION.search(prefix) or _INDIRECT_REQUEST.search(prefix):
        return 0
    for address in reversed(list(_IRIS_ADDRESS.finditer(prefix))):
        before = prefix[:address.start()]
        lead = prefix[address.end():].lstrip(" ,:–—-")
        if (_NEGATION.search(before) and not re.search(r"\b(?:не|кроме)\s*$", before, re.I)
                and _REMINDER_PREAMBLE.fullmatch(lead)):
            return address.start()
    return 0


def reminder_command(text: str) -> re.Match | None:
    # Quoted instructions and questions about capabilities are not commands.
    unquoted = re.sub(r'«[^»]*»|“[^”]*”|"[^"]*"', lambda m: " " * len(m[0]), text)
    if re.search(r"\b(?:не\s+напоминай|не\s+надо\s+напоминать)\b", unquoted, re.I):
        return None
    for match in _REMINDER_REQUEST.finditer(unquoted):
        prefix = _request_prefix(unquoted, match.start())
        prefix = prefix[_address_boundary(prefix):]
        prefix = re.sub(r"^\s*не[т]?[\s,]+лучше\b", "", prefix, flags=re.I)
        if _INDIRECT_REQUEST.search(prefix) or _NEGATION.search(prefix):
            continue
        suffix = unquoted[match.end():]
        if (not re.search(_REMINDER_OBJECT, match[0], re.I)
                and re.match(r"^[\s,:]*(?:(?:мне|пожалуйста)[\s,:]+)*(?:как|когда|где|о\s+ч[её]м|почему|что|кто|как(?:ой|ая|ое)|what|when|who|where|why|how)\b", suffix, re.I)
                and not re.search(rf"{CLOCK_TEXT}|{RELATIVE_TIME.pattern}", suffix, re.I)):
            continue
        if match[0].casefold().startswith("мож") or _REMINDER_PREAMBLE.fullmatch(prefix):
            return match
    return None


def explicit_reminder(text: str) -> bool:
    return reminder_command(text) is not None


_RESUME_ACTION = re.compile(
    r"(?:(?:ну|да|нет?|ага|так|давай|ирис)[\s,]+)*"
    r"(?:(?:попробуй(?:те)?|повтори(?:те)?|сделай(?:те)?)\s+(?:(?:это|теперь)\s+)?"
    r"(?:ещ[её]\s+раз|снова|заново)|"
    r"(?:теперь\s+)?я\s+(?:(?:уже|его|е[её]|навык)\s+)*(?:включил[аи]?|подключил[аи]?)"
    r"(?:\s+(?:его|е[её]|навык|уже))*|try\s+again|i\s+(?:already\s+)?enabled\s+it)"
    r"[\s.!?]*",
    re.I,
)


def resumes_action(text: str) -> bool:
    return bool(_RESUME_ACTION.fullmatch(text.strip()))


def reminder_was_disabled(reply: str) -> bool:
    return reply.strip() == unavailable_reply(REMINDERS_TITLE)


def recent_dialogue_pairs(text: str, context):
    turns = [message for message in context if getattr(message, "role", "") in {"user", "assistant"}]
    if turns and turns[-1].role == "user" and turns[-1].content.strip() == text.strip():
        turns.pop()
    for index in range(len(turns) - 1, max(-1, len(turns) - 8), -2):
        if index < 1:
            break
        reply, request = turns[index], turns[index - 1]
        if reply.role != "assistant" or request.role != "user":
            break
        yield request.content, reply.content


def retries_disabled_reminder(text: str, context) -> bool:
    for request, reply in recent_dialogue_pairs(text, context):
        if not (resumes_action(text) and reminder_was_disabled(reply)):
            break
        if explicit_reminder(request):
            return True
        text = request
    return False


def explicitly_named_skill(text: str, title: str) -> bool:
    return bool(re.fullmatch(
        rf'\s*(?:(?:ирис|iris)[\s,:]+)?(?:(?:включи|подключи|используй|открой|как (?:включить|подключить))\s+|'
        rf'(?:доступен\s+ли|работает\s+ли)\s+)?навык\s+[«„“"]?{re.escape(title)}[»“”"]?[\s.!?]*',
        text, re.I,
    ))


_EXTERNAL_EDIT = re.compile(
    r"\s*(?:(?:ирис|iris|слушай|пожалуйста|можешь)[\s,:]+)*"
    r"(?:сдела(?:й|ть)|сократ(?:и|ить)|исправ(?:ь|ить)|поправ(?:ь|ить)|перепиш(?:и|ите)|"
    r"переписать|перевед(?:и|ите)|перевести|отредактиру(?:й|йте)|отредактировать|"
    r"причеши|оформи|перефразируй|обработай|улучши|проверь|почисти|укороти)[\s,]+"
    r"(?:(?:пожалуйста|мне|этот|то\s*,?\s*что)\s*,?\s+)*"
    r"(?:выделенное\b|выделение\b|выделил[аи]?\b|выделен\w*\s+(?:текст\w*|"
    r"фрагмент\w*|абзац\w*|строк\w*|предложени\w*)|текст\s+(?:в\s+другом\s+окне|из\s+буфера\s+обмена))",
    re.I,
)


def explicit_external_edit(text: str) -> bool:
    return bool(_EXTERNAL_EDIT.match(text))


def addressed_reminder_clause(text: str) -> str:
    command = reminder_command(text)
    if command is not None:
        prefix = _request_prefix(command.string, command.start())
        boundary = _address_boundary(prefix)
        if boundary:
            return text[command.start() - len(prefix) + boundary:]
    return text

NUMBERS = dict(zip(
    "один два три четыре пять шесть семь восемь девять десять одиннадцать двенадцать тринадцать четырнадцать пятнадцать шестнадцать семнадцать восемнадцать девятнадцать двадцать".split(), range(1, 21)))
NUMBERS.update(dict(zip("one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen seventeen eighteen nineteen twenty".split(), range(1, 21))))
NUMBERS.update({"одну": 1, "одна": 1, "две": 2, "час": 1, "полтора": 1.5, "полторы": 1.5})
NUMBERS.update({"тридцать": 30, "сорок": 40, "пятьдесят": 50, "шестьдесят": 60})

# Consume a spoken restart with the duration it introduces. A standalone
# preposition such as "через мост" still belongs to the task.
RELATIVE_TIME = re.compile(
    rf"\b(?:через[\s,]+(?:(?:через|{SPOKEN_FILLER}|эм|э|наверное|получается)[\s,]+)*"
    r"|in[\s,]+(?:(?:in|uh|um)[\s,]+)*)"
    r"(?:(\d+(?:[.,]\d+)?|" + "|".join(NUMBERS) +
    r")\s*(секунд\w*|минут\w*|час\w*|дн\w*|день|недел\w*|seconds?|minutes?|hours?|days?|weeks?)"
    r"|(полчаса|час|минуту|секунду|half\s+an?\s+hour|an?\s+(?:hour|minute|second)))\b",
)

_CLOCK_WORDS = "|".join(NUMBERS)
CLOCK_TEXT = (
    rf"\b(?:в|at)\s+(?:\d{{1,2}}(?::[0-5]\d)?(?![\d./:-])|двадцать\s+(?:один|два|три)|{_CLOCK_WORDS})\b"
    r"|(?<![\d:+-])\b\d{1,2}:[0-5]\d\b|\b\d{1,2}\s*(?:am|pm)\b"
    r"|\b(?:в\s+)?(?:полдень|полночь)\b|\b(?:at\s+)?(?:noon|midnight)\b"
)
