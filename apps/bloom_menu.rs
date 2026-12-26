//! Shared storage contract. Iris is the only writer. Tiny reads once per invocation.
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    path::PathBuf,
    sync::LazyLock,
};

pub static ACTIONS: LazyLock<BTreeMap<String, String>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("web/src/settings/bloom-menu/actions.json")).unwrap()
});

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Custom {
    pub id: String,
    pub name: String,
    pub instruction: String,
    pub icon: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Menu {
    pub version: u8,
    pub instant: bool,
    // Each direction has one shared assignment or two (normal, selection).
    // First ID is the primary action, followed by optional fan items.
    pub sectors: [Vec<Vec<String>>; 6],
    pub custom: Vec<Custom>,
}
impl Default for Menu {
    fn default() -> Self {
        serde_json::from_str(include_str!("web/src/settings/bloom-menu/defaults.json")).unwrap()
    }
}
pub fn path() -> Result<PathBuf, String> {
    Ok(
        PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("Недоступна папка настроек Iris")?)
            .join("IrisTiny")
            .join("bloom-menu.json"),
    )
}
impl Menu {
    pub fn validate(&self) -> Result<(), String> {
        if self.version != 1 || self.custom.len() > 128 {
            return Err("Неподдерживаемая версия меню или больше 128 команд".into());
        }
        let mut ids = HashSet::new();
        let mut names: HashSet<_> = ACTIONS.values().map(|n| n.to_lowercase()).collect();
        for c in &self.custom {
            if !c.id.starts_with("custom:")
                || c.id.len() > 80
                || !ids.insert(&c.id)
                || c.name.trim().is_empty()
                || c.name.chars().count() > 24
                || c.name.chars().any(char::is_control)
                || !names.insert(c.name.trim().to_lowercase())
                || c.icon >= 6
                || c.instruction.trim().is_empty()
                || c.instruction.encode_utf16().count() > 12000
            {
                return Err("Проверьте название, значок и инструкцию своей команды.".into());
            }
        }
        for sector in &self.sectors {
            if !(1..=2).contains(&sector.len()) {
                return Err("Неверное число вариантов сектора".into());
            }
            for row in sector {
                if row.is_empty() || row.len() > 5 {
                    return Err("В секторе нужно основное действие и до четырёх вариантов.".into());
                }
                for (i, key) in row.iter().enumerate() {
                    let linked = matches!(key.as_str(), "fix" | "voice");
                    if row[..i].contains(key)
                        || (!ACTIONS.contains_key(key) && !ids.contains(key))
                        || linked && (i != 0 || row.len() > 4)
                    {
                        return Err(format!("Недопустимое назначение команды {key}"));
                    }
                }
            }
        }
        Ok(())
    }
    fn recover_assignments(&mut self) {
        let defaults = Self::default();
        for (i, sector) in self.sectors.iter_mut().enumerate() {
            for (j, row) in sector.iter_mut().enumerate() {
                let known = |id: &String| {
                    ACTIONS.contains_key(id) || self.custom.iter().any(|c| c.id == *id)
                };
                if row.first().is_some_and(|id| !known(id)) {
                    let default = defaults.sectors[i]
                        .get(j)
                        .unwrap_or(&defaults.sectors[i][0]);
                    let primary = &default[0];
                    row.retain(|id| id != primary && known(id));
                    row.insert(0, primary.clone());
                    if matches!(primary.as_str(), "voice" | "fix") {
                        row.truncate(4);
                    }
                } else {
                    row.retain(known);
                }
            }
        }
    }
    pub fn load() -> Result<Self, String> {
        let path = path()?;
        match std::fs::read(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.to_string()),
            Ok(data) => {
                let mut menu: Self = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
                menu.recover_assignments();
                menu.validate()?;
                Ok(menu)
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserve_other_sectors_when_command_is_missing() {
        let mut menu = Menu::default();
        menu.sectors[2][1] = vec![
            "custom:missing".into(),
            "reply".into(),
            "summary".into(),
            "removed".into(),
        ];
        menu.sectors[0][0] = vec!["formal".into()];
        menu.recover_assignments();
        menu.validate().unwrap();
        assert_eq!(menu.sectors[2][1], ["summary", "reply"]);
        assert_eq!(menu.sectors[0][0], ["formal"]);
    }
    #[test]
    fn layout_contract() {
        let mut m = Menu::default();
        m.validate().unwrap();
        m.sectors[5][0].push("reply".into());
        assert!(m.validate().is_err());
        m.sectors[5][0].pop();
        m.sectors[0][0][2] = "custom:a".into();
        assert!(m.validate().is_err());
        m.custom.push(Custom {
            id: "custom:a".into(),
            icon: 0,
            name: "Конспект".into(),
            instruction: "Сократи".into(),
        });
        m.validate().unwrap();
        m.sectors[0][0][3] = "custom:a".into();
        assert!(m.validate().is_err());
    }
}
