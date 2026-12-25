use super::*;
use regex::Captures;
use unicode_normalization::UnicodeNormalization;
fn plural(n: u64, words: [&str; 3]) -> &str {
    words[if (11..=14).contains(&(n % 100)) {
        2
    } else {
        match n % 10 {
            1 => 0,
            2..=4 => 1,
            _ => 2,
        }
    }]
}
pub(super) fn number(n: u64, en: bool, female: bool) -> String {
    let ones = if en {
        "zero one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen seventeen eighteen nineteen"
    } else {
        "ноль один два три четыре пять шесть семь восемь девять десять одиннадцать двенадцать тринадцать четырнадцать пятнадцать шестнадцать семнадцать восемнадцать девятнадцать"
    };
    if n < 20 {
        if !en && female && (1..=2).contains(&n) {
            return if n == 1 { "одна" } else { "две" }.into();
        }
        return ones.split_whitespace().nth(n as usize).unwrap().into();
    }
    let (head, rest, sep) = if n < 100 {
        let tens = if en {
            "twenty thirty forty fifty sixty seventy eighty ninety"
        } else {
            "двадцать тридцать сорок пятьдесят шестьдесят семьдесят восемьдесят девяносто"
        };
        (
            tens.split_whitespace()
                .nth((n / 10 - 2) as usize)
                .unwrap()
                .to_string(),
            n % 10,
            if en { "-" } else { " " },
        )
    } else if n < 1000 {
        let h = if en {
            format!("{} hundred", number(n / 100, true, false))
        } else {
            "сто двести триста четыреста пятьсот шестьсот семьсот восемьсот девятьсот"
                .split_whitespace()
                .nth((n / 100 - 1) as usize)
                .unwrap()
                .into()
        };
        (h, n % 100, if en { " and " } else { " " })
    } else {
        let mut unit = 1000;
        let mut i = 0;
        while n / unit >= 1000 && i < 5 {
            i += 1;
            unit *= 1000
        }
        let count = n / unit;
        let name = if en {
            [
                "thousand",
                "million",
                "billion",
                "trillion",
                "quadrillion",
                "quintillion",
            ][i]
        } else {
            plural(
                count,
                [
                    ["тысяча", "тысячи", "тысяч"],
                    ["миллион", "миллиона", "миллионов"],
                    ["миллиард", "миллиарда", "миллиардов"],
                    ["триллион", "триллиона", "триллионов"],
                    ["квадриллион", "квадриллиона", "квадриллионов"],
                    ["квинтиллион", "квинтиллиона", "квинтиллионов"],
                ][i],
            )
        };
        (
            format!("{} {name}", number(count, en, i == 0)),
            n % unit,
            if en && n % unit < 100 {
                " and "
            } else if en {
                ", "
            } else {
                " "
            },
        )
    };
    if rest == 0 {
        head
    } else {
        format!("{head}{sep}{}", number(rest, en, female))
    }
}
fn literal(raw: &str, en: bool) -> String {
    let sign = if raw.starts_with('-') {
        if en { "minus " } else { "минус " }
    } else {
        ""
    };
    let mut parts = raw.trim_start_matches('-').split(['.', ',']);
    let integer = parts.next().unwrap();
    let digits = |s: &str| {
        s.chars()
            .filter_map(|x| x.to_digit(10))
            .map(|d| number(d as u64, en, false))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let Ok(n) = integer.parse::<u64>() else {
        return digits(integer);
    };
    let Some(f) = parts.next() else {
        return format!("{sign}{}", number(n, en, false));
    };
    if en {
        return format!("{sign}{} point {}", number(n, true, false), digits(f));
    }
    let Some(stem) = [
        "десят",
        "сот",
        "тысячн",
        "десятитысячн",
        "стотысячн",
        "миллионн",
    ]
    .get(f.len() - 1) else {
        return format!("{sign}{} запятая {}", number(n, false, false), digits(f));
    };
    let frac = f.parse().unwrap_or(0);
    format!(
        "{sign}{} {} {} {stem}{}",
        number(n, false, true),
        plural(n, ["целая", "целых", "целых"]),
        number(frac, false, true),
        plural(frac, ["ая", "ых", "ых"])
    )
}
fn normalize(text: &str, en: bool, dict: &Value) -> Result<String> {
    let mut buf = Vec::new();
    for c in text.nfd() {
        if c == '\u{301}' {
            if let Some(prev) = buf.pop() {
                buf.extend(['+', prev]);
            }
        } else {
            buf.push(c)
        }
    }
    let mut s = buf
        .into_iter()
        .nfc()
        .collect::<String>()
        .replace(['−', '‑'], "-")
        .replace(['„', '“', '”'], "\"")
        .replace(['‘', '’'], "'")
        .replace(['[', ']', '{', '}'], " ")
        .replace('\u{ad}', "")
        .replace('\u{a0}', " ");
    if !en {
        for pair in dict["tech"].as_array().unwrap() {
            let re = crate::cached_regex(&format!("(?i){}", pair[0].as_str().unwrap()))?;
            s = re.replace_all(&s, pair[1].as_str().unwrap()).into_owned();
        }
        s = crate::russian::expand(s, dict)?;
        s = crate::cached_regex(r"\b([01]?[0-9]|2[0-3]):([0-5][0-9])\b")?
            .replace_all(&s, |m: &Captures| {
                let h = m[1].parse().unwrap();
                let min = m[2].parse().unwrap();
                let tail = if min == 0 {
                    "ровно".into()
                } else {
                    format!(
                        "{} {}",
                        number(min, false, true),
                        plural(min, ["минута", "минуты", "минут"])
                    )
                };
                format!(
                    "{} {} {tail}",
                    number(h, false, false),
                    plural(h, ["час", "часа", "часов"])
                )
            })
            .into_owned();
        let list = |key: &str| {
            dict[key]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect::<Vec<_>>()
                .join("|")
        };
        s = crate::cached_regex(&format!(r"(?i)\b([0-9]{{1,2}})\s+({})\b", list("MONTHS")))?
            .replace_all(&s, |m: &Captures| {
                format!(
                    "{} {}",
                    dict["DAY_GENITIVE"][m[1].parse::<u32>().unwrap().to_string()]
                        .as_str()
                        .unwrap_or(&m[1]),
                    &m[2]
                )
            })
            .into_owned();
        s = crate::cached_regex(&format!(
            r"(?i)\b([0-9]+)\s+({})\b",
            list("FEMININE_CARDINAL_NOUNS")
        ))?
        .replace_all(&s, |m: &Captures| {
            format!(
                "{} {}",
                m[1].parse()
                    .map(|n| number(n, false, true))
                    .unwrap_or_else(|_| literal(&m[1], false)),
                &m[2]
            )
        })
        .into_owned();
        s = crate::cached_regex(r"(-?[0-9]+(?:[.,][0-9]+)?)\s*%")?
            .replace_all(&s, |m: &Captures| {
                format!(
                    "{} {}",
                    literal(&m[1], false),
                    m[1].trim_start_matches('-')
                        .parse()
                        .map(|n| plural(n, ["процент", "процента", "процентов"]))
                        .unwrap_or("процента")
                )
            })
            .into_owned();
        s = crate::cached_regex(r"\s*[—–]\s*|\s+-\s+")?
            .replace_all(&s, "; ")
            .into_owned();
        s = s.replace('%', " процентов");
    } else {
        s = crate::cached_regex(r"\s*[—–]\s*|\s+-\s+")?
            .replace_all(&s, ", ")
            .into_owned();
        s = s.replace('%', " percent");
    }
    s = crate::cached_regex(r"-?[0-9]+(?:[.,][0-9]+)?")?
        .replace_all(&s, |m: &Captures| literal(&m[0], en))
        .into_owned();
    s = crate::cached_regex(r"\s+([,;:.!?…])")?
        .replace_all(&s, "$1")
        .into_owned();
    s = crate::cached_regex(r"([,.!?;:…])([^\s<])")?
        .replace_all(&s, "$1 $2")
        .into_owned();
    Ok(s.replace('…', "...")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" "))
}
pub fn spans(r: &Value) -> Result<Vec<(String, String)>> {
    let dict: Value = serde_json::from_str(include_str!("lexicon.json"))?;
    let raw_text = r["text"].as_str().context("missing text")?;
    let text_owned: String;
    let text = if raw_text.chars().count() > 1024 {
        let mut prefix: String = raw_text.chars().take(1024).collect();
        if let Some(pos) = prefix.rfind(char::is_whitespace) {
            if pos > 0 {
                prefix.truncate(pos);
            }
        }
        text_owned = prefix;
        text_owned.as_str()
    } else {
        raw_text
    };
    ensure!(!text.trim().is_empty());
    let mut result = vec![];
    let mut add = |lang: &str, raw: &str| -> Result<()> {
        if raw.trim().is_empty() {
            return Ok(());
        }
        let mut s = String::new();
        let mut pos = 0;
        if let Some(map) = r["pronunciations"].as_object() {
            let mut keys: Vec<_> = map.keys().filter(|k| !k.is_empty()).collect();
            keys.sort_by_key(|k| std::cmp::Reverse(k.len()));
            if !keys.is_empty() {
                let pattern = keys
                    .iter()
                    .map(|k| regex::escape(k))
                    .collect::<Vec<_>>()
                    .join("|");
                for m in crate::cached_regex(&format!(r"(?i)\b(?:{pattern})\b"))?.find_iter(raw) {
                    s.push_str(&raw[pos..m.start()]);
                    let key = keys
                        .iter()
                        .find(|k| k.to_lowercase() == m.as_str().to_lowercase())
                        .context("lexicon")?;
                    s.push_str(map[*key].as_str().context("pronunciation")?);
                    pos = m.end();
                }
            }
        }
        s.push_str(&raw[pos..]);
        let prepared = normalize(&s, lang == "en", &dict)?;
        if !prepared.is_empty() {
            result.push((lang.into(), prepared));
        }
        Ok(())
    };
    let mut end = 0;
    for tag in crate::cached_regex(r"(?s)<(ru|en)>(.*?)</(ru|en)>")?.captures_iter(text) {
        let m = tag.get(0).unwrap();
        ensure!(tag[1] == tag[3], "invalid tags");
        let before = text[end..m.start()].replace(['<', '>'], " ");
        let inner = tag[2].replace(['<', '>'], " ");
        add("ru", &before)?;
        add(&tag[1], &inner)?;
        end = m.end();
    }
    let tail = text[end..].replace(['<', '>'], " ");
    add("ru", &tail)?;
    ensure!(!result.is_empty());
    Ok(result)
}
#[test]
fn numbers() {
    assert_eq!(
        literal("-2.25", false),
        "минус две целых двадцать пять сотых"
    );
    assert_eq!(literal("42", true), "forty-two");
    assert_eq!(literal("2131", false), "две тысячи сто тридцать один");
    assert!(spans(&json!({"text":"<en>42</ru>"})).is_err());
    let samples = [
        (
            "Сегодня 21 декабря. Встреча в 15:30.",
            "Сегодня двадцать первого декабря. Встреча в пятнадцать часов тридцать минут.",
        ),
        (
            "На GitHub уже 42 проекта. Всё готово!",
            "На Гитх+аб уже сорок два проекта. Всё готово!",
        ),
        (
            "2026-12-21",
            "двадцать первого декабря две тысячи двадцать шестого года",
        ),
        ("в 2026 году", "в две тысячи двадцать шестом году"),
        ("5 + 2 = 7", "пять плюс два равно семь"),
        ("<en>42 projects</en>", "forty-two projects"),
    ];
    for (s, expected) in samples {
        assert_eq!(spans(&json!({"text":s})).unwrap()[0].1, expected);
    }
}
