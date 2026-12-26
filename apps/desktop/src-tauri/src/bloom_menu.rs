#[path = "../../../bloom_menu.rs"]
mod storage;
use storage::Menu;

#[tauri::command]
pub fn get_bloom_menu() -> Result<Menu, String> {
    Menu::load()
}

#[tauri::command]
pub fn save_bloom_menu(menu: Menu) -> Result<(), String> {
    static WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    menu.validate()?;
    let _guard = WRITE.lock().map_err(|_| "Ошибка сохранения меню")?;
    let file = storage::path()?;
    let tmp = file.with_extension("tmp");
    let bytes = serde_json::to_vec_pretty(&menu).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(file.parent().unwrap())
        .and_then(|_| std::fs::write(&tmp, bytes))
        .and_then(|_| std::fs::rename(tmp, file))
        .map_err(|e| e.to_string())
}
