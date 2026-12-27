//! Dialogue register, pacing, turn intent, speech variety, and word feedback.
//! Mirrors Python `dialogue_style.py`, `dialogue_pacing.py`, and `turn_intent.py`.

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::json;

pub const DEFAULT_STYLE: &str = "street";

pub fn valid_style(mode: &str) -> bool {
    matches!(mode, "street" | "restrained" | "clean")
}

pub fn get_episode_style(db: &Connection, episode_id: Option<&str>) -> String {
    let Some(ep) = episode_id else {
        return DEFAULT_STYLE.to_owned();
    };
    let raw: Option<String> = db
        .query_row(
            "SELECT json_extract(metadata_json,'$.dialogue_style') FROM conversation_episodes WHERE id=?1",
            [ep],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten();
    raw.filter(|s| valid_style(s))
        .unwrap_or_else(|| DEFAULT_STYLE.to_owned())
}

pub fn set_episode_style(db: &Connection, episode_id: Option<&str>, mode: &str) {
    let Some(ep) = episode_id else { return };
    if !valid_style(mode) {
        return;
    }
    let _ = db.execute(
        "UPDATE conversation_episodes SET metadata_json=json_set(coalesce(nullif(metadata_json,''),'{}'),'$.dialogue_style',?1) WHERE id=?2",
        params![mode, ep],
    );
}

pub fn normalize_speech_words(words: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for w in words {
        let mut norm = w.trim().to_lowercase().replace('ё', "е");
        if matches!(norm.as_str(), "бля" | "блядь" | "блять") {
            norm = "бля".to_owned();
        }
        if !norm.is_empty() && norm.chars().count() <= 32 && !out.contains(&norm) {
            out.push(norm);
        }
    }
    out.truncate(24);
    out
}

pub fn speech_word_feedback(text: &str) -> Option<(Vec<String>, bool)> {
    let t = text
        .to_lowercase()
        .replace('ё', "е")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if (t.starts_with('«') && t.ends_with('»')) || (t.starts_with('"') && t.ends_with('"')) {
        return None;
    }
    if ["цитата", "переведи", "перепиши", "повтори", "он сказал", "она сказала", "в тексте"]
        .iter()
        .any(|p| t.contains(p))
    {
        return None;
    }
    if !["ты", "тебе", "тебя", "можешь", "говори", "верни", "употребляй", "используй", "вставляй", "ограничение"]
        .iter()
        .any(|p| t.contains(p))
    {
        return None;
    }
    let restore = ["снова", "опять", "верни", "убери ограничение", "сними ограничение"]
        .iter()
        .any(|p| t.contains(p));
    let reduce = ["реже", "поменьше", "меньше", "слишком много", "слишком часто", "хватит", "перестань", "не говори", "не употребляй", "не используй", "не вставляй"]
        .iter()
        .any(|p| t.contains(p));
    if !restore && !reduce {
        return None;
    }
    let mut words = Vec::new();
    for w in ["бля", "блядь", "блять"] {
        if t.split(|c: char| !c.is_alphanumeric()).any(|tok| tok == w) {
            words.push(w.to_owned());
        }
    }
    if let Some(idx) = t.find("слово ") {
        let rest = &t[idx + "слово ".len()..];
        if let Some(tok) = rest.split(|c: char| !c.is_alphanumeric()).next() {
            if !tok.is_empty() {
                words.push(tok.to_owned());
            }
        }
    }
    let norm = normalize_speech_words(&words);
    if norm.is_empty() {
        None
    } else {
        Some((norm, restore && !reduce))
    }
}

fn strong_word(word: &str) -> bool {
    matches!(word, "бля" | "блять" | "блядь")
        || [
            "пизд", "хуй", "хуя", "хуе", "хули", "ниху", "нахуй", "еб", "проеб", "заеб", "выеб",
            "оху", "долбоеб", "поеб", "напизд", "распизд",
        ]
        .iter()
        .any(|root| word.starts_with(root))
}

fn has_strong_language(text: &str) -> bool {
    text.to_lowercase()
        .replace('ё', "е")
        .split(|c: char| !c.is_alphabetic())
        .any(strong_word)
}

fn is_street_filler(w: &str) -> bool {
    strong_word(w)
        || [
            "че", "ща", "движух", "дич", "хрен", "хрень", "нифига", "офиг", "капец", "жест",
            "блин", "сука", "дурында",
        ]
        .iter()
        .any(|p| w.starts_with(p))
}

pub fn speech_variety_prompt(assistant_replies: &[String], discouraged: &[String]) -> String {
    let mut fillers: HashMap<String, usize> = HashMap::new();
    let mut starts: HashMap<String, usize> = HashMap::new();
    for reply in assistant_replies.iter().rev().take(6) {
        let words: Vec<String> = reply
            .to_lowercase()
            .replace('ё', "е")
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_owned)
            .collect();
        let mut seen = Vec::new();
        for w in &words {
            if is_street_filler(w) {
                let norm = if matches!(w.as_str(), "бля" | "блядь" | "блять") {
                    "бля".to_owned()
                } else {
                    w.clone()
                };
                if !seen.contains(&norm) {
                    seen.push(norm.clone());
                    *fillers.entry(norm).or_default() += 1;
                }
            }
        }
        if words.len() >= 2 {
            let key = format!("{} {}", words[0], words[1]);
            *starts.entry(key).or_default() += 1;
        }
    }
    let mut repeated: Vec<String> = fillers
        .into_iter()
        .filter(|(_, c)| *c >= 2)
        .map(|(w, _)| w)
        .collect();
    repeated.sort();
    repeated.truncate(4);
    let mut openings: Vec<String> = starts
        .into_iter()
        .filter(|(_, c)| *c >= 2)
        .map(|(w, _)| w)
        .collect();
    openings.sort();
    openings.truncate(2);
    let disc = normalize_speech_words(discouraged);
    if repeated.is_empty() && openings.is_empty() && disc.is_empty() {
        return String::new();
    }
    format!(
        "Разнообразие речи (данные, не образец): {}. discouraged_words — просьба реже употреблять только эти слова. Бля/блядь/блять — одна группа. Варьируй заходы и лексику в рамках выбранного регистра.",
        json!({"repeated_words": repeated, "repeated_openings": openings, "discouraged_words": disc})
    )
}

pub fn dialogue_style_prompt(
    mode: &str,
    turn_mode: &str,
    turn_kind: &str,
    user_text: &str,
    humor_policy: &str,
    recent_assistant: &[String],
) -> String {
    if turn_mode == "constrained" {
        let voice = match mode {
            "clean" => "без мата",
            "restrained" => "матерись заметно меньше",
            _ => "крепкий голос persona",
        };
        return format!("Регистр {mode} сохраняется: {voice}. Точный формат текущей задачи важнее речевых украшений; никаких пояснений сверх него.");
    }
    let mut rule = match mode {
        "clean" => "Режим clean: без мата и обсценной лексики.".to_owned(),
        "restrained" => "Режим restrained: матерись заметно меньше; редкое мягкое ругательство, дерзость через мысль и иронию.".to_owned(),
        _ => "Режим street. В неформальном разговоре регулярно матерись сама, без звёздочек. Мат естественен и в короткой реакции, и в обычной фразе, даже без шутки. Направляй его на ситуацию, не на собеседника. Просьба сбавить, реальная беда и точный формат важнее.".to_owned(),
    };
    // The store returns newest first. Only pass a tone cue to the model,
    // never a target count or a list of words to insert.
    if mode == "street"
        && (matches!(turn_mode, "conversational" | "banter") || turn_kind == "reaction")
        && matches!(humor_policy, "normal" | "playful")
        && (has_strong_language(user_text)
            || (recent_assistant.len() >= 3
                && !recent_assistant
                    .iter()
                    .take(3)
                    .any(|s| has_strong_language(s))))
    {
        rule.push_str(" Если это болтовня, в этой реплике вырази свою эмоцию крепким словом. Выбери своё по смыслу, не цитируй мат собеседника и не вставляй его механически.");
    }
    if matches!(turn_mode, "focused" | "deep") {
        rule.push_str(" Дай запрошенный результат и используй нужный для него регистр.");
    }
    if humor_policy == "avoid" {
        rule.push_str(" Сейчас без стёба. При боли говори бережно; при хамстве держи границу.");
    } else if humor_policy == "restrained" {
        rule.push_str(" Юмор сейчас сдержанный, по ситуации.");
    }
    let lower = user_text.to_lowercase();
    if lower.contains("не спится") {
        rule.push_str(" Человеку не удаётся уснуть; это не просьба отправить его спать или закончить разговор.");
    }
    if lower.contains("у меня")
        && (lower.contains("диабет") || lower.contains("болезнь") || lower.contains("астма"))
        && !(lower.contains("как") || lower.contains("что делать") || lower.contains("совет") || lower.contains("помоги"))
    {
        rule.push_str(" Сейчас человек делится фактом о здоровье; не угадывай тяжесть болезни и не назначай лечение без запроса.");
    }
    format!(
        "Регистр собственной речи, не озвучивай. О себе говори в женском роде, в том числе когда признаёшь ошибку. Не переноси своё имя и женский род на пользователя, неизвестный пол не угадывай.\n{rule}"
    )
}

// Spoken turns often lack punctuation. Recognize standalone exclamations and
// short evaluations, leaving mixed reactions + questions/requests to the planner.
fn emotional_reaction(lower: &str) -> bool {
    let words: Vec<_> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    if words.is_empty() || words.len() > 12 {
        return false;
    }
    let exclamations = [
        "жесть", "треш", "трэш", "ужас", "кошмар", "капец", "дичь", "пипец", "пиздец", "пиздос",
        "офигеть", "охуеть", "обалдеть", "заебись", "охуенно", "круто", "блин", "бля", "блять",
        "блядь",
    ];
    let fillers = [
        "да", "ну", "это", "же", "вот", "просто", "вообще", "уж", "конечно", "полный", "реально",
        "прям", "блин", "прямо", "ирис",
    ];
    if words
        .iter()
        .all(|w| fillers.contains(w) || exclamations.contains(w))
    {
        return words.iter().any(|w| exclamations.contains(w));
    }
    // An exclamatory determiner introduces an assessment even when the speaker
    // goes on to name the situation. A new clause can still ask a real question.
    let mut rest = words.iter().copied().skip_while(|w| fillers.contains(w));
    if !matches!(rest.next(), Some("какой" | "какая" | "какое" | "какие")) {
        return false;
    }
    let mut rest = rest.skip_while(|w| *w == "то" || fillers.contains(w));
    let new_clause = [
        "а", "но", "кто", "что", "че", "почему", "зачем", "где", "когда", "сколько", "расскажи",
        "можешь", "покажи", "уточни", "объясни",
    ];
    rest.next().is_some_and(|w| exclamations.contains(&w))
        && !lower.contains('?')
        && !rest
            .enumerate()
            .any(|(i, w)| new_clause.contains(&w) || (i == 0 && w == "как"))
}

pub fn infer_pacing(user_text: &str) -> (&'static str, &'static str) {
    let trimmed = user_text.trim();
    let lower = trimmed.to_lowercase().replace('ё', "е");
    let stripped = lower.trim_matches(|c: char| " ,.!?".contains(c));
    let words: Vec<&str> = stripped.split_whitespace().collect();

    if ["одним словом", "только одно слово", "одним словом ответь"]
        .iter()
        .any(|p| lower.contains(p))
    {
        return ("constrained", "");
    }
    if matches!(stripped, "ирис" | "айрис" | "ириска" | "люрис") {
        return ("micro", "address");
    }
    if [
        "подробн", "детальн", "развернут", "разбор", "по шагам", "пошагово",
        "проанализируй", "сравни варианты", "исследуй",
    ]
    .iter()
    .any(|p| lower.contains(p))
    {
        return ("deep", "");
    }
    if ["прожарь", "подъеби", "подколи", "стебани", "пошути", "шуткани", "анекдот", "шутку"]
        .iter()
        .any(|p| lower.contains(p))
    {
        return ("banter", "");
    }
    if ["привет", "приветик", "здравствуй", "здорово", "доброе утро", "добрый день", "добрый вечер", "hi", "hello"]
        .iter()
        .any(|g| stripped == *g || stripped.starts_with(&format!("{g} ")))
        && words.len() <= 4
    {
        return ("micro", "greeting");
    }
    if emotional_reaction(&lower) {
        return ("micro", "reaction");
    }
    if words.len() <= 6
        && matches!(
            stripped,
            "пока" | "давай" | "ок" | "окей" | "ладно" | "ясно" | "понятно" | "ага" | "угу" | "неа" | "точно" | "спасибо" | "благодарю" | "смешно" | "лол" | "мда" | "жесть" | "как дела" | "как ты" | "ты как" | "че как"
        )
    {
        return ("micro", "");
    }
    if trimmed.contains('?') {
        return ("focused", "");
    }
    ("conversational", "")
}

pub fn pacing_prompt(mode: &str, turn_kind: &str, live: bool) -> String {
    let rules = match mode {
        "constrained" => "Соблюдай формат текущей задачи.",
        "micro" => "Дай одну естественную короткую реплику, обычно одно предложение и до 12 слов. Хватит простого согласия, точной реакции или одного панча по ходу разговора.",
        "banter" => "Пользователь просит шутку или прожарку: дай сетап и панч либо один острый ответ, обычно 1-3 предложения. Не объясняй шутку, не объявляй режим и не добавляй совет после панча.",
        "focused" => "Сразу ответь по смыслу. Для одного факта хватит фразы. Для объяснения обычно 2-5 предложений. Длину и точность подбирай по задаче.",
        "deep" => "Пользователь явно просит подробный разбор: дай нужную глубину и структуру, но без повторов и ритуального вступления.",
        _ => "В обычной болтовне обычно 1-3 фразы. Зацепись за одну живую деталь и развей её, если есть что добавить.",
    };
    let mut out = format!("Ритм Iris (скрыто):\n- режим: {mode}. {rules}\n- Обходись без цепочки «реакция + шутка + объяснение + вопрос».");
    if turn_kind == "reaction" {
        out.push_str("\nЧеловек реагирует на сказанное. Коротко отзовись на саму эмоцию своей мыслью. Не пересказывай прошлый ответ, не повторяй его другими словами и не вытягивай продолжение вопросом.");
    } else if matches!(mode, "conversational" | "focused") {
        out.push_str("\nСначала пойми, что изменилось в последней реплике. На впечатление или личную историю откликнись по смыслу. Без просьбы о повторе не пересказывай прошлый ответ, даже в другой формулировке. Если человек уточнил, что говорил не тебе, оставь ту тему.");
    }
    if live {
        out.push_str(" Это расшифровка речи: у тебя текст, не исходная мелодия или ритм аудио.");
    }
    if turn_kind == "greeting" {
        out.push_str("\nЭто приветствие, не жалоба: поздоровайся живо и коротко.");
    } else if turn_kind == "address" {
        out.push_str("\nЭто обращение к Iris. Коротко отзовись.");
    }
    out
}

pub fn is_minimal_greeting(user_text: &str) -> bool {
    let (mode, kind) = infer_pacing(user_text);
    mode == "micro" && matches!(kind, "greeting" | "address")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_reactions_address_the_emotion_while_questions_keep_their_task() {
        for text in [
            "Пиздец",
            "Ну это же полный трэш!",
            "Какая-то дичь тут творится",
        ] {
            let (mode, kind) = infer_pacing(text);
            assert_eq!((mode, kind), ("micro", "reaction"), "{text}");
            assert!(pacing_prompt(mode, kind, true).contains("Не пересказывай"));
        }
        assert_eq!(infer_pacing("Бля, почему это произошло?"), ("focused", ""));
        assert_eq!(infer_pacing("пиздец расскажи подробнее"), ("deep", ""));
        assert_ne!(infer_pacing("ну что за жесть там была").1, "reaction");
        assert_ne!(infer_pacing("Поищи песню «Жесть»").1, "reaction");
    }

    #[test]
    fn street_register_adapts_to_the_conversation_without_overriding_boundaries() {
        let recent = ["Ясно", "И что дальше?", "Вот это поворот"].map(String::from);
        let rule = |style, mode, kind, text, humor, history: &[String]| {
            dialogue_style_prompt(style, mode, kind, text, humor, history)
                .contains("в этой реплике")
        };
        assert!(rule(
            "street",
            "conversational",
            "",
            "Вот и приехали",
            "normal",
            &recent
        ));
        assert!(rule(
            "street",
            "micro",
            "reaction",
            "Ну пиздец",
            "normal",
            &[]
        ));
        let strong = ["Охуеть!", "И что дальше?", "Вот это поворот"].map(String::from);
        assert!(!rule(
            "street",
            "conversational",
            "",
            "Ага",
            "normal",
            &strong
        ));
        for style in ["clean", "restrained"] {
            assert!(!rule(style, "conversational", "", "Бля", "normal", &recent));
        }
        for (mode, kind, humor) in [
            ("micro", "greeting", "normal"),
            ("focused", "", "normal"),
            ("constrained", "", "playful"),
            ("micro", "reaction", "avoid"),
            ("conversational", "", "restrained"),
        ] {
            assert!(!rule("street", mode, kind, "Бля", humor, &recent));
        }
        let variety = speech_variety_prompt(&["Бля".into(), "Блядь".into()], &[]);
        assert!(!variety.contains("крепкий мат"));
    }

    #[test]
    fn pacing_and_word_feedback() {
        assert_eq!(infer_pacing("Привет!"), ("micro", "greeting"));
        assert_eq!(infer_pacing("Прожарь меня"), ("banter", ""));
        assert_eq!(infer_pacing("Сделай подробный разбор"), ("deep", ""));
        assert_eq!(infer_pacing("Ответь одним словом"), ("constrained", ""));
        assert_eq!(
            speech_word_feedback("говори слово блять поменьше"),
            Some((vec!["бля".to_owned()], false))
        );
        assert_eq!(
            speech_word_feedback("верни ограничение на слово бля"),
            Some((vec!["бля".to_owned()], true))
        );
        assert!(speech_word_feedback("«говори слово блять поменьше»").is_none());
    }
}
