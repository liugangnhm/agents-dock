use std::fs;
use std::path::PathBuf;

use crate::core::types::DockSettings;

pub fn dock_home_dir() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".agents-dock")
}

pub fn settings_path() -> PathBuf {
    dock_home_dir().join("settings.json")
}

pub fn load_settings() -> DockSettings {
    let path = settings_path();
    let Ok(raw) = fs::read_to_string(&path) else {
        return DockSettings::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

pub fn save_settings(settings: &DockSettings) -> Result<(), String> {
    let path = settings_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create settings dir failed: {e}"))?;
    }
    let tmp = path.with_extension("json.tmp");
    let body =
        serde_json::to_string_pretty(settings).map_err(|e| format!("serialize settings: {e}"))?;
    fs::write(&tmp, body).map_err(|e| format!("write temp settings: {e}"))?;
    fs::rename(&tmp, &path).map_err(|e| format!("rename temp settings: {e}"))?;
    Ok(())
}
