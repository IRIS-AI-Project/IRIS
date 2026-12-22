use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, io::Write, path::Path};

fn defaults(stt: bool) -> Value {
    if stt {
        json!({"Iris":["iris"],"Ирис":["ирис","айрис"],"NeuroAsist":["neuroasist","нейроасист","нейро ассист"],"GigaAM":["gigaam","гигаам","гига ам","гига эм","гигаэм"],"DeepSeek":["deepseek","дипсик","дип сик"],"ComfyUI":["comfyui","комфиуай","комфи юай","комфи ю ай"],"GitHub":["github","гитхаб","гит хаб"]})
    } else {
        json!({"NeuroAsist":"Нейро Асист","OpenAI":"Оупен Эй Ай","GitHub":"Гитхаб","YouTube":"Ютуб","Discord":"Дискорд","как-то":"к+ак-то","всё-таки":"вс+ё-т+аки","кто-нибудь":"кт+о-ниб+удь","по-прежнему":"по-пр+ежнему"})
    }
}

fn key(stt: bool) -> &'static str {
    if stt { "terms" } else { "pronunciations" }
}
fn path(root: &Path, stt: bool) -> std::path::PathBuf {
    root.join(if stt {
        "stt-terms.json"
    } else {
        "tts-pronunciations.json"
    })
}
fn clean(value: &Value, stt: bool) -> Result<Value> {
    let entries = value
        .get(key(stt))
        .unwrap_or(value)
        .as_object()
        .context("Dictionary must be an object")?;
    ensure!(entries.len() <= 4096, "Dictionary is too large");
    let mut result = serde_json::Map::new();
    let mut owners = BTreeMap::<String, String>::new();
    for (name, value) in entries {
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        ensure!(name.chars().count() <= 256, "Dictionary entry is too long");
        if stt {
            let aliases = value.as_array().context("STT aliases must be a list")?;
            ensure!(aliases.len() <= 256, "Too many STT aliases");
            let mut cleaned = Vec::<String>::new();
            for alias in aliases {
                let alias = alias
                    .as_str()
                    .context("STT alias must be a string")?
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                if alias.is_empty() {
                    continue;
                }
                ensure!(alias.chars().count() <= 256, "STT alias is too long");
                let folded = alias.to_lowercase();
                if let Some(owner) = owners.get(&folded) {
                    ensure!(owner == name, "STT alias belongs to multiple terms");
                    continue;
                }
                owners.insert(folded, name.into());
                cleaned.push(alias);
            }
            if !cleaned.is_empty() {
                result.insert(name.into(), json!(cleaned));
            }
        } else {
            let target = value
                .as_str()
                .context("Pronunciation must be a string")?
                .trim();
            ensure!(target.chars().count() <= 1024, "Pronunciation is too long");
            if !target.is_empty() {
                result.insert(name.into(), json!(target));
            }
        }
    }
    Ok(Value::Object(result))
}
fn response(cleaned: Value, stt: bool) -> Value {
    if stt {
        return json!({"terms":cleaned});
    }
    let mut merged = defaults(false);
    for (name, value) in cleaned.as_object().unwrap() {
        merged
            .as_object_mut()
            .unwrap()
            .retain(|k, _| k.to_lowercase() != name.to_lowercase());
        merged[name] = value.clone();
    }
    json!({"pronunciations":merged})
}
pub fn read(root: &Path, stt: bool) -> Result<Value> {
    read_file(&path(root, stt), stt)
}
pub(crate) fn read_file(file: &Path, stt: bool) -> Result<Value> {
    let raw = match fs::File::open(file) {
        Ok(file) => {
            use std::io::Read;
            let mut raw = Vec::new();
            file.take(1024 * 1024 + 1).read_to_end(&mut raw)?;
            ensure!(raw.len() <= 1024 * 1024, "Dictionary is too large");
            serde_json::from_slice::<Value>(&raw)?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(response(defaults(stt), stt));
        }
        Err(e) => return Err(e.into()),
    };
    Ok(response(clean(&raw, stt)?, stt))
}
pub fn write(root: &Path, stt: bool, body: Value) -> Result<Value> {
    let cleaned = clean(&body, stt)?;
    let document = if stt {
        cleaned.clone()
    } else {
        json!({"pronunciations":cleaned})
    };
    let raw = serde_json::to_vec_pretty(&document)?;
    ensure!(raw.len() <= 1024 * 1024, "Dictionary is too large");
    fs::create_dir_all(root)?;
    let mut file = tempfile::NamedTempFile::new_in(root)?;
    file.write_all(&raw)?;
    file.as_file().sync_all()?;
    file.persist(path(root, stt))?;
    Ok(response(cleaned, stt))
}

pub(crate) fn fallback(stt: bool) -> Value {
    response(defaults(stt), stt)
}

pub(crate) fn for_voice(root: &Path, stt: bool) -> Value {
    let variable = if stt {
        "VOICE_STT_TERMS_PATH"
    } else {
        "VOICE_TTS_PRONUNCIATION_DICTIONARY_PATH"
    };
    let result = match std::env::var_os(variable) {
        Some(file) => read_file(Path::new(&file), stt),
        None => read(root, stt),
    };
    result.unwrap_or_else(|_| fallback(stt))
}

fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

// Match at word boundaries, prefer the longest alias, and never reprocess replacements.
pub(crate) fn correct_stt(text: &str, dictionary: &Value) -> String {
    let Some(entries) = dictionary["terms"].as_object() else {
        return text.into();
    };
    let mut aliases = Vec::new();
    for (target, values) in entries {
        if let Some(values) = values.as_array() {
            for alias in values.iter().filter_map(Value::as_str) {
                let parts: Vec<String> = alias.split_whitespace().map(str::to_lowercase).collect();
                if !parts.is_empty() {
                    aliases.push((parts, target.as_str()));
                }
            }
        }
    }
    aliases.sort_by_key(|(parts, _)| {
        std::cmp::Reverse(parts.iter().map(|p| p.chars().count()).sum::<usize>() + parts.len())
    });
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let mut matched = None;
        if i == 0 || !word(chars[i - 1]) {
            for (parts, target) in &aliases {
                let mut end = i;
                let mut valid = true;
                for (n, part) in parts.iter().enumerate() {
                    if n > 0 {
                        let start = end;
                        while end < chars.len() && chars[end].is_whitespace() {
                            end += 1;
                        }
                        if end == start {
                            valid = false;
                            break;
                        }
                    }
                    let mut candidate = String::new();
                    while end < chars.len() && candidate.len() < part.len() {
                        candidate.extend(chars[end].to_lowercase());
                        end += 1;
                    }
                    if candidate != *part {
                        valid = false;
                        break;
                    }
                }
                if valid && (end == chars.len() || !word(chars[end])) {
                    matched = Some((end, *target));
                    break;
                }
            }
        }
        if let Some((end, target)) = matched {
            out.push_str(target);
            i = end;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_files_and_atomic_updates() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(path(dir.path(), true), br#"{"Iris":["iris"]}"#).unwrap();
        assert_eq!(read(dir.path(), true).unwrap()["terms"]["Iris"][0], "iris");
        let update = json!({"terms":{"Iris":["iris"],"Other":["IRIS"]}});
        assert!(write(dir.path(), true, update).is_err());
        assert_eq!(read(dir.path(), true).unwrap()["terms"]["Iris"][0], "iris");
        write(
            dir.path(),
            false,
            json!({"pronunciations":{"openai":"custom"}}),
        )
        .unwrap();
        let result = read(dir.path(), false).unwrap();
        assert_eq!(result["pronunciations"]["openai"], "custom");
        assert!(result["pronunciations"].get("OpenAI").is_none());
    }

    #[test]
    fn stt_matches_whole_words_and_longest_alias_once() {
        let terms =
            json!({"terms":{"Iris":["ирис"],"NeuroAsist":["нейро ассист"],"Other":["нейро"]}});
        assert_eq!(
            correct_stt("ИРИС, нейро   ассист! микроирис", &terms),
            "Iris, NeuroAsist! микроирис"
        );
    }
}
