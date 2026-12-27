// Recognize direct requests only. The desktop resolves names against its own
// catalog and asks for confirmation before starting an executable.
pub(crate) fn launch_query(text: &str) -> Option<String> {
    let text = text.trim().trim_end_matches(['.', '!', '?', ' ']).trim();
    let spoken = text.replace(',', ", ");
    let mut words: Vec<&str> = spoken.split_whitespace().collect();
    fn lower(word: &str) -> String {
        word.trim_matches([',', ':']).to_lowercase()
    }
    if words
        .first()
        .is_some_and(|w| matches!(lower(w).as_str(), "ирис" | "iris"))
    {
        words.remove(0);
    }
    if words
        .first()
        .is_some_and(|w| matches!(lower(w).as_str(), "пожалуйста" | "please"))
    {
        words.remove(0);
    }
    if words
        .first()
        .is_some_and(|w| matches!(lower(w).as_str(), "можешь" | "можете" | "could" | "can"))
    {
        let english = matches!(lower(words[0]).as_str(), "could" | "can");
        words.remove(0);
        if english {
            if words.first().is_none_or(|w| lower(w) != "you") {
                return None;
            }
            words.remove(0);
        }
    }
    if words
        .first()
        .is_some_and(|w| matches!(lower(w).as_str(), "please" | "пожалуйста"))
    {
        words.remove(0);
    }
    let verb = lower(words.first()?);
    if !matches!(
        verb.as_str(),
        "запусти"
            | "запустить"
            | "открой"
            | "открыть"
            | "включи"
            | "включить"
            | "launch"
            | "open"
            | "start"
    ) {
        return None;
    }
    words.remove(0);
    words.retain(|w| !matches!(lower(w).as_str(), "пожалуйста" | "please"));
    while words.first().is_some_and(|w| {
        matches!(
            lower(w).as_str(),
            "мне"
                | "нам"
                | "приложение"
                | "программу"
                | "программа"
                | "приложения"
                | "браузер"
                | "the"
                | "a"
                | "an"
                | "application"
                | "program"
                | "app"
                | "browser"
        )
    }) {
        // A standalone browser request can still be resolved in the picker.
        if words.len() == 1 && matches!(lower(words[0]).as_str(), "браузер" | "browser") {
            break;
        }
        words.remove(0);
    }
    let target = words
        .join(" ")
        .trim_end_matches(',')
        .trim_matches(['"', '«', '»', '“', '”'])
        .trim()
        .to_owned();
    let first = target.split_whitespace().next()?.to_lowercase();
    let lower_target = target.to_lowercase();
    // Coding Agent and task requests have their own handlers.
    if [
        "coding agent",
        "coding-agent",
        "кодинг агент",
        "кодинг-агент",
        "кодовый агент",
    ]
    .iter()
    .any(|name| lower_target == *name || lower_target.starts_with(&format!("{name} ")))
        || matches!(
            first.as_str(),
            "тест"
                | "тесты"
                | "тестирование"
                | "сборку"
                | "сборка"
                | "проект"
                | "задачу"
                | "команду"
                | "скрипт"
                | "tests"
                | "test"
                | "build"
                | "command"
                | "script"
        )
        || lower_target.starts_with("www.")
        || lower_target.rsplit_once('.').is_some_and(|(_, ext)| {
            matches!(ext, "com" | "ru" | "org" | "io" | "dev" | "uk" | "рф")
        })
    {
        return None;
    }
    // These verbs also refer to web pages, settings, media and other skills.
    // Keep those requests available to their respective handlers.
    if [
        "сайт",
        "ссылк",
        "страниц",
        "документ",
        "погод",
        "поиск",
        "музык",
        "видео",
        "настройк",
        "источник",
        "новост",
        "свет",
        "звук",
        "блют",
        "камер",
        "микрофон",
    ]
    .iter()
    .any(|prefix| first.starts_with(prefix))
        || matches!(
            first.as_str(),
            "вкладку"
                | "вкладка"
                | "интернет"
                | "ютубе"
                | "tab"
                | "файл"
                | "файла"
                | "файлы"
                | "файлик"
                | "site"
                | "link"
                | "page"
                | "file"
                | "document"
                | "weather"
                | "search"
                | "music"
                | "video"
                | "settings"
                | "source"
                | "news"
                | "light"
                | "sound"
        )
        || target.chars().count() > 80
        || !target
            .chars()
            .all(|c| c.is_alphanumeric() || " ._+-".contains(c))
        || target.split_whitespace().any(|w| {
            let w = lower(w);
            ["ссылк", "источник", "погод", "поиск", "музык", "вкладк"]
                .iter()
                .any(|prefix| w.starts_with(prefix))
        })
        || target.split_whitespace().any(|w| {
            matches!(
                lower(w).as_str(),
                "и" | "или" | "and" | "or" | "потом" | "затем" | "не" | "not"
            )
        })
    {
        return None;
    }
    Some(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_requests_only() {
        for (input, expected) in [
            ("Ирис, запусти Блокнот!", "Блокнот"),
            ("Ирис,открой Блокнот, пожалуйста.", "Блокнот"),
            ("Ирис, можешь, пожалуйста, открыть Хром?", "Хром"),
            ("Ирис запусти пожалуйста телеграм", "телеграм"),
            (
                "Открой приложение «Visual Studio Code»",
                "Visual Studio Code",
            ),
            ("открой мне браузер Chrome", "Chrome"),
            ("можешь открыть Firefox?", "Firefox"),
            ("Ирис, можешь открыть браузер?", "браузер"),
            ("please open Chrome", "Chrome"),
            ("could you please open Firefox", "Firefox"),
            ("Запустить программу Telegram", "Telegram"),
            ("Открой FileZilla", "FileZilla"),
            ("launch FileZilla Client", "FileZilla Client"),
            ("open MusicBee", "MusicBee"),
            ("открой Файлзилла", "Файлзилла"),
        ] {
            assert_eq!(launch_query(input).as_deref(), Some(expected), "{input}");
        }
        for input in [
            "не открывай Chrome",
            "не надо открывать Chrome",
            "как открыть Chrome",
            "можешь не открывать Chrome",
            "don't open Chrome",
            "запусти Chrome и Firefox",
            "запусти Chrome,Firefox",
            "запусти C:\\Windows\\cmd.exe",
            "open https://example.com",
            "запусти",
            "open foo & bar",
            "открой сайт example.com",
            "открой мне ссылку",
            "включи поиск",
            "включи погоду",
            "включи музыку",
            "открой источник",
            "открой файл",
            "open the link",
            "открой настройки",
            "открой последний источник",
            "открой мне последнюю ссылку",
            "включи поиск источников",
            "запусти Coding Agent",
            "запусти тесты",
            "открой google.com",
        ] {
            assert!(launch_query(input).is_none(), "{input}");
        }
    }
}
