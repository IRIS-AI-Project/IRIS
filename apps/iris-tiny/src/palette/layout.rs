use super::*;
use crate::bloom_menu::{ACTIONS, Menu};

#[derive(Clone, Debug)]
pub(super) struct Item(pub String, pub u32, pub u32);
pub(super) type Ring = [(Item, Vec<Item>); 6];

fn builtin(key: &str) -> Option<u32> {
    use quick::*;
    Some(match key {
        "translate" => TRANSLATE,
        "ru" => TO_RU,
        "en" => TO_EN,
        "casual" => CASUAL,
        "language" => LANGUAGE,
        "fix" => FIRST,
        "spelling" => SPELLING,
        "grammar" => GRAMMAR,
        "layout" => LAYOUT,
        "clean" => CLEAN,
        "rewrite" => NATURAL,
        "shorten" => SHORTEN,
        "simplify" => SIMPLIFY,
        "formal" => FORMAL,
        "friendly" => FRIENDLY,
        "summary" => SUMMARY,
        "reply" => REPLY,
        "explain" => EXPLAIN,
        "bullets" => BULLETS,
        "tasks" => TASKS,
        "example" => EXAMPLE,
        "steps" => STEPS,
        "review" => REVIEW,
        "brief" => BRIEF,
        "reply_friendly" => REPLY_FRIENDLY,
        "polite" => POLITE,
        "decline" => DECLINE,
        "iris" => panel::OPEN_IRIS,
        "voice" => VOICE,
        "programs" => PROGRAMS,
        "editor" => panel::EDITOR,
        "files" => panel::FILES,
        "clock" => CLOCK,
        "calendar" => CALENDAR,
        "memory" => MEMORY,
        "greet" => GREET,
        "bud" => BUD,
        "rest" => LIE,
        "stand" => STAND,
        _ => return None,
    })
}

pub(super) fn title(cmd: u32) -> String {
    ACTIONS
        .iter()
        .find_map(|(k, v)| (builtin(k) == Some(cmd)).then(|| v.clone()))
        .unwrap_or_else(|| "Введите текст".into())
}

pub(super) fn resolve(menu: &Menu, selected: Option<bool>, voice: Option<VoiceState>) -> Ring {
    let item = |id: &String| {
        if let Some(cmd) = builtin(id) {
            return Item(ACTIONS[id].clone(), cmd, cmd);
        }
        let (index, custom) = menu
            .custom
            .iter()
            .enumerate()
            .find(|(_, c)| &c.id == id)
            .expect("validated menu");
        let symbol = [
            quick::REPLY,
            quick::NATURAL,
            quick::SPELLING,
            quick::BULLETS,
            quick::TRANSLATE,
            quick::REVIEW,
        ][custom.icon];
        Item(custom.name.clone(), quick::CUSTOM + index as u32, symbol)
    };
    std::array::from_fn(|i| {
        let variants = &menu.sectors[i];
        if variants.len() == 2 && selected.is_none() {
            return (Item("…".into(), 0, 0), vec![]);
        }
        let row = variants
            .get(usize::from(selected == Some(true)))
            .unwrap_or(&variants[0]);
        let mut main = item(&row[0]);
        let mut children = Vec::new();
        if main.1 == VOICE {
            main.0 = match voice {
                Some(VoiceState { active: true, .. }) => "Завершить",
                Some(VoiceState { active: false, .. }) => "Начать разговор",
                None => "Нет связи",
            }
            .into();
            if voice.is_some_and(|v| v.mic_off) {
                main.2 = MUTE;
            }
            if voice.is_some_and(|v| v.active) {
                // Both buttons share a single fan position, even on a customised sector.
                children.push(Item(String::new(), MUTE, MIC_ON));
            }
        } else if main.1 == quick::FIRST {
            children.push(Item(
                if menu.instant {
                    "Предпросмотр"
                } else {
                    "Заменить сразу"
                }
                .into(),
                quick::OTHER_FIX,
                quick::REVIEW,
            ));
        }
        children.extend(row[1..].iter().map(item));
        (main, children)
    })
}
pub(super) fn draw_icon(c: &mut PixmapMut, cmd: u32, tr: Transform, color: u32, opacity: f32) {
    use quick::*;
    if let Some(i) = [TRANSLATE, NATURAL, SUMMARY, EXPLAIN, REPLY, FIRST]
        .iter()
        .position(|v| *v == cmd)
    {
        icon(c, i, tr, color, opacity)
    } else {
        child_icon(c, cmd, tr, color, opacity)
    }
}

#[test]
fn catalog_and_context() {
    for id in ACTIONS.keys() {
        assert!(builtin(id).is_some(), "{id}");
    }
    let m = Menu::default();
    let ring = resolve(&m, Some(false), Some(VoiceState::default()));
    assert_eq!(ring[1].0.1, panel::EDITOR);
    assert_eq!(ring[2].0.1, PROGRAMS);
    assert_eq!(ring[3].1.len(), 0);
    let ring = resolve(
        &m,
        Some(true),
        Some(VoiceState {
            active: true,
            mic_off: true,
            sound_off: false,
        }),
    );
    assert_eq!(ring[2].0.1, quick::SUMMARY);
    assert_eq!(ring[3].1[0].1, MUTE);
    assert_eq!(ring[3].0.2, MUTE);
    assert_eq!(ring[3].1[0].2, MIC_ON);
    assert_eq!(ring[5].1[0].1, quick::OTHER_FIX);
    assert_eq!(resolve(&m, None, None)[1].0.1, 0);
}
