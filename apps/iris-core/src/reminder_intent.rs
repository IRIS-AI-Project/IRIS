//! Only the current, explicit user request can set a deadline and title.
use chrono::{DateTime, Datelike, Duration, Local, TimeZone, Utc};

#[derive(Debug)]
pub(super) enum Request {
    Clarify,
    Create(String, DateTime<Utc>),
}

fn count(token: &str) -> Option<i64> {
    Some(match token {
        "один" | "одну" | "одна" | "a" | "an" | "one" => 1,
        "два" | "две" | "two" => 2,
        "три" | "three" => 3,
        "четыре" => 4,
        "пять" | "five" => 5,
        "шесть" => 6,
        "семь" => 7,
        "восемь" => 8,
        "девять" => 9,
        "десять" | "ten" => 10,
        "одиннадцать" => 11,
        "двенадцать" => 12,
        "тринадцать" => 13,
        "четырнадцать" => 14,
        "пятнадцать" => 15,
        "шестнадцать" => 16,
        "семнадцать" => 17,
        "восемнадцать" => 18,
        "девятнадцать" => 19,
        "двадцать" => 20,
        "тридцать" => 30,
        "сорок" => 40,
        "пятьдесят" => 50,
        "шестьдесят" => 60,
        _ if token.bytes().all(|c| c.is_ascii_digit()) => token
            .parse::<i64>()
            .ok()
            .filter(|n| (1..=100000).contains(n))?,
        _ => return None,
    })
}

fn relative(words: &[&str]) -> Option<(Duration, usize)> {
    let (n, used) = match words {
        ["полчаса", ..] => return Some((Duration::minutes(30), 1)),
        ["пол", "часа", ..] => return Some((Duration::minutes(30), 2)),
        ["half", "an", "hour", ..] => return Some((Duration::minutes(30), 3)),
        ["полтора", "часа", ..] => return Some((Duration::minutes(90), 2)),
        ["минуту" | "секунду" | "час" | "день" | "неделю", ..] => (1, 0),
        [
            tens @ ("двадцать" | "тридцать" | "сорок" | "пятьдесят"),
            units,
            ..,
        ] if count(units).is_some_and(|n| n < 10) => (count(tens)? + count(units)?, 2),
        [n, ..] => (count(n)?, 1),
        _ => return None,
    };
    let duration = match *words.get(used)? {
        "секунду" | "секунды" | "секунд" | "сек" | "seconds" | "second" => {
            Duration::seconds(n)
        }
        "минуту" | "минуты" | "минут" | "мин" | "minutes" | "minute" => {
            Duration::minutes(n)
        }
        "час" | "часа" | "часов" | "hours" | "hour" => Duration::hours(n),
        "день" | "дня" | "дней" | "day" | "days" => Duration::days(n),
        "неделю" | "недели" | "недель" | "week" | "weeks" => Duration::weeks(n),
        _ => return None,
    };
    (duration <= Duration::days(366 * 5)).then_some((duration, used + 1))
}

fn weekday(word: &str) -> Option<i64> {
    Some(match word {
        "понедельник" => 0,
        "вторник" => 1,
        "среду" => 2,
        "четверг" => 3,
        "пятницу" => 4,
        "субботу" => 5,
        "воскресенье" => 6,
        _ => return None,
    })
}

fn deadline(words: &[&str], now: DateTime<Local>) -> Option<(DateTime<Utc>, usize)> {
    if matches!(words.first(), Some(&("через" | "in"))) {
        let (duration, consumed) = relative(&words[1..])?;
        return Some(((now + duration).to_utc(), consumed + 1));
    }
    let (day, token, mut used) = match words {
        ["в" | "во", name, "в", t, ..] => {
            let today = i64::from(now.weekday().num_days_from_monday());
            (Some((weekday(name)? - today).rem_euclid(7)), *t, 4)
        }
        ["завтра", "в", t, ..] => (Some(1), *t, 3),
        ["послезавтра", "в", t, ..] => (Some(2), *t, 3),
        ["сегодня", "в", t, ..] => (Some(0), *t, 3),
        ["в" | "at", t, ..] => (None, *t, 2),
        _ => return None,
    };
    let (h, minute) = if let Some((h, m)) = token.split_once(':') {
        if m.len() != 2
            || !(1..=2).contains(&h.len())
            || !h.bytes().chain(m.bytes()).all(|b| b.is_ascii_digit())
        {
            return None;
        }
        (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?)
    } else {
        (count(token)? as u32, 0)
    };
    let hour = match words.get(used).copied() {
        Some(period @ ("утра" | "ночи" | "дня" | "вечера")) => {
            used += 1;
            match (h, period) {
                (1..=11, "утра" | "ночи") => h,
                (1..=11, "дня" | "вечера") => h + 12,
                (12, "дня") => 12,
                (12, "ночи") => 0,
                _ => return None,
            }
        }
        _ if token.contains(':') || (13..=23).contains(&h) => h,
        _ => return None, // «в семь» is ambiguous.
    };
    let mut time = (now.date_naive() + Duration::days(day.unwrap_or_default()))
        .and_hms_opt(hour, minute, 0)?;
    if day.is_none() && time <= now.naive_local() {
        time += Duration::days(1);
    }
    // Never guess a time across an ambiguous or skipped local hour.
    let due = Local.from_local_datetime(&time).single()?;
    (due > now).then_some((due.to_utc(), used))
}

pub(super) fn parse(text: &str, now: DateTime<Local>) -> Option<Request> {
    let original = text.split_whitespace().collect::<Vec<_>>();
    let normalized = original
        .iter()
        .map(|t| t.to_lowercase())
        .collect::<Vec<_>>()
        .join(" ");
    let body = super::command_body(&normalized);
    let mut words = body
        .split_whitespace()
        .map(|t| t.trim_end_matches([',', '.', '!', '?']))
        .collect::<Vec<_>>();
    let mut skip = match words.as_slice() {
        ["напомни" | "напомните" | "напомнить", ..] => 1,
        ["поставь" | "создай" | "установи", "напоминание", ..] => 2,
        ["remind", "me", ..] => 2,
        _ => return None,
    };
    while matches!(words.get(skip), Some(&("мне" | "пожалуйста" | "please"))) {
        skip += 1;
    }
    let offset = original.len() - words.len() + skip;
    words.drain(..skip);
    if matches!(
        words.first(),
        Some(
            &("кто"
                | "что"
                | "как"
                | "где"
                | "почему"
                | "когда"
                | "чем"
                | "какой"
                | "which"
                | "what"
                | "how")
        )
    ) {
        return None;
    }
    let mut parsed = None;
    for i in 0..words.len() {
        if i > 0
            && words[i] == "в"
            && (matches!(words[i - 1], "сегодня" | "завтра" | "послезавтра")
                || weekday(words[i - 1]).is_some())
        {
            // The whole day/time expression was already considered, including
            // invalid past deadlines. Do not retry it as a bare clock time.
            continue;
        }
        let Some((due, n)) = deadline(&words[i..], now) else {
            continue;
        };
        if parsed.is_some() || (i != 0 && i + n != words.len()) {
            return Some(Request::Clarify);
        }
        let title = if i == 0 {
            &original[offset + n..]
        } else {
            &original[offset..offset + i]
        };
        let title = title.join(" ");
        let title = title.trim_matches([',', ' ', '.', '?', '!']);
        let lower = title.to_lowercase();
        if title.is_empty()
            || title.chars().count() > 500
            || lower.contains("не напоминай")
            || lower.contains("отмена")
            || lower.contains("не надо")
            || lower.split_whitespace().any(|w| {
                matches!(w, "сегодня" | "завтра" | "послезавтра" | "через") || weekday(w).is_some()
            })
            || lower
                .split_whitespace()
                .next()
                .is_some_and(|w| count(w).is_some() || matches!(w, "и" | "через" | "или"))
        {
            return Some(Request::Clarify);
        }
        parsed = Some(Request::Create(title.to_owned(), due));
    }
    Some(parsed.unwrap_or(Request::Clarify))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spoken_and_written_deadlines_use_local_clock_and_original_title() {
        let now = Local.with_ymd_and_hms(2026, 2, 4, 15, 5, 0).unwrap();
        for (text, minutes) in [
            (
                "Ирис, напомни мне, пожалуйста, через пять минут позвонить Ане.",
                5,
            ),
            ("Поставь напоминание позвонить Ане через 10 минут", 10),
            ("напомни через минуту позвонить Ане", 1),
            ("напомни через двадцать пять минут позвонить Ане", 25),
            ("напомни в семь вечера позвонить Ане", 235),
            ("напомни в 7:30 вечера позвонить Ане", 265),
            ("напомни в четверг в девять утра позвонить Ане", 1075),
            ("напомни позвонить Ане в пятницу в 09:00", 2515),
            ("Ирис можешь напомнить через полчаса позвонить Ане?", 30),
            ("remind me in an hour позвонить Ане", 60),
            ("напомни завтра в 09:00 позвонить Ане", 1075),
            ("напомни позвонить Ане в 15:10", 5),
            ("напомни в 14:05 позвонить Ане", 1380),
        ] {
            let Some(Request::Create(title, due)) = parse(text, now) else {
                panic!("{text}")
            };
            assert_eq!(title, "позвонить Ане");
            assert_eq!(due, now.to_utc() + Duration::minutes(minutes), "{text}");
        }
    }

    #[test]
    fn no_action_for_ambiguous_time_past_time_or_quotes() {
        let now = Local.with_ymd_and_hms(2026, 2, 4, 15, 5, 0).unwrap();
        assert!(matches!(
            parse("напомни сегодня в 13:15 тест", now),
            Some(Request::Clarify)
        ));
        for text in [
            "не напомни через 5 минут тест",
            "«напомни через час тест»",
            "напомни кто это",
            "он сказал напомни через минуту тест",
        ] {
            assert!(parse(text, Local::now()).is_none(), "{text}");
        }
        for text in [
            "напомни через 5 минут",
            "напомни через 0 минут тест",
            "напомни через час и пять минут тест",
            "напомни в семь тест",
            "напомни завтра в 29:99 тест",
            "напомни завтра позвонить в 09:00",
            "напомни в среду в 12:00 тест",
            "напомни про тест",
            "напомни через час или через два часа тест",
        ] {
            assert!(matches!(parse(text, now), Some(Request::Clarify)), "{text}");
        }
    }
}
