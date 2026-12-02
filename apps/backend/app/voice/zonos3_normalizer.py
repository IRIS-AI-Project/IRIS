"""Russian text normalization for Zonos3 TTS.

Zonos3 does not ship a Russian text-normalization frontend and previously ran
server-side German text normalization on raw digits and symbols. This module
expands numbers, dates, times, ordinals, ranges, phone numbers, currencies,
measurements, abbreviations, Roman numerals, and symbols into spoken Russian
words. Only explicit dictionary pronunciation overrides can add a stress hint.
"""

from __future__ import annotations

import re
import unicodedata

from num2words import num2words

from apps.backend.app.voice.lexicon import DEFAULT_PRONUNCIATIONS, split_pronunciation_overrides

_COMBINING_ACUTE = "\u0301"
_ZERO_WIDTH_RE = re.compile(r"[\u00ad\u200b\u200c\u200d\ufeff]")
_NON_BREAKING_SPACE_RE = re.compile(r"[\u00a0\u2007\u202f\u2009]")
_XML_LANG_TAG_RE = re.compile(r"</?(?:ru|en)>", re.IGNORECASE)
_CYRILLIC_STRESS_PLUS_RE = re.compile(
    r"(?<=[А-Яа-яЁё])\+(?=[А-Яа-яЁё])|(?<![\dA-Za-z=])\+(?=[аеёиоуыэюяАЕЁИОУЫЭЮЯ])"
)
_STRESSED_VOWEL_RE = re.compile(r"\+([аеёиоуыэюяАЕЁИОУЫЭЮЯ])")
_WORD_HYPHEN_RE = re.compile(r"(?<=\w)[\u2010\u2011\u2012\u2013](?=\w)")

_MARKDOWN_PAIR_RE = re.compile(r"(\*\*|__)(.+?)\1")

_MONTH_GENITIVE: dict[int, str] = {
    1: "января",
    2: "февраля",
    3: "марта",
    4: "апреля",
    5: "мая",
    6: "июня",
    7: "июля",
    8: "августа",
    9: "сентября",
    10: "октября",
    11: "ноября",
    12: "декабря",
}

_MONTH_WORDS_PATTERN = (
    r"январ[ьяюем]|феврал[ьяюем]|март[ауе]?|апрел[ьяюем]|"
    r"ма[йяюем]|июн[ьяюем]|июл[ьяюем]|август[ауе]?|"
    r"сентябр[ьяюем]|октябр[ьяюем]|ноябр[ьяюем]|декабр[ьяюем]"
)

_NOMINATIVE_DATE_LEADS = (
    "сегодня",
    "завтра",
    "послезавтра",
    "вчера",
    "позавчера",
    "теперь",
    "сейчас",
    "это",
    "будет",
    "было",
    "стало",
    "дата",
    "число",
    "день",
    "на",
    "по",
    "за",
    "про",
    "через",
)
_GENITIVE_DATE_LEADS = (
    "от",
    "до",
    "с",
    "со",
    "после",
    "около",
    "накануне",
    "без",
    "из",
    "среди",
    "вместо",
    "кроме",
    "ранее",
    "позднее",
)
_DATIVE_DATE_LEADS = ("к", "ко")

_PHONE_RE = re.compile(
    r"(?<!\w)(?:(\+\s*7|\b8)[\s-]*)?\(?\s*(\d{3})\s*\)?[\s-]+(\d{3})[\s-]+(\d{2})[\s-]+(\d{2})(?!\w)"
)

_THOUSANDS_GROUP_RE = re.compile(r"(?<![\d.,:/-])(\d{1,3}(?: \d{3})+)(?![.,:/-]\d)(?!\d)")

_ISO_DATE_RE = re.compile(
    r"(?i)(?:(?P<prep>\b[а-яё]+)\s+)?"
    r"(?<!\d)(\d{4})-(\d{1,2})-(\d{1,2})(?!\d)(?!\s*[-–]\s*\d)"
    r"(?:\s+(?:года|год|г\.))?"
)
_DOTTED_DATE_RE = re.compile(
    r"(?i)(?:(?P<prep>\b[а-яё]+)\s+)?"
    r"(?<!\d)(?<!\.)(\d{1,2})\.(\d{1,2})\.(\d{4})(?!\d)(?!\.\d)"
    r"(?:\s+(?:года|год|г\.))?"
)
_SLASHED_DATE_RE = re.compile(
    r"(?i)(?:(?P<prep>\b[а-яё]+)\s+)?"
    r"(?<!\d)(\d{1,2})/(\d{1,2})/(\d{4})(?!\d)"
    r"(?:\s+(?:года|год|г\.))?"
)

_DATE_RANGE_MONTH_RE = re.compile(
    rf"(?i)(?P<lead>\b[сc]\s+)?(?<!\d)(\d{{1,2}})\s*[–—-]\s*(\d{{1,2}})\s+(?P<month>{_MONTH_WORDS_PATTERN})(?![а-яё])"
)
_DATE_DAY_MONTH_RE = re.compile(
    rf"(?i)(?:(?P<lead>\b[а-яё]+)(?P<sep>\s*(?:[:—-]\s*)?))?(?<!\d)(?P<day>\d{{1,2}})(?:-?(?:го|е|м|му|ое|ого))?\s+(?P<month>{_MONTH_WORDS_PATTERN})(?![а-яё])"
    rf"(?:\s+(?P<year>\d{{4}})\s*(?:г\.|года|год|г\b))?"
)

_YEAR_SPAN_RE = re.compile(
    r"(?i)\b([сc])\s+(\d{4})\s+по\s+(\d{4})\s+(гг\.|год(?:ы|а)?|г\.?)\b"
)
_YEAR_PREP_RE = re.compile(
    r"(?i)\b(в|во|на|к|ко|до|с|со|от|после|около)\s+(\d{4})\s+(год[ауе]?|г\.)(?![\w.])"
)
_YEAR_PLAIN_RE = re.compile(r"(?i)(?<!\d)(\d{4})\s+(год[ауе]?|г\.)(?![\w.])")
_YEAR_DECADE_RE = re.compile(r"(?i)(?<!\d)(\d{4})-(?:х|е|х\b|е\b)")

_TIME_RE = re.compile(r"(?<!\d)(\d{1,2}):(\d{2})(?::(\d{2}))?(?!\d)")

_IP_OR_MULTI_VER_RE = re.compile(
    r"(?i)(?P<prefix>\bv\.?\s*)?(?<!\d)(\d+(?:\.\d+){2,})(?!\d)"
)
_LABELED_VER_RE = re.compile(
    r"(?i)(?P<label>\b(?:v\.?|верси[яиюей]|python|node|nodejs|react|fastapi|cuda|zonos3?|teratts|gpt|claude|gemini|deepseek|windows|macos|ios|android)\s+)"
    r"(\d+\.\d+(?:\.\d+)*)(?!\d)"
)

_ROMAN_NOUNS: dict[str, tuple[str, str]] = {
    "век": ("masculine", "nominative"),
    "века": ("masculine", "genitive"),
    "веке": ("masculine", "prepositional"),
    "веку": ("masculine", "dative"),
    "веком": ("masculine", "instrumental"),
    "тысячелетие": ("neuter", "nominative"),
    "тысячелетия": ("neuter", "genitive"),
    "тысячелетии": ("neuter", "prepositional"),
    "квартал": ("masculine", "nominative"),
    "квартала": ("masculine", "genitive"),
    "квартале": ("masculine", "prepositional"),
    "том": ("masculine", "nominative"),
    "тома": ("masculine", "genitive"),
    "томе": ("masculine", "prepositional"),
    "класс": ("masculine", "nominative"),
    "класса": ("masculine", "genitive"),
    "классе": ("masculine", "prepositional"),
    "этап": ("masculine", "nominative"),
    "этапа": ("masculine", "genitive"),
    "этапе": ("masculine", "prepositional"),
    "уровень": ("masculine", "nominative"),
    "уровня": ("masculine", "genitive"),
    "уровне": ("masculine", "prepositional"),
    "место": ("neuter", "nominative"),
    "места": ("neuter", "genitive"),
    "месте": ("neuter", "prepositional"),
    "глава": ("feminine", "nominative"),
    "главы": ("feminine", "genitive"),
    "главе": ("feminine", "prepositional"),
    "главу": ("feminine", "accusative"),
    "часть": ("feminine", "nominative"),
    "части": ("feminine", "genitive"),
    "степень": ("feminine", "nominative"),
    "степени": ("feminine", "genitive"),
    "категория": ("feminine", "nominative"),
    "категории": ("feminine", "genitive"),
    "группа": ("feminine", "nominative"),
    "группы": ("feminine", "genitive"),
    "мировая": ("feminine", "nominative"),
    "мировой": ("feminine", "genitive"),
    "мировую": ("feminine", "accusative"),
}
_ROMAN_RULER_MASC = (
    "пётр",
    "петр",
    "александр",
    "николай",
    "иван",
    "павел",
    "фёдор",
    "федор",
    "карл",
    "генрих",
    "людовик",
    "георг",
    "вильгельм",
    "эдвард",
    "филипп",
)
_ROMAN_RULER_FEM = ("екатерина", "елизавета", "анна", "мария", "виктория")
_ROMAN_AFTER_NOUN_RE = re.compile(
    rf"(?i)\b(?P<roman>[IVXLCDM]{{1,7}})\s+(?P<noun>{'|'.join(sorted(_ROMAN_NOUNS, key=len, reverse=True))})\b"
)
_ROMAN_BEFORE_NOUN_RE = re.compile(
    r"(?i)\b(?P<noun>глав[аеуы]|част[ьи]|том[ае]?|квартал[ае]?|этап[ае]?|уровн[яеь]|групп[аеуы]|категори[яию]|верси[яию]|сери[яию])\s+"
    r"(?P<roman>[IVXLCDM]{1,7})(?!\w)"
)
_ROMAN_RULER_RE = re.compile(
    rf"(?i)\b(?P<ruler>{'|'.join(_ROMAN_RULER_MASC + _ROMAN_RULER_FEM)})\s+(?P<roman>[IVXLCDM]{{1,6}})\b"
)

_ORDINAL_ENDING_SPEC: dict[str, tuple[str, str, bool]] = {
    "ый": ("masculine", "nominative", False),
    "ий": ("masculine", "nominative", False),
    "ой": ("masculine", "nominative", False),
    "й": ("masculine", "nominative", False),
    "ая": ("feminine", "nominative", False),
    "яя": ("feminine", "nominative", False),
    "я": ("feminine", "nominative", False),
    "ое": ("neuter", "nominative", False),
    "ее": ("neuter", "nominative", False),
    "е": ("neuter", "nominative", False),
    "ого": ("masculine", "genitive", False),
    "его": ("masculine", "genitive", False),
    "го": ("masculine", "genitive", False),
    "ому": ("masculine", "dative", False),
    "ему": ("masculine", "dative", False),
    "му": ("masculine", "dative", False),
    "ом": ("masculine", "prepositional", False),
    "ем": ("masculine", "prepositional", False),
    "м": ("masculine", "prepositional", False),
    "ей": ("feminine", "genitive", False),
    "ую": ("feminine", "accusative", False),
    "юю": ("feminine", "accusative", False),
    "ю": ("feminine", "accusative", False),
    "ым": ("masculine", "instrumental", False),
    "им": ("masculine", "instrumental", False),
    "ые": ("masculine", "nominative", True),
    "ие": ("masculine", "nominative", True),
    "ых": ("masculine", "genitive", True),
    "их": ("masculine", "genitive", True),
    "х": ("masculine", "genitive", True),
    "ыми": ("masculine", "instrumental", True),
    "ими": ("masculine", "instrumental", True),
}
_ORDINAL_SUFFIX_RE = re.compile(
    rf"(?i)(?<!\d)(\d+)-({'|'.join(sorted(_ORDINAL_ENDING_SPEC, key=len, reverse=True))})(?!\w)"
)
_ORDINAL_CONTEXT_NOUNS: dict[str, tuple[str, str]] = {
    "место": ("neuter", "nominative"),
    "месте": ("neuter", "prepositional"),
    "места": ("neuter", "genitive"),
    "месту": ("neuter", "dative"),
    "этаж": ("masculine", "nominative"),
    "этаже": ("masculine", "prepositional"),
    "этажа": ("masculine", "genitive"),
    "класс": ("masculine", "nominative"),
    "классе": ("masculine", "prepositional"),
    "класса": ("masculine", "genitive"),
    "серия": ("feminine", "nominative"),
    "серии": ("feminine", "genitive"),
    "серию": ("feminine", "accusative"),
    "глава": ("feminine", "nominative"),
    "главе": ("feminine", "prepositional"),
    "главы": ("feminine", "genitive"),
    "часть": ("feminine", "nominative"),
    "части": ("feminine", "genitive"),
    "версия": ("feminine", "nominative"),
    "версии": ("feminine", "genitive"),
    "попытка": ("feminine", "nominative"),
    "попытки": ("feminine", "genitive"),
    "попытке": ("feminine", "prepositional"),
    "уровень": ("masculine", "nominative"),
    "уровне": ("masculine", "prepositional"),
    "уровня": ("masculine", "genitive"),
    "день": ("masculine", "nominative"),
    "дня": ("masculine", "genitive"),
    "дне": ("masculine", "prepositional"),
    "разе": ("masculine", "prepositional"),
    "квартал": ("masculine", "nominative"),
    "квартале": ("masculine", "prepositional"),
    "квартала": ("masculine", "genitive"),
    "строка": ("feminine", "nominative"),
    "строке": ("feminine", "prepositional"),
    "строки": ("feminine", "genitive"),
    "пункт": ("masculine", "nominative"),
    "пункте": ("masculine", "prepositional"),
    "пункта": ("masculine", "genitive"),
    "шаг": ("masculine", "nominative"),
    "шаге": ("masculine", "prepositional"),
    "шага": ("masculine", "genitive"),
}
_ORDINAL_CONTEXT_RE = re.compile(
    rf"(?i)(?<!\d)(\d+)\s+({'|'.join(sorted(_ORDINAL_CONTEXT_NOUNS, key=len, reverse=True))})\b"
)

_UNIT_SPECS: dict[str, tuple[str, tuple[str, str, str]]] = {
    # Time
    "мс": ("feminine", ("миллисекунда", "миллисекунды", "миллисекунд")),
    "сек": ("feminine", ("секунда", "секунды", "секунд")),
    "с": ("feminine", ("секунда", "секунды", "секунд")),
    "мин": ("feminine", ("минута", "минуты", "минут")),
    "ч": ("masculine", ("час", "часа", "часов")),
    "дн": ("masculine", ("день", "дня", "дней")),
    "нед": ("feminine", ("неделя", "недели", "недель")),
    "мес": ("masculine", ("месяц", "месяца", "месяцев")),
    # Distance / size
    "мм": ("masculine", ("миллиметр", "миллиметра", "миллиметров")),
    "см": ("masculine", ("сантиметр", "сантиметра", "сантиметров")),
    "дм": ("masculine", ("дециметр", "дециметра", "дециметров")),
    "м": ("masculine", ("метр", "метра", "метров")),
    "км": ("masculine", ("километр", "километра", "километров")),
    # Mass / volume
    "мг": ("masculine", ("миллиграмм", "миллиграмма", "миллиграммов")),
    "г": ("masculine", ("грамм", "грамма", "граммов")),
    "гр": ("masculine", ("грамм", "грамма", "граммов")),
    "кг": ("masculine", ("килограмм", "килограмма", "килограммов")),
    "т": ("feminine", ("тонна", "тонны", "тонн")),
    "мл": ("masculine", ("миллилитр", "миллилитра", "миллилитров")),
    "л": ("masculine", ("литр", "литра", "литров")),
    # Data / compute / frequency / electricity
    "б": ("masculine", ("байт", "байта", "байт")),
    "кб": ("masculine", ("килобайт", "килобайта", "килобайт")),
    "мб": ("masculine", ("мегабайт", "мегабайта", "мегабайт")),
    "гб": ("masculine", ("гигабайт", "гигабайта", "гигабайт")),
    "тб": ("masculine", ("терабайт", "терабайта", "терабайт")),
    "кбит": ("masculine", ("килобит", "килобита", "килобит")),
    "мбит": ("masculine", ("мегабит", "мегабита", "мегабит")),
    "гбит": ("masculine", ("гигабит", "гигабита", "гигабит")),
    "гц": ("masculine", ("герц", "герца", "герц")),
    "кгц": ("masculine", ("килогерц", "килогерца", "килогерц")),
    "мгц": ("masculine", ("мегагерц", "мегагерца", "мегагерц")),
    "ггц": ("masculine", ("гигагерц", "гигагерца", "гигагерц")),
    "вт": ("masculine", ("ватт", "ватта", "ватт")),
    "квт": ("masculine", ("киловатт", "киловатта", "киловатт")),
    "мвт": ("masculine", ("мегаватт", "мегаватта", "мегаватт")),
    "мв": ("masculine", ("милливольт", "милливольта", "милливольт")),
    "в": ("masculine", ("вольт", "вольта", "вольт")),
    "ма": ("masculine", ("миллиампер", "миллиампера", "миллиампер")),
    "мач": ("masculine", ("миллиампер-час", "миллиампер-часа", "миллиампер-часов")),
    "ккал": ("feminine", ("килокалория", "килокалории", "килокалорий")),
    "кал": ("feminine", ("калория", "калории", "калорий")),
    # Speed & rate
    "км/ч": ("masculine", ("километр в час", "километра в час", "километров в час")),
    "м/с": ("masculine", ("метр в секунду", "метра в секунду", "метров в секунду")),
    "кбит/с": ("masculine", ("килобит в секунду", "килобита в секунду", "килобит в секунду")),
    "мбит/с": ("masculine", ("мегабит в секунду", "мегабита в секунду", "мегабит в секунду")),
    "гбит/с": ("masculine", ("гигабит в секунду", "гигабита в секунду", "гигабит в секунду")),
    "мб/с": ("masculine", ("мегабайт в секунду", "мегабайта в секунду", "мегабайт в секунду")),
    "гб/с": ("masculine", ("гигабайт в секунду", "гигабайта в секунду", "гигабайт в секунду")),
    "об/мин": ("masculine", ("оборот в минуту", "оборота в минуту", "оборотов в минуту")),
    "fps": ("masculine", ("кадр в секунду", "кадра в секунду", "кадров в секунду")),
    "фпс": ("masculine", ("кадр в секунду", "кадра в секунду", "кадров в секунду")),
    # Count / scale abbreviations
    "шт": ("feminine", ("штука", "штуки", "штук")),
    "тыс": ("feminine", ("тысяча", "тысячи", "тысяч")),
    "млн": ("masculine", ("миллион", "миллиона", "миллионов")),
    "млрд": ("masculine", ("миллиард", "миллиарда", "миллиардов")),
    "трлн": ("masculine", ("триллион", "триллиона", "триллионов")),
    "экз": ("masculine", ("экземпляр", "экземпляра", "экземпляров")),
    "чел": ("masculine", ("человек", "человека", "человек")),
    "стр": ("feminine", ("страница", "страницы", "страниц")),
}

_CURRENCY_SPECS: dict[str, tuple[str, tuple[str, str, str], tuple[str, str, str] | None]] = {
    "₽": ("masculine", ("рубль", "рубля", "рублей"), ("копейка", "копейки", "копеек")),
    "руб": ("masculine", ("рубль", "рубля", "рублей"), ("копейка", "копейки", "копеек")),
    "коп": ("feminine", ("копейка", "копейки", "копеек"), None),
    "$": ("masculine", ("доллар", "доллара", "долларов"), ("цент", "цента", "центов")),
    "usd": ("masculine", ("доллар", "доллара", "долларов"), ("цент", "цента", "центов")),
    "€": ("masculine", ("евро", "евро", "евро"), ("цент", "цента", "центов")),
    "eur": ("masculine", ("евро", "евро", "евро"), ("цент", "цента", "центов")),
    "£": ("masculine", ("фунт стерлингов", "фунта стерлингов", "фунтов стерлингов"), ("пенни", "пенни", "пенни")),
    "gbp": ("masculine", ("фунт стерлингов", "фунта стерлингов", "фунтов стерлингов"), None),
    "¥": ("feminine", ("иена", "иены", "иен"), None),
    "jpy": ("feminine", ("иена", "иены", "иен"), None),
    "₴": ("feminine", ("гривна", "гривны", "гривен"), ("копейка", "копейки", "копеек")),
    "uah": ("feminine", ("гривна", "гривны", "гривен"), None),
    "₸": ("masculine", ("тенге", "тенге", "тенге"), None),
    "kzt": ("masculine", ("тенге", "тенге", "тенге"), None),
    "byn": ("masculine", ("белорусский рубль", "белорусских рубля", "белорусских рублей"), None),
}

_FEMININE_WORDS = frozenset({
    "минута", "минуты", "минут", "минуту", "секунда", "секунды", "секунд", "секунду",
    "тысяча", "тысячи", "тысяч", "штука", "штуки", "штук", "штуку",
    "копейка", "копейки", "копеек", "гривна", "гривны", "гривен", "иена", "иены", "иен",
    "неделя", "недели", "недель", "неделю", "страница", "страницы", "страниц",
    "разница", "проблема", "задача", "строка", "версия", "глава", "часть", "попытка",
    "тонна", "тонны", "тонн",
})
_NEUTER_WORDS = frozenset({
    "время", "место", "окно", "слово", "число", "задание", "письмо", "дело",
    "процента", "очко", "очка", "очков",
})

_SCALE_BEFORE_CURRENCY_RE = re.compile(
    r"(?i)(?P<sign>[+−-])?(?P<num>\d+(?:[.,]\d+)?)\s*"
    r"(?P<scale>тыс\.?|млн\.?|млрд\.?|трлн\.?)\s*"
    r"(?P<curr>₽|руб\.?|\$|usd|€|eur|£|gbp|¥|₴|₸|byn)(?![a-zа-яё])"
)
_RUB_KOPEK_PAIR_RE = re.compile(
    r"(?i)(?P<rub>\d+)\s*(?:₽|руб\.?)\s+(?P<kop>\d+)\s*коп\.?(?![а-яё])"
)
_PREFIX_CURRENCY_RE = re.compile(
    r"(?i)(?:(?P<sign>[+−-])\s*)?(?P<curr>[$€£¥₴₸₽])\s*(?P<num>\d+(?:[.,]\d+)?)(?![.,]\d)(?!\d)"
)
_POSTFIX_CURRENCY_RE = re.compile(
    r"(?i)(?<![\w.])(?P<sign>[+−-])?(?P<num>\d+(?:[.,]\d+)?)\s*"
    r"(?P<curr>₽|\$|€|£|¥|₴|₸|(?:руб|коп)(?:\.|(?![а-яё]))|(?:usd|eur|gbp|jpy|uah|kzt|byn)\b)"
)

_TEMP_RE = re.compile(
    r"(?i)(?P<sign>[+−-])?(?P<num>\d+(?:[.,]\d+)?)\s*(?:°\s*(?P<scale>[CFСФ])?|(?P<uni>[℃℉]))(?![\w])"
)

_RANGE_RE = re.compile(
    r"(?i)(?P<prefix>\b(?:от|с|со)\s+)?(?<!\d)(?P<start>\d+(?:[.,]\d+)?)\s*[–—]\s*(?P<end>\d+(?:[.,]\d+)?)"
    r"(?P<pct>\s*%)?(?:\s+(?P<unit>[а-яёa-z]+))?"
    r"|(?P<prefix2>\b(?:от|с|со)\s+)(?<!\d)(?P<start2>\d+(?:[.,]\d+)?)\s*-\s*(?P<end2>\d+(?:[.,]\d+)?)"
    r"(?P<pct2>\s*%)?(?:\s+(?P<unit2>[а-яёa-z]+))?"
    r"|(?<![\d.,-])(?P<start3>\d+(?:[.,]\d+)?)-(?P<end3>\d+(?:[.,]\d+)?)"
    r"(?:(?P<pct3>\s*%)|(?:\s+(?P<unit3>[а-яёa-z]+)))(?!\s*=)"
)
_RANGE_WORDS_RE = re.compile(
    r"(?i)\b(?P<prefix>от|с|со)\s+(?P<start>\d+(?:[.,]\d+)?)\s+до\s+(?P<end>\d+(?:[.,]\d+)?)"
    r"(?P<pct>\s*%)?(?:\s+(?P<unit>[а-яёa-z]+))?(?!\d)(?![.,]\d)"
)

_PERCENT_RE = re.compile(
    r"(?<!\d)(?P<sign>[+−-])?(?P<num>\d+(?:[.,]\d+)?)\s*(?P<sym>[%‰])"
)

_RESOLUTION_RE = re.compile(
    r"(?i)(?<!\d)(\d{2,5})\s*[×xх]\s*(\d{2,5})(?!(?:\s*=|\s*\+|\s*-|\s*/))"
)

_FRACTION_RE = re.compile(
    r"(?<!\d)(?<![./])(\d+)\s*/\s*(\d+)(?!(?:\s*/|\.\d))"
)

_UNIT_KEYS_SORTED = sorted(_UNIT_SPECS.keys(), key=len, reverse=True)
_UNIT_RE = re.compile(
    rf"(?i)(?:(?P<prep>\b(?:до|от|около|после|без|из|среди|за|через))\s+)?"
    rf"(?<![\w.])(?P<sign>[+−-])?(?P<num>\d+(?:[.,]\d+)?)\s*"
    rf"(?P<unit>{'|'.join(re.escape(k) for k in _UNIT_KEYS_SORTED)})\.?(?![а-яёa-z/])"
)

_SIGN_NUMBER_RE = re.compile(r"(?<![а-яёa-z0-9])(?P<sign>[+−-])(?P<num>\d+(?:[.,]\d+)?)")

_CODE_LEADING_ZERO_RE = re.compile(r"\b(0\d+)(?![.,]\d)")
_PLAIN_NUMBER_RE = re.compile(r"(?<![а-яёa-z\d])(\d+(?:[.,]\d+)?)(?![а-яёa-z\d])", re.IGNORECASE)
_GENITIVE_PREP_NUMBER_RE = re.compile(
    r"(?i)\b(до|от|около|накануне|без|из|среди|кроме|после)\s+(\d+(?:[.,]\d+)?)(?!\d)(?![.,]\d)(?!\s*(?:%|₽|\$|€|[a-z]))(?:\s+([а-яё]{2,})\b)?"
)
_NUMBER_FOLLOWED_BY_NOUN_RE = re.compile(
    r"(?i)(?<!\d)(\d+(?:[.,]\d+)?)\s+([а-яё]{2,})\b"
)

_WORD_SLASH_RE = re.compile(r"(?<=[а-яёa-zА-ЯЁA-Z0-9])\s*/\s*(?=[а-яёa-zА-ЯЁA-Z0-9])")

_TECH_LEXICON_PLAIN: dict[str, str] = {
    "OpenAI": "Оупен Эй Ай",
    "ChatGPT": "Чат Джи Пи Ти",
    "DeepSeek": "Дипсик",
    "Anthropic": "Антропик",
    "Claude": "Клод",
    "Gemini": "Джемини",
    "GitHub": "Гитхаб",
    "NeuroAsist": "Нейро Асист",
    "YouTube": "Ютуб",
    "Discord": "Дискорд",
    "Telegram": "Телеграм",
    "Python": "Пайтон",
    "FastAPI": "Фаст А Пи",
    "TeraTTS": "Тера Тэ Тэ Эс",
    "Zonos": "Зонос",
    "Zonos3": "Зонос три",
    "API": "эй пи ай",
    "TTS": "тэ тэ эс",
    "STT": "эс тэ тэ",
    "LLM": "эл эл эм",
    "AI": "эй ай",
    "ML": "эм эл",
    "UI": "ю ай",
    "UX": "ю икс",
    "CPU": "си пи ю",
    "GPU": "джи пи ю",
    "RAM": "рам",
    "SSD": "эс эс ди",
    "HDD": "эйч ди ди",
    "USB": "ю эс би",
    "URL": "ю эр эл",
    "URI": "ю эр ай",
    "HTTP": "эйч ти ти пи",
    "HTTPS": "эйч ти ти пи эс",
    "HTML": "эйч ти эм эл",
    "CSS": "си эс эс",
    "JSON": "джейсон",
    "YAML": "ямл",
    "SQL": "эс кью эл",
    "SDK": "эс ди кей",
    "CLI": "си эл ай",
    "ID": "ай ди",
    "IP": "ай пи",
    "IT": "ай ти",
    "OS": "о эс",
    "PC": "пи си",
    "PDF": "пи ди эф",
    "PNG": "пи эн джи",
    "JPG": "джейпег",
    "WAV": "вав",
    "MP3": "эм пи три",
    "PCM": "пи си эм",
    "VAD": "вад",
    "RGB": "эр джи би",
    "FPS": "эф пи эс",
    "VPN": "ви пи эн",
    "DNS": "ди эн эс",
    "SSH": "эс эс эйч",
    "Wi-Fi": "вай-фай",
    "Bluetooth": "блютуз",
    "OK": "окей",
    "C++": "си плюс плюс",
    "C#": "си шарп",
}
_TECH_PATTERN = re.compile(
    rf"(?<![\wА-Яа-яЁё])({'|'.join(re.escape(k) for k in sorted(_TECH_LEXICON_PLAIN, key=len, reverse=True))})(?![\wА-Яа-яЁё])",
    re.IGNORECASE,
)
_TECH_BY_FOLD = {k.casefold(): v for k, v in _TECH_LEXICON_PLAIN.items()}


def _strip_stress_and_markup(value: str, *, dictionary_stress: bool = False) -> str:
    text = unicodedata.normalize("NFC", value or "")
    text = _ZERO_WIDTH_RE.sub("", text).replace(_COMBINING_ACUTE, "")
    text = _XML_LANG_TAG_RE.sub("", text)
    text = _NON_BREAKING_SPACE_RE.sub(" ", text)
    if dictionary_stress:
        text = _STRESSED_VOWEL_RE.sub(
            lambda match: match[1] if match[1] in "ёЁ" else match[1] + _COMBINING_ACUTE,
            text,
        )
    text = _CYRILLIC_STRESS_PLUS_RE.sub("", text)
    text = _WORD_HYPHEN_RE.sub("-", text)
    return text


def _choose_plural(number_str: str, forms: tuple[str, str, str]) -> str:
    cleaned = number_str.replace(" ", "").lstrip("+-−")
    if "," in cleaned or "." in cleaned:
        return forms[1]
    n = abs(int(cleaned))
    if 11 <= (n % 100) <= 19:
        return forms[2]
    last = n % 10
    if last == 1:
        return forms[0]
    if 2 <= last <= 4:
        return forms[1]
    return forms[2]


def _sign_prefix(sign: str | None) -> str:
    if not sign:
        return ""
    return "плюс " if sign == "+" else "минус "


def _speak_cardinal(
    value: str | int,
    *,
    gender: str = "masculine",
    case: str = "nominative",
) -> str:
    raw = str(value).strip().replace(",", ".")
    sign = ""
    if raw.startswith("+"):
        sign = "плюс "
        raw = raw[1:]
    elif raw.startswith(("-", "−")):
        sign = "минус "
        raw = raw[1:]

    if "." in raw:
        whole_part, frac_part = raw.split(".", 1)
        if len(whole_part) > 15:
            return sign + " ".join(num2words(int(ch), lang="ru") for ch in whole_part)
        if not frac_part:
            return sign + num2words(int(whole_part or "0"), lang="ru", gender=gender, case=case)
        if len(frac_part) > 3:
            whole_spoken = num2words(int(whole_part or "0"), lang="ru", gender=gender, case=case)
            frac_spoken = " ".join(num2words(int(ch), lang="ru") for ch in frac_part)
            return f"{sign}{whole_spoken} точка {frac_spoken}"
        return sign + num2words(raw, lang="ru")

    if len(raw) > 15:
        return sign + " ".join(num2words(int(ch), lang="ru") for ch in raw)
    n = int(raw)
    if case == "nominative":
        return sign + num2words(n, lang="ru", gender=gender)
    return sign + num2words(n, lang="ru", gender=gender, case=case)


def _speak_ordinal(
    number: int,
    *,
    gender: str = "masculine",
    case: str = "nominative",
    plural: bool = False,
) -> str:
    if plural:
        # num2words does not expose plural ordinals directly; derive plural ending cleanly.
        base = num2words(number, lang="ru", to="ordinal", case="nominative", gender="masculine")
        if case == "nominative":
            if base.endswith("ый"):
                return base[:-2] + "ые"
            if base.endswith("ий"):
                return base[:-2] + "ие"
            if base.endswith("ой"):
                return "вторые" if number == 2 else (base[:-2] + "ые")
            return base + "е"
        if case == "instrumental":
            if base.endswith(("ый", "ой")):
                return base[:-2] + "ыми"
            if base.endswith("ий"):
                return base[:-2] + "ими"
        # genitive / prepositional plural
        if base.endswith(("ый", "ой")):
            return base[:-2] + "ых"
        if base.endswith("ий"):
            return base[:-2] + "их"
    return num2words(number, lang="ru", to="ordinal", case=case, gender=gender)


def _speak_digit_code(digits: str) -> str:
    if len(digits) == 3 and not digits.startswith("0"):
        return num2words(int(digits), lang="ru")
    if len(digits) == 2 and not digits.startswith("0"):
        return num2words(int(digits), lang="ru")
    parts: list[str] = []
    i = 0
    while i < len(digits):
        if digits[i] == "0":
            parts.append("ноль")
            i += 1
        else:
            rem = digits[i:]
            parts.append(num2words(int(rem), lang="ru"))
            break
    return " ".join(parts)


def _roman_to_int(roman: str) -> int | None:
    values = {"I": 1, "V": 5, "X": 10, "L": 50, "C": 100, "D": 500, "M": 1000}
    total = 0
    prev = 0
    upper = roman.upper()
    for ch in reversed(upper):
        val = values.get(ch)
        if val is None:
            return None
        if val < prev:
            total -= val
        else:
            total += val
            prev = val
    if not (1 <= total <= 3999):
        return None
    # Validate canonical Roman representation to reject accidental words like "MIX" or "CIV" nonsense if invalid
    canon_pairs = (
        (1000, "M"), (900, "CM"), (500, "D"), (400, "CD"),
        (100, "C"), (90, "XC"), (50, "L"), (40, "XL"),
        (10, "X"), (9, "IX"), (5, "V"), (4, "IV"), (1, "I"),
    )
    rem = total
    rebuilt = []
    for v, sym in canon_pairs:
        while rem >= v:
            rebuilt.append(sym)
            rem -= v
    return total if "".join(rebuilt) == upper else None


def _date_case_from_context(
    lead: str | None,
    sep: str | None,
    after_text: str,
    *,
    is_at_start: bool,
) -> str:
    lead_norm = (lead or "").casefold()
    if lead_norm in _DATIVE_DATE_LEADS:
        return "dative"
    if lead_norm in _GENITIVE_DATE_LEADS:
        return "genitive"
    if lead_norm in _NOMINATIVE_DATE_LEADS:
        return "nominative"
    if lead is None:
        stripped_after = after_text.lstrip()
        if not stripped_after:
            return "nominative"
        if stripped_after[0] in ".!?,;:)" or stripped_after.startswith(("—", "–")):
            return "nominative" if is_at_start else "genitive"
        if is_at_start and re.match(r"(?i)(?:это|будет|был[ао]?|стан(?:ет|ут)|выпадает)\b", stripped_after):
            return "nominative"
        return "genitive"
    if sep and (":" in sep or "—" in sep or "-" in sep):
        return "nominative"
    return "genitive"


def _expand_phones(text: str) -> str:
    def replace(match: re.Match[str]) -> str:
        prefix, area, g1, g2, g3 = match.groups()
        out: list[str] = []
        if prefix:
            p = prefix.replace(" ", "")
            out.append("плюс семь" if p == "+7" else "восемь")
        out.extend([
            _speak_digit_code(area),
            _speak_digit_code(g1),
            _speak_digit_code(g2),
            _speak_digit_code(g3),
        ])
        return " ".join(out)

    return _PHONE_RE.sub(replace, text)


def _expand_dates_and_years(text: str) -> str:
    def numeric_date(match: re.Match[str], *, iso: bool) -> str:
        prep = match.group("prep")
        a, b, c = int(match.group(2)), int(match.group(3)), int(match.group(4))
        year, month, day = (a, b, c) if iso else (c, b, a)
        if not (1800 <= year <= 2100 and 1 <= month <= 12 and 1 <= day <= 31):
            return match.group(0)
        after = match.string[match.end():]
        case = _date_case_from_context(prep, " ", after, is_at_start=(match.start() == 0))
        day_word = _speak_ordinal(day, gender="neuter", case=case)
        year_word = _speak_ordinal(year, gender="masculine", case="genitive")
        prefix = f"{prep} " if prep else ""
        return f"{prefix}{day_word} {_MONTH_GENITIVE[month]} {year_word} года"

    text = _ISO_DATE_RE.sub(lambda m: numeric_date(m, iso=True), text)
    text = _DOTTED_DATE_RE.sub(lambda m: numeric_date(m, iso=False), text)
    text = _SLASHED_DATE_RE.sub(lambda m: numeric_date(m, iso=False), text)

    def range_month(match: re.Match[str]) -> str:
        d1, d2 = int(match.group(2)), int(match.group(3))
        if not (1 <= d1 <= 31 and 1 <= d2 <= 31):
            return match.group(0)
        lead = match.group("lead") or "с "
        w1 = _speak_ordinal(d1, gender="neuter", case="genitive")
        w2 = _speak_ordinal(d2, gender="neuter", case="nominative")
        return f"{lead.strip()} {w1} по {w2} {match.group('month')}"

    text = _DATE_RANGE_MONTH_RE.sub(range_month, text)

    def day_month(match: re.Match[str]) -> str:
        lead = match.group("lead")
        sep = match.group("sep")
        day = int(match.group("day"))
        if not (1 <= day <= 31):
            return match.group(0)
        month = match.group("month")
        year_str = match.group("year")
        after = match.string[match.end():]
        case = _date_case_from_context(
            lead, sep, after, is_at_start=(match.start() == 0 and lead is None)
        )
        day_word = _speak_ordinal(day, gender="neuter", case=case)
        prefix = f"{lead}{sep or ' '}" if lead else ""
        if year_str:
            year = int(year_str)
            year_word = _speak_ordinal(year, gender="masculine", case="genitive")
            return f"{prefix}{day_word} {month} {year_word} года"
        return f"{prefix}{day_word} {month}"

    text = _DATE_DAY_MONTH_RE.sub(day_month, text)

    # Years
    def year_span(match: re.Match[str]) -> str:
        prep, y1, y2, noun = match.groups()
        noun_out = "год" if noun.casefold().startswith("г") else noun
        w1 = _speak_ordinal(int(y1), gender="masculine", case="genitive")
        w2 = _speak_ordinal(int(y2), gender="masculine", case="nominative")
        return f"{prep} {w1} по {w2} {noun_out}"

    text = _YEAR_SPAN_RE.sub(year_span, text)

    def year_prep(match: re.Match[str]) -> str:
        prep, y_str, noun = match.groups()
        prep_cf = prep.casefold()
        noun_cf = noun.casefold()
        if prep_cf in {"в", "во", "на"}:
            case = "prepositional"
            noun_out = "году" if noun_cf == "г." else noun
        elif prep_cf in {"к", "ко"}:
            case = "dative"
            noun_out = "году" if noun_cf == "г." else noun
        else:
            case = "genitive"
            noun_out = "года" if noun_cf == "г." else noun
        y_word = _speak_ordinal(int(y_str), gender="masculine", case=case)
        return f"{prep} {y_word} {noun_out}"

    text = _YEAR_PREP_RE.sub(year_prep, text)

    def year_plain(match: re.Match[str]) -> str:
        y_str, noun = match.groups()
        year = int(y_str)
        if not (1000 <= year <= 2999):
            return match.group(0)
        noun_cf = noun.casefold()
        if noun_cf == "года":
            case, noun_out = "genitive", "года"
        elif noun_cf == "году":
            case, noun_out = "prepositional", "году"
        elif noun_cf == "годе":
            case, noun_out = "prepositional", "годе"
        else:
            case, noun_out = "nominative", "год"
        return f"{_speak_ordinal(year, gender='masculine', case=case)} {noun_out}"

    text = _YEAR_PLAIN_RE.sub(year_plain, text)

    def year_decade(match: re.Match[str]) -> str:
        year = int(match.group(1))
        suffix_case = "genitive" if match.group(0).casefold().endswith("х") else "nominative"
        return _speak_ordinal(year, gender="masculine", case=suffix_case, plural=True)

    return _YEAR_DECADE_RE.sub(year_decade, text)


def _expand_time(text: str) -> str:
    def replace(match: re.Match[str]) -> str:
        h, m = int(match.group(1)), int(match.group(2))
        s = match.group(3)
        if h > 23 or m > 59 or (s is not None and int(s) > 59):
            return match.group(0)
        h_word = _speak_cardinal(h, gender="masculine")
        h_unit = _choose_plural(str(h), ("час", "часа", "часов"))
        m_word = _speak_cardinal(m, gender="feminine")
        m_unit = _choose_plural(str(m), ("минута", "минуты", "минут"))
        parts = [f"{h_word} {h_unit}", f"{m_word} {m_unit}"]
        if s is not None:
            sec = int(s)
            s_word = _speak_cardinal(sec, gender="feminine")
            s_unit = _choose_plural(str(sec), ("секунда", "секунды", "секунд"))
            parts.append(f"{s_word} {s_unit}")
        return " ".join(parts)

    return _TIME_RE.sub(replace, text)


def _expand_versions_and_ips(text: str) -> str:
    def dotted(ver: str) -> str:
        return " точка ".join(
            _speak_digit_code(seg) if seg.startswith("0") and len(seg) > 1 else num2words(int(seg), lang="ru")
            for seg in ver.split(".")
        )

    text = _IP_OR_MULTI_VER_RE.sub(lambda m: dotted(m.group(2)), text)
    return _LABELED_VER_RE.sub(lambda m: f"{m.group('label')}{dotted(m.group(2))}", text)


def _expand_roman_numerals(text: str) -> str:
    def after_noun(match: re.Match[str]) -> str:
        val = _roman_to_int(match.group("roman"))
        if val is None:
            return match.group(0)
        noun = match.group("noun")
        gender, case = _ROMAN_NOUNS[noun.casefold()]
        return f"{_speak_ordinal(val, gender=gender, case=case)} {noun}"

    def before_noun(match: re.Match[str]) -> str:
        val = _roman_to_int(match.group("roman"))
        if val is None:
            return match.group(0)
        noun = match.group("noun")
        gender, case = _ROMAN_NOUNS.get(noun.casefold(), ("masculine", "nominative"))
        return f"{noun} {_speak_ordinal(val, gender=gender, case=case)}"

    def ruler(match: re.Match[str]) -> str:
        val = _roman_to_int(match.group("roman"))
        if val is None:
            return match.group(0)
        name = match.group("ruler")
        gender = "feminine" if name.casefold() in _ROMAN_RULER_FEM else "masculine"
        return f"{name} {_speak_ordinal(val, gender=gender, case='nominative')}"

    text = _ROMAN_AFTER_NOUN_RE.sub(after_noun, text)
    text = _ROMAN_BEFORE_NOUN_RE.sub(before_noun, text)
    return _ROMAN_RULER_RE.sub(ruler, text)


def _expand_ordinals(text: str) -> str:
    def by_suffix(match: re.Match[str]) -> str:
        num = int(match.group(1))
        suffix = match.group(2).casefold()
        gender, case, plural = _ORDINAL_ENDING_SPEC[suffix]
        return _speak_ordinal(num, gender=gender, case=case, plural=plural)

    def by_context(match: re.Match[str]) -> str:
        num = int(match.group(1))
        noun = match.group(2)
        gender, case = _ORDINAL_CONTEXT_NOUNS[noun.casefold()]
        return f"{_speak_ordinal(num, gender=gender, case=case)} {noun}"

    text = _ORDINAL_SUFFIX_RE.sub(by_suffix, text)
    return _ORDINAL_CONTEXT_RE.sub(by_context, text)


def _noun_gender_hint(noun: str | None) -> str:
    if not noun:
        return "masculine"
    cf = noun.casefold()
    if cf in _FEMININE_WORDS:
        return "feminine"
    if cf in _NEUTER_WORDS:
        return "neuter"
    return "masculine"


def _expand_ranges(text: str) -> str:
    def replace(match: re.Match[str]) -> str:
        groups = match.groupdict()
        if groups.get("start") is not None:
            prefix = groups.get("prefix") or "от "
            s, e, pct, unit = groups["start"], groups["end"], groups.get("pct"), groups.get("unit")
        elif groups.get("start2") is not None:
            prefix = groups.get("prefix2") or "от "
            s, e, pct, unit = groups["start2"], groups["end2"], groups.get("pct2"), groups.get("unit2")
        else:
            prefix = "от "
            s, e, pct, unit = groups["start3"], groups["end3"], groups.get("pct3"), groups.get("unit3")

        unit_key = unit.casefold().rstrip(".") if unit else None
        gender = _UNIT_SPECS[unit_key][0] if unit_key in _UNIT_SPECS else _noun_gender_hint(unit)
        s_word = _speak_cardinal(s, gender=gender, case="genitive")
        e_word = _speak_cardinal(e, gender=gender, case="genitive")
        out = f"{prefix.strip()} {s_word} до {e_word}"
        if pct:
            out += f" {_choose_plural(e, ('процента', 'процентов', 'процентов'))}"
        elif unit:
            if unit_key in _UNIT_SPECS:
                forms = _UNIT_SPECS[unit_key][1]
                out += f" {_choose_plural(e, (forms[1], forms[2], forms[2]))}"
            else:
                out += f" {unit}"
        return out

    text = _RANGE_RE.sub(replace, text)
    return _RANGE_WORDS_RE.sub(replace, text)


def _expand_currencies_and_temps(text: str) -> str:
    def rub_kop(match: re.Match[str]) -> str:
        rub, kop = match.group("rub"), match.group("kop")
        r_w = _speak_cardinal(rub, gender="masculine")
        r_u = _choose_plural(rub, ("рубль", "рубля", "рублей"))
        k_w = _speak_cardinal(kop, gender="feminine")
        k_u = _choose_plural(kop, ("копейка", "копейки", "копеек"))
        return f"{r_w} {r_u} {k_w} {k_u}"

    text = _RUB_KOPEK_PAIR_RE.sub(rub_kop, text)

    def scale_curr(match: re.Match[str]) -> str:
        sign = _sign_prefix(match.group("sign"))
        num = match.group("num")
        scale_key = match.group("scale").casefold().rstrip(".")
        curr_key = match.group("curr").casefold().rstrip(".")
        scale_gender, scale_forms = _UNIT_SPECS[scale_key]
        _, curr_forms, _ = _CURRENCY_SPECS[curr_key]
        num_word = _speak_cardinal(num, gender=scale_gender)
        scale_word = _choose_plural(num, scale_forms)
        # "5 миллионов долларов" -> genitive plural of currency when scale >= тыс/млн
        curr_word = curr_forms[2]
        return f"{sign}{num_word} {scale_word} {curr_word}"

    text = _SCALE_BEFORE_CURRENCY_RE.sub(scale_curr, text)

    def format_money(sign: str | None, num: str, curr_key: str) -> str:
        gender, major_forms, minor_forms = _CURRENCY_SPECS[curr_key]
        prefix = _sign_prefix(sign)
        norm_num = num.replace(",", ".")
        if "." in norm_num and minor_forms is not None:
            whole, frac = norm_num.split(".", 1)
            if len(frac) == 2:
                w_word = _speak_cardinal(whole, gender=gender)
                w_unit = _choose_plural(whole, major_forms)
                f_int = int(frac)
                if f_int == 0:
                    return f"{prefix}{w_word} {w_unit}"
                minor_gender = "feminine" if minor_forms[0] in {"копейка"} else "masculine"
                f_word = _speak_cardinal(f_int, gender=minor_gender)
                f_unit = _choose_plural(str(f_int), minor_forms)
                return f"{prefix}{w_word} {w_unit} {f_word} {f_unit}"
        num_word = _speak_cardinal(norm_num, gender=gender)
        unit_word = _choose_plural(norm_num, major_forms)
        return f"{prefix}{num_word} {unit_word}"

    text = _PREFIX_CURRENCY_RE.sub(
        lambda m: format_money(m.group("sign"), m.group("num"), m.group("curr").casefold()),
        text,
    )
    text = _POSTFIX_CURRENCY_RE.sub(
        lambda m: format_money(m.group("sign"), m.group("num"), m.group("curr").casefold().rstrip(".")),
        text,
    )

    def temp(match: re.Match[str]) -> str:
        sign = _sign_prefix(match.group("sign"))
        num = match.group("num")
        scale = (match.group("scale") or "").upper()
        uni = match.group("uni")
        if uni == "℃" or scale in {"C", "С"}:
            scale_word = " Цельсия"
        elif uni == "℉" or scale in {"F", "Ф"}:
            scale_word = " по Фаренгейту"
        else:
            scale_word = ""
        num_word = _speak_cardinal(num, gender="masculine")
        deg_word = _choose_plural(num, ("градус", "градуса", "градусов"))
        return f"{sign}{num_word} {deg_word}{scale_word}"

    return _TEMP_RE.sub(temp, text)


def _expand_percents_fractions_and_units(text: str) -> str:
    def percent(match: re.Match[str]) -> str:
        sign = _sign_prefix(match.group("sign"))
        num = match.group("num")
        sym = match.group("sym")
        num_word = _speak_cardinal(num, gender="masculine")
        if sym == "‰":
            return f"{sign}{num_word} промилле"
        return f"{sign}{num_word} {_choose_plural(num, ('процент', 'процента', 'процентов'))}"

    text = _PERCENT_RE.sub(percent, text)
    text = _RESOLUTION_RE.sub(
        lambda m: f"{_speak_cardinal(m.group(1))} на {_speak_cardinal(m.group(2))}",
        text,
    )

    def fraction(match: re.Match[str]) -> str:
        num, den = int(match.group(1)), int(match.group(2))
        if den == 0:
            return match.group(0)
        if den == 2:
            if num == 1:
                return "одна вторая"
            return f"{_speak_cardinal(num, gender='feminine')} вторых"
        if den == 3:
            if num == 1:
                return "одна третья"
            return f"{_speak_cardinal(num, gender='feminine')} третьих"
        if den == 4:
            if num == 1:
                return "одна четвёртая"
            return f"{_speak_cardinal(num, gender='feminine')} четверти" if num in (2, 3) else f"{_speak_cardinal(num, gender='feminine')} четвёртых"
        num_word = _speak_cardinal(num, gender="feminine")
        if num % 10 == 1 and num % 100 != 11:
            den_word = _speak_ordinal(den, gender="feminine", case="nominative")
        else:
            den_word = _speak_ordinal(den, gender="masculine", case="genitive", plural=True)
        return f"{num_word} {den_word}"

    text = _FRACTION_RE.sub(fraction, text)

    def unit_match(match: re.Match[str]) -> str:
        prep = match.group("prep")
        sign = _sign_prefix(match.group("sign"))
        num = match.group("num")
        raw_unit = match.group("unit")
        key = raw_unit.casefold()
        spec = _UNIT_SPECS.get(key)
        if spec is None:
            return match.group(0)
        gender, forms = spec
        prep_cf = (prep or "").casefold()
        if prep_cf in {"до", "от", "около", "после", "без", "из", "среди"} and not sign:
            num_word = _speak_cardinal(num, gender=gender, case="genitive")
            cleaned = num.replace(" ", "")
            is_one_unit = "," not in cleaned and "." not in cleaned and abs(int(cleaned)) % 10 == 1 and abs(int(cleaned)) % 100 != 11
            unit_word = forms[1] if is_one_unit else forms[2]
            return f"{prep} {num_word} {unit_word}"
        if prep_cf in {"за", "через"} and gender == "feminine" and not sign:
            cleaned = num.replace(" ", "")
            is_one_unit = "," not in cleaned and "." not in cleaned and abs(int(cleaned)) % 10 == 1 and abs(int(cleaned)) % 100 != 11
            if is_one_unit:
                num_word = _speak_cardinal(num, gender=gender, case="accusative")
                acc_form = forms[0][:-1] + "у" if forms[0].endswith("а") else (forms[0][:-1] + "ю" if forms[0].endswith("я") else forms[0])
                return f"{prep} {num_word} {acc_form}"
        num_word = _speak_cardinal(num, gender=gender)
        unit_word = _choose_plural(num, forms)
        prefix = f"{prep} " if prep else ""
        return f"{prefix}{sign}{num_word} {unit_word}"

    return _UNIT_RE.sub(unit_match, text)


def _expand_math_and_symbols(text: str) -> str:
    # Multi-character relational & arithmetic operators first
    text = text.replace("**", " в степени ")
    text = text.replace("!=", " не равно ")
    text = text.replace("<=", " меньше или равно ")
    text = text.replace(">=", " больше или равно ")
    text = text.replace("==", " равно ")
    text = text.replace("≠", " не равно ")
    text = text.replace("≤", " меньше или равно ")
    text = text.replace("≥", " больше или равно ")
    text = text.replace("≈", " примерно равно ")
    text = text.replace("±", " плюс-минус ")
    text = text.replace("÷", " разделить на ")
    text = text.replace("×", " умножить на ")
    text = text.replace("^", " в степени ")
    text = text.replace("=", " равно ")
    text = text.replace("‰", " промилле")

    # Binary multiplication and division with numbers/parens
    text = re.sub(r"(?<=[\d)])\s*\*\s*(?=[\d(])", " умножить на ", text)
    text = re.sub(r"(?<=[\w)])\s+\*\s+(?=[\w(])", " умножить на ", text)
    text = re.sub(r"(?<=[\d)])\s*/\s*(?=[\d(])", " разделить на ", text)
    text = re.sub(r"(?<=[а-яёa-z0-9])\s*/\s*(?=[а-яёa-z0-9])", " или ", _WORD_SLASH_RE.sub("/", text))

    # Binary + and - (before unary +/-)
    text = re.sub(r"(?<=[\d)])\s*\+\s*(?=[\d(+-])", " плюс ", text)
    text = re.sub(r"(?<=\w)\s+\+\s+(?=\w)", " плюс ", text)
    text = re.sub(r"(?<=[\d)])\s*[-−]\s*(?=[(\d+])", " минус ", text)
    text = re.sub(r"(?<=[\d)])\s*[-−]\s*[-−](\d)", r" минус (минус \1)", text)

    # Signed numbers (-5, +10, −3.5)
    text = _SIGN_NUMBER_RE.sub(
        lambda m: f"{_sign_prefix(m.group('sign'))}{_speak_cardinal(m.group('num'))}",
        text,
    )

    # Typographic / technical symbols
    text = re.sub(r"№\s*", "номер ", text)
    text = re.sub(r"#\s*(\d+)", lambda m: f"номер {_speak_cardinal(m.group(1))}", text)
    text = re.sub(r"#([А-Яа-яЁёA-Za-z0-9_]+)", r"\1", text)
    text = text.replace("#", " решётка ")
    text = re.sub(r"§\s*(\d+)", lambda m: f"параграф {_speak_cardinal(m.group(1))}", text)
    text = text.replace("§", " параграф ")
    text = re.sub(r"©\s*", "копирайт ", text)
    text = text.replace("®", "").replace("™", "")
    text = re.sub(r"~\s*(\d)", r"примерно \1", text)
    text = text.replace("~", " примерно ")
    text = re.sub(r"(?<=[\w.])@(?=[\w])", " собака ", text)
    text = re.sub(r"@(\w+)", r"собака \1", text)
    text = text.replace("@", " собака ")
    text = text.replace("&", " и ")
    text = re.sub(r"\s+<\s+", " меньше ", text)
    text = re.sub(r"\s+>\s+", " больше ", text)

    # Remaining isolated symbols / currencies / percent / degrees
    isolated = (
        ("₽", "рублей"),
        ("$", "долларов"),
        ("€", "евро"),
        ("£", "фунтов"),
        ("¥", "иен"),
        ("₴", "гривен"),
        ("₸", "тенге"),
        ("%", "процентов"),
        ("°", "градусов"),
        ("+", "плюс"),
        ("∞", "бесконечность"),
        ("√", "корень из"),
        ("π", "пи"),
        ("→", ","),
        ("←", ","),
        ("↑", ""),
        ("↓", ""),
        ("•", ","),
        ("▪", ","),
        ("◦", ","),
        ("✓", ""),
        ("✔", ""),
        ("✗", ""),
        ("*", ""),
    )
    for sym, word in isolated:
        if sym in text:
            text = text.replace(sym, f" {word} " if word else " ")
    return text


def _expand_abbreviations(text: str) -> str:
    rules = (
        (r"(?i)\bи\s+т\.\s*д\.", "и так далее"),
        (r"(?i)\bи\s+т\.\s*п\.", "и тому подобное"),
        (r"(?i)\bт\.\s*е\.", "то есть"),
        (r"(?i)\bт\.\s*к\.", "так как"),
        (r"(?i)\bт\.\s*н\.", "так называемый"),
        (r"(?i)\bдо\s+н\.\s*э\.", "до нашей эры"),
        (r"(?i)\bн\.\s*э\.", "нашей эры"),
        (r"(?i)\bи\s+др\.", "и другие"),
        (r"(?i)\bи\s+пр\.", "и прочее"),
        (r"(?i)\bсм\.\s+", "смотри "),
        (r"(?i)\bтел\s*[:.]\s*", "телефон "),
        (r"(?i)\bул\.\s+", "улица "),
        (r"(?i)\bпр\.\s+", "проспект "),
        (r"(?i)\bд\.\s*(?=\d)", "дом "),
        (r"(?i)\bкв\.\s*(?=\d)", "квартира "),
        (r"(?i)\bстр\.\s*(?=\d)", "страница "),
        (r"(?i)\bгл\.\s*(?=\d)", "глава "),
        (r"(?i)\bрис\.\s*(?=\d)", "рисунок "),
        (r"(?i)\bтабл\.\s*(?=\d)", "таблица "),
    )
    for pattern, repl in rules:
        text = re.sub(pattern, repl, text)
    return text


def _expand_remaining_numbers(text: str) -> str:
    def genitive_prep(match: re.Match[str]) -> str:
        prep, num, noun = match.group(1), match.group(2), match.group(3)
        gender = _noun_gender_hint(noun)
        num_word = _speak_cardinal(num, gender=gender, case="genitive")
        return f"{prep} {num_word} {noun}" if noun else f"{prep} {num_word}"

    text = _GENITIVE_PREP_NUMBER_RE.sub(genitive_prep, text)
    text = _CODE_LEADING_ZERO_RE.sub(lambda m: _speak_digit_code(m.group(1)), text)

    def before_noun(match: re.Match[str]) -> str:
        num, noun = match.group(1), match.group(2)
        gender = _noun_gender_hint(noun)
        return f"{_speak_cardinal(num, gender=gender)} {noun}"

    text = _NUMBER_FOLLOWED_BY_NOUN_RE.sub(before_noun, text)
    return _PLAIN_NUMBER_RE.sub(lambda m: _speak_cardinal(m.group(1)), text)


def _expand_tech_terms(text: str) -> str:
    return _TECH_PATTERN.sub(
        lambda m: _TECH_BY_FOLD.get(m.group(1).casefold(), m.group(1)),
        text,
    )


def _normalize_unprotected_segment(segment: str) -> str:
    value = _MARKDOWN_PAIR_RE.sub(r"\2", segment).replace("`", "")
    value = _expand_abbreviations(value)
    value = _expand_phones(value)
    value = _expand_dates_and_years(value)
    value = _THOUSANDS_GROUP_RE.sub(lambda m: m.group(1).replace(" ", ""), value)
    value = _expand_time(value)
    value = _expand_versions_and_ips(value)
    value = _expand_roman_numerals(value)
    value = _expand_ordinals(value)
    value = _expand_ranges(value)
    value = _expand_currencies_and_temps(value)
    value = _expand_percents_fractions_and_units(value)
    value = _expand_math_and_symbols(value)
    value = _expand_remaining_numbers(value)
    value = _expand_tech_terms(value)
    return value


def normalize_for_zonos3(text: str, pronunciations: dict[str, str] | None = None) -> str:
    """Normalize Russian text and retain user-controlled lexical stress hints.

    Convert dictionary accents to Unicode. The built-in TeraTTS stress entries
    can use the normal spelling with Zonos3.
    """
    cleaned = _strip_stress_and_markup(text)
    if not cleaned:
        return ""

    entries = {
        source: _strip_stress_and_markup(target) if DEFAULT_PRONUNCIATIONS.get(source) == target else target
        for source, target in (pronunciations or {}).items()
    }
    parts: list[str] = []
    for part, overridden in split_pronunciation_overrides(cleaned, entries):
        if overridden:
            parts.append(_strip_stress_and_markup(part, dictionary_stress=True))
        else:
            parts.append(_normalize_unprotected_segment(part))

    result = " ".join("".join(parts).split()).strip()
    # Collapse accidental space before punctuation introduced when stripping symbols
    result = re.sub(r"\s+([,.;:!?…])", r"\1", result)
    return result
