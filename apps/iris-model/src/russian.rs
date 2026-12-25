//! Context-sensitive expansions preceding ordinary integer and decimal replacement.
use super::*;
use crate::normalize::number;
use regex::Captures;
fn ordinal(n: u64, form: &str, d: &Value) -> String {
    let tail = if n == 0 {
        0
    } else if n % 1000 == 0 {
        n
    } else if n % 100 == 0 {
        n % 1000
    } else if n % 100 < 20 || n % 10 == 0 {
        n % 100
    } else {
        n % 10
    };
    let Some(word) = d["ordinals"][tail.to_string()].as_str() else {
        return number(n, false, false);
    };
    let head = match n - tail {
        0 => String::new(),
        1000 => "тысяча ".into(),
        x => format!("{} ", number(x, false, false)),
    };
    let soft = word.ends_with("ий");
    let mut base = word
        .chars()
        .take(word.chars().count() - 2)
        .collect::<String>();
    let endings = match form {
        "я" | "ая" => ["ая", "яя"],
        "е" | "ое" => ["ое", "ее"],
        "го" | "ого" => ["ого", "его"],
        "му" | "ому" => ["ому", "ему"],
        "м" | "ом" => ["ом", "ем"],
        "ым" => ["ым", "им"],
        _ => return format!("{head}{word}"),
    };
    if word == "третий" {
        base.push('ь');
        if form == "я" || form == "ая" {
            return format!("{head}третья");
        }
    }
    format!("{head}{base}{}", endings[soft as usize])
}
pub fn expand(mut s: String, d: &Value) -> Result<String> {
    for (pattern, iso) in [
        (r"\b((?:19|20)[0-9]{2})-([0-9]{1,2})-([0-9]{1,2})\b", true),
        (
            r"\b([0-9]{1,2})[./]([0-9]{1,2})[./]((?:19|20)[0-9]{2})\b",
            false,
        ),
    ] {
        s = crate::cached_regex(pattern)?
            .replace_all(&s, |m: &Captures| {
                let (day, year) = if iso { (3, 1) } else { (1, 3) };
                let day = m[day].parse::<usize>().unwrap();
                let month = m[2].parse::<usize>().unwrap();
                if !(1..=31).contains(&day) || !(1..=12).contains(&month) {
                    return m[0].to_owned();
                }
                format!(
                    "{} {} {} года",
                    d["DAY_GENITIVE"][day.to_string()].as_str().unwrap(),
                    d["MONTHS"][month - 1].as_str().unwrap(),
                    ordinal(m[year].parse().unwrap(), "го", d)
                )
            })
            .into_owned();
    }
    let months = d["MONTHS"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect::<Vec<_>>()
        .join("|");
    s = crate::cached_regex(&format!(r"(?i)\b(на|к)\s+([0-9]{{1,2}})\s+({months})\b"))?
        .replace_all(&s, |m: &Captures| {
            let key = if m[1].to_lowercase() == "на" {
                "DAY_ACCUSATIVE"
            } else {
                "DAY_DATIVE"
            };
            format!(
                "{} {} {}",
                &m[1],
                d[key][m[2].parse::<usize>().unwrap().to_string()]
                    .as_str()
                    .unwrap_or(&m[2]),
                &m[3]
            )
        })
        .into_owned();
    s=crate::cached_regex(r"(?i)\b(?:(в|во|к|с|от|до)\s+)?([12][0-9]{3})(?:[- ](?:й|ый|м|ом|му|ому|го|ого))?\s+(год[ау]?)\b")?.replace_all(&s,|m:&Captures|{
 let prep=m.get(1).map_or("",|x|x.as_str());
 let form=match m[3].to_lowercase().as_str(){"года"=>"го","году" if prep.to_lowercase()=="к"=>"му","году"=>"м",_=>"й"};
 format!("{} {} {}",prep,ordinal(m[2].parse().unwrap(),form,d),&m[3]).trim().to_owned()
 }).into_owned();
    s = crate::cached_regex(r"(?i)\b([0-9]{1,9})\s*-(ый|ой|ая|ое|ого|ому|ым|й|я|е|го|му|ом|м)\b")?
        .replace_all(&s, |m: &Captures| {
            ordinal(m[1].parse().unwrap(), &m[2].to_lowercase(), d)
        })
        .into_owned();
    s = crate::cached_regex(
        r"(?i)\b([0-9]{1,9})\s+(место|число|окно|поле|задание|упражнение|месте|места)\b",
    )?
    .replace_all(&s, |m: &Captures| {
        let form = match m[2].to_lowercase().as_str() {
            "месте" => "м",
            "места" => "го",
            _ => "е",
        };
        format!("{} {}", ordinal(m[1].parse().unwrap(), form, d), &m[2])
    })
    .into_owned();
    s = crate::cached_regex(r"(?i)\b(v|версия\s+v?|релиз\s+v?)?([0-9]+(?:\.[0-9]+)+)\b")?
        .replace_all(&s, |m: &Captures| {
            if m.get(1).is_none() && m[2].matches('.').count() < 2 {
                return m[0].into();
            }
            let prefix = match m.get(1).map(|p| p.as_str()) {
                None => "",
                Some("v" | "V") => "версия ",
                Some(x) => x.trim_end_matches(['V', 'v']),
            };
            format!(
                "{}{}",
                prefix,
                m[2].split('.')
                    .map(|x| d["VERSION_DIGITS"][x].as_str().unwrap_or(x))
                    .collect::<Vec<_>>()
                    .join(" точка ")
            )
        })
        .into_owned();
    let math = s
        .chars()
        .all(|c| c.is_ascii_digit() || " ().,+*/×÷^=-".contains(c));
    if !math {
        s = crate::cached_regex(r"(?i)\b(?:(от|с)\s+)?([0-9]{1,12})\s*(?:[-–—]|до)\s*([0-9]{1,12})\b")?
            .replace_all(&s, |m: &Captures| {
                let genitive = |n: &str| {
                    number(n.parse().unwrap(), false, false)
                        .split_whitespace()
                        .map(|x| d["genitive"][x].as_str().unwrap_or(x))
                        .collect::<Vec<_>>()
                        .join(" ")
                };
                format!(
                    "{} {} до {}",
                    m.get(1).map_or("от", |x| x.as_str()),
                    genitive(&m[2]),
                    genitive(&m[3])
                )
            })
            .into_owned();
    }
    for _ in 0..2 {
        s = crate::cached_regex(r"([0-9)])\s*(\*\*|[+\-^*×·/÷=])\s*([0-9(])")?
            .replace_all(&s, |m: &Captures| {
                let op = match &m[2] {
                    "+" => "плюс",
                    "-" => "минус",
                    "^" | "**" => "в степени",
                    "/" | "÷" => "разделить на",
                    "=" => "равно",
                    _ => "умножить на",
                };
                format!("{} {op} {}", &m[1], &m[3])
            })
            .into_owned();
    }
    Ok(s)
}
