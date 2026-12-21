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
    serde_json::from_str::<DockSettings>(&raw)
        .unwrap_or_default()
        .sanitized()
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::types::{
        DEFAULT_BORDER_WIDTH, DEFAULT_PANEL_HEIGHT, DEFAULT_PANEL_WIDTH, DEFAULT_WINDOW_OPACITY,
        MAX_BORDER_WIDTH, MIN_WINDOW_OPACITY, PANEL_MIN_WIDTH,
    };

    #[test]
    fn legacy_settings_json_migrates_with_defaults() {
        let legacy = r#"{
            "theme": "light",
            "globalHotkey": "Ctrl+Alt+D",
            "notificationsEnabled": false,
            "autostartEnabled": true,
            "autoCollapseAfterJump": false,
            "pinnedExpanded": true,
            "alwaysOnTop": false,
            "windowMode": "capsule"
        }"#;
        let parsed = serde_json::from_str::<DockSettings>(legacy)
            .expect("legacy settings should parse")
            .sanitized();
        assert_eq!(parsed.theme, "light");
        assert_eq!(parsed.global_hotkey, "Ctrl+Alt+D");
        assert!(parsed.pinned_expanded);
        assert_eq!(parsed.window_mode, "capsule");
        assert!(!parsed.show_subagents);
        assert!((parsed.window_opacity - DEFAULT_WINDOW_OPACITY).abs() < 1e-6);
        assert!((parsed.border_width - DEFAULT_BORDER_WIDTH).abs() < 1e-6);
        assert!((parsed.panel_width - DEFAULT_PANEL_WIDTH).abs() < 1e-6);
        assert!((parsed.panel_height - DEFAULT_PANEL_HEIGHT).abs() < 1e-6);
        assert_eq!(parsed.window_x, None);
        assert_eq!(parsed.window_y, None);
    }

    #[test]
    fn sanitizes_out_of_range_geometry_and_opacity() {
        let mut s = DockSettings::default();
        s.window_opacity = 0.05;
        s.border_width = 20.0;
        s.panel_width = 120.0;
        s.panel_height = 5000.0;
        s.window_x = Some(-32000);
        s.window_y = Some(-32000);
        let cleaned = s.sanitized();
        assert!((cleaned.window_opacity - MIN_WINDOW_OPACITY).abs() < 1e-6);
        assert!((cleaned.border_width - MAX_BORDER_WIDTH).abs() < 1e-6);
        assert!((cleaned.panel_width - PANEL_MIN_WIDTH).abs() < 1e-6);
        assert!((cleaned.panel_height - 1200.0).abs() < 1e-6);
        assert_eq!(cleaned.window_x, None);
        assert_eq!(cleaned.window_y, None);
    }
}
