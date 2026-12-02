from __future__ import annotations

import re

import pytest

from apps.backend.app.voice.zonos3_normalizer import normalize_for_zonos3

FORBIDDEN_CHARS_RE = re.compile(r"[0-9%₽$€£¥₴₸°№§©@≈≠≤≥±÷×‰∞√]")


def assert_clean_russian_spoken(text: str) -> None:
    assert not FORBIDDEN_CHARS_RE.search(text), f"Unexpanded digit or symbol in: {text!r}"
    assert "<ru>" not in text and "</ru>" not in text, f"Unexpected SSML tag in: {text!r}"
    assert "<en>" not in text and "</en>" not in text, f"Unexpected SSML tag in: {text!r}"
    assert "\u0301" not in text, f"Unexpected combining stress mark in: {text!r}"
    assert not re.search(r"[А-Яа-яЁё]\+[А-Яа-яЁё]|\+[А-Яа-яЁё]", text), f"Unexpected + stress in: {text!r}"


def test_zonos3_normalizer_preserves_plain_russian_text() -> None:
    source = "Привет, тест! Всё уже готово — можем начинать."
    assert normalize_for_zonos3(source) == source


def test_zonos3_normalizer_strips_tags_and_stress_marks() -> None:
    normalized = normalize_for_zonos3("<ru>з+амок и замо́к в 2026 году</ru>")
    assert_clean_russian_spoken(normalized)
    assert "замок и замок" in normalized
    assert "двадцать шестом" in normalized


@pytest.mark.parametrize(
    ("source", "expected_fragment"),
    [
        ("6 ноября", "шестое ноября"),
        ("Сегодня 6 ноября", "шестое ноября"),
        ("Завтра 21 декабря", "двадцать первое декабря"),
        ("Перенесли на 6 ноября", "шестое ноября"),
        ("Встреча 6 ноября", "шестого ноября"),
        ("До 6 ноября", "шестого ноября"),
        ("К 6 ноября", "шестому ноября"),
        ("6 ноября 2026 года", "шестое ноября две тысячи двадцать шестого года"),
    ],
)
def test_zonos3_normalizer_day_month_dates(source: str, expected_fragment: str) -> None:
    normalized = normalize_for_zonos3(source)
    assert_clean_russian_spoken(normalized)
    assert expected_fragment in normalized.lower()


@pytest.mark.parametrize(
    ("source", "expected_fragment"),
    [
        ("06.11.2026", "ноября две тысячи двадцать шестого года"),
        ("Сегодня 06.11.2026 года", "ноября две тысячи двадцать шестого года"),
        ("Встреча 2026-11-06 г.", "шестого ноября две тысячи двадцать шестого года"),
        ("от 01/05/2025", "мая две тысячи двадцать пятого года"),
    ],
)
def test_zonos3_normalizer_numeric_dates_without_duplicate_goda(source: str, expected_fragment: str) -> None:
    normalized = normalize_for_zonos3(source)
    assert_clean_russian_spoken(normalized)
    assert expected_fragment in normalized.lower()
    assert "года года" not in normalized.lower()


@pytest.mark.parametrize(
    "source",
    [
        "В 2026 году выйдет релиз, а 2027 год будет ещё быстрее.",
        "Вспоминаю 1990-е годы и музыку 90-х.",
        "В 14:05 созвон, потом в 09:00 и в 18:30:15 отчёт, длится 14 ч 30 мин.",
        "Позвони на +7 (999) 123-45-67 или на 8-800-555-35-35.",
        "Бюджет вырос с 2 500 до 1 000 000.",
        "Версия v2.5.1 поднята на 192.168.0.1 при экране 1920×1080 и 1280x720.",
    ],
)
def test_zonos3_normalizer_years_times_phones_thousands_versions_ips(source: str) -> None:
    normalized = normalize_for_zonos3(source)
    assert_clean_russian_spoken(normalized)


def test_zonos3_normalizer_roman_numerals_only_in_russian_contexts() -> None:
    normalized = normalize_for_zonos3("XXI век, глава IV, Екатерина II и Пётр I, но REST API жив.")
    assert_clean_russian_spoken(normalized)
    assert "двадцать первый век" in normalized.lower()
    assert "REST" in normalized
    assert "API" in normalized or "эй" in normalized.lower()


@pytest.mark.parametrize(
    ("source", "expected_fragment"),
    [
        ("1-й шаг и 2-е место, 3-го числа в 10-м доме.", "первый"),
        ("Рост 5–10% и от 5 до 10 минут.", "процент"),
        ("Интервал с 10 до 15 секунд, 5-10 градусов.", "десяти"),
    ],
)
def test_zonos3_normalizer_ordinals_and_ranges(source: str, expected_fragment: str) -> None:
    normalized = normalize_for_zonos3(source)
    assert_clean_russian_spoken(normalized)
    assert expected_fragment in normalized.lower()


@pytest.mark.parametrize(
    "source",
    [
        "Чек 150 ₽, скидка 1 250 руб. и 50 коп.",
        "Подписка стоит $50, а баланс 100 USD.",
        "Билет €25 или 25 EUR, плюс £10, ¥500, 100 ₴ и 1000 ₸.",
        "Выручка 2,5 млн ₽.",
    ],
)
def test_zonos3_normalizer_currencies(source: str) -> None:
    normalized = normalize_for_zonos3(source)
    assert_clean_russian_spoken(normalized)


@pytest.mark.parametrize(
    "source",
    [
        "На улице -15°C, вчера было +23.5 °C, в США 98,6 °F, угол 90°.",
        "Загрузка 12.5%, примесь 5‰.",
        "Осталась 1/2 торта и 3/4 пути, пи около 3.14, дельта -0,5.",
        "Ответ придёт до 2 мин и за 1 сек, вес 5 кг, файл 100 МБ, скорость 10 км/ч.",
    ],
)
def test_zonos3_normalizer_temps_percents_fractions_decimals_units(source: str) -> None:
    normalized = normalize_for_zonos3(source)
    assert_clean_russian_spoken(normalized)


def test_zonos3_normalizer_preposition_unit_declension() -> None:
    assert "до двух минут" in normalize_for_zonos3("до 2 мин").lower()
    assert "за одну секунду" in normalize_for_zonos3("за 1 сек").lower()


@pytest.mark.parametrize(
    "source",
    [
        "Задача № 5 под тегом #42.",
        "2 + 2 = 4, 5 - 3 = 2, 6 ÷ 2 = 3, 3 × 4 = 12, 2^3 = 8, 2 ** 4 = 16.",
        "a ≈ 3, x ≠ y, x ≤ 10, x ≥ 5, x != 0, x <= 10, x >= 5, погрешность 10 ± 2.",
        "A & B, почта user@mail, © 2026, § 12, ~10 секунд, ∞, √16 и π.",
        "ул. Ленина, д. 5, кв. 12, тел. 123-45-67, т.е. книги, тетради и т.д.",
    ],
)
def test_zonos3_normalizer_symbols_math_and_abbreviations(source: str) -> None:
    normalized = normalize_for_zonos3(source)
    assert_clean_russian_spoken(normalized)


def test_zonos3_normalizer_converts_dictionary_accents_to_unicode() -> None:
    normalized = normalize_for_zonos3(
        "Замок открыл доступ к API на 6 ноября. Ёлка.",
        {"замок": "за́мок", "API": "+эй пи +ай", "ёлка": "+ёлка"},
    )
    assert_clean_russian_spoken(normalized.replace("\u0301", ""))
    assert "за́мок" in normalized
    assert "э́й пи а́й" in normalized
    assert normalized.endswith("ёлка.")
    assert "шестое ноября" in normalized.lower()
