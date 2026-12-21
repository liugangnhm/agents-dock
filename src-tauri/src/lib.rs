mod adapters;
mod bridge_server;
mod core;
mod win32;

use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tauri::image::Image;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, State, WebviewWindow, WindowEvent,
};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt as AutostartExt};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
use tokio::sync::Notify;

use crate::adapters::now_ms;
use crate::bridge_server::BridgeHub;
use crate::core::hub::{render_tray_rgba, spawn_background_watchers, StateHub};
use crate::core::settings::save_settings;
use crate::core::types::{
    AgentKind, DockSettings, DockSnapshot, JumpOutcome, SessionState, DEFAULT_PANEL_HEIGHT,
    DEFAULT_PANEL_WIDTH, PANEL_MAX_HEIGHT, PANEL_MAX_WIDTH, PANEL_MIN_HEIGHT, PANEL_MIN_WIDTH,
};

const CAPSULE_W: f64 = 276.0;
const CAPSULE_H: f64 = 44.0;
const CAPSULE_MIN_W: f64 = 210.0;
const CAPSULE_MIN_H: f64 = 42.0;
const GEOM_SUPPRESS_MS: i64 = 280;
const GEOM_DEBOUNCE_MS: i64 = 320;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MonitorRect {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    scale_milli: i32,
}

#[derive(Debug, Clone)]
struct GeomState {
    mode: String,
    panel_width: f64,
    panel_height: f64,
    window_x: Option<i32>,
    window_y: Option<i32>,
    suppress_until_ms: i64,
    dirty: bool,
    last_event_ms: i64,
}

impl GeomState {
    fn from_settings(s: &DockSettings) -> Self {
        Self {
            mode: s.window_mode.clone(),
            panel_width: s.panel_width,
            panel_height: s.panel_height,
            window_x: s.window_x,
            window_y: s.window_y,
            suppress_until_ms: 0,
            dirty: false,
            last_event_ms: 0,
        }
    }
}

struct AppState {
    hub: Arc<StateHub>,
    geom: Arc<Mutex<GeomState>>,
}

fn is_valid_window_pos(x: i32, y: i32) -> bool {
    x > -10_000 && y > -10_000 && x < 50_000 && y < 50_000
}

fn collect_monitors(win: &WebviewWindow) -> Vec<MonitorRect> {
    let mut rects = Vec::new();
    let primary_pos = win.primary_monitor().ok().flatten().map(|m| *m.position());
    if let Ok(list) = win.available_monitors() {
        for m in list {
            let p = m.position();
            let s = m.size();
            let r = MonitorRect {
                x: p.x,
                y: p.y,
                width: s.width as i32,
                height: s.height as i32,
                scale_milli: (m.scale_factor() * 1000.0).round() as i32,
            };
            if primary_pos == Some(*p) {
                rects.insert(0, r);
            } else {
                rects.push(r);
            }
        }
    }
    if rects.is_empty() {
        if let Ok(Some(m)) = win.primary_monitor() {
            let p = m.position();
            let s = m.size();
            rects.push(MonitorRect {
                x: p.x,
                y: p.y,
                width: s.width as i32,
                height: s.height as i32,
                scale_milli: (m.scale_factor() * 1000.0).round() as i32,
            });
        }
    }
    rects
}

fn clamp_position_to_monitors(
    pos: (i32, i32),
    logical_size: (f64, f64),
    fallback_scale: f64,
    monitors: &[MonitorRect],
) -> (i32, i32) {
    if monitors.is_empty() {
        return pos;
    }

    let est_w = (logical_size.0 * fallback_scale).round() as i32;
    let est_h = (logical_size.1 * fallback_scale).round() as i32;
    let (px, py) = pos;

    // Pick monitor with largest intersection area; if none intersects (e.g. unplugged monitor),
    // pick the monitor whose center is closest to the saved point.
    let mut best = monitors[0];
    let mut best_area: i64 = -1;
    let mut best_dist: i64 = i64::MAX;

    for &m in monitors {
        let ix1 = px.max(m.x);
        let iy1 = py.max(m.y);
        let ix2 = (px + est_w).min(m.x + m.width);
        let iy2 = (py + est_h).min(m.y + m.height);
        let area = if ix2 > ix1 && iy2 > iy1 {
            (ix2 - ix1) as i64 * (iy2 - iy1) as i64
        } else {
            0
        };
        if area > best_area {
            best_area = area;
            best = m;
        }
        if best_area == 0 {
            let cx = m.x + m.width / 2;
            let cy = m.y + m.height / 2;
            let dx = (px + est_w / 2 - cx) as i64;
            let dy = (py + est_h / 2 - cy) as i64;
            let dist = dx * dx + dy * dy;
            if dist < best_dist {
                best_dist = dist;
                best = m;
            }
        }
    }

    let scale = (best.scale_milli as f64 / 1000.0).max(0.5);
    let w_px = (logical_size.0 * scale).round() as i32;
    let h_px = (logical_size.1 * scale).round() as i32;

    let min_x = best.x;
    let max_x = (best.x + best.width - w_px).max(min_x);
    let min_y = best.y;
    let max_y = (best.y + best.height - h_px).max(min_y);

    (px.clamp(min_x, max_x), py.clamp(min_y, max_y))
}

fn default_top_right_position(
    logical_size: (f64, f64),
    fallback_scale: f64,
    monitors: &[MonitorRect],
) -> Option<(i32, i32)> {
    let m = monitors.first()?;
    let scale = if m.scale_milli > 0 {
        m.scale_milli as f64 / 1000.0
    } else {
        fallback_scale
    };
    let w_px = (logical_size.0 * scale).round() as i32;
    let x = (m.x + m.width - w_px - 24).max(m.x + 8);
    let y = m.y + 24;
    Some((x, y))
}

fn target_logical_size(mode: &str, panel_w: f64, panel_h: f64) -> (f64, f64) {
    if mode == "capsule" {
        (CAPSULE_W, CAPSULE_H)
    } else {
        (
            panel_w.clamp(PANEL_MIN_WIDTH, PANEL_MAX_WIDTH).round(),
            panel_h.clamp(PANEL_MIN_HEIGHT, PANEL_MAX_HEIGHT).round(),
        )
    }
}

/// Capture live visible position (and panel size when in panel mode) into GeomState.
fn snapshot_live_geometry(win: &WebviewWindow, geom: &Mutex<GeomState>) {
    if !win.is_visible().unwrap_or(false) || win.is_minimized().unwrap_or(false) {
        return;
    }
    let scale = win.scale_factor().unwrap_or(1.0);
    let pos = win.outer_position().ok();
    let size = win.inner_size().ok();

    if let Ok(mut g) = geom.lock() {
        if let Some(p) = pos {
            if is_valid_window_pos(p.x, p.y) {
                g.window_x = Some(p.x);
                g.window_y = Some(p.y);
            }
        }
        if g.mode == "panel" {
            if let Some(s) = size {
                if s.width > 0 && s.height > 0 {
                    let lw = (s.width as f64 / scale).round();
                    let lh = (s.height as f64 / scale).round();
                    if lw >= PANEL_MIN_WIDTH - 4.0 && lh >= PANEL_MIN_HEIGHT - 4.0 {
                        g.panel_width = lw.clamp(PANEL_MIN_WIDTH, PANEL_MAX_WIDTH);
                        g.panel_height = lh.clamp(PANEL_MIN_HEIGHT, PANEL_MAX_HEIGHT);
                    }
                }
            }
        }
    }
}

/// Configure resizable/min/max/size/position on the window and update GeomState.
/// When `anchor_top_right` is true (switching between capsule <-> panel), anchors the top-right
/// edge relative to the previous window width so the HUD collapses/expands smoothly in place.
fn apply_hud_geometry(
    win: &WebviewWindow,
    geom: &Mutex<GeomState>,
    target_mode: &str,
    anchor_top_right: bool,
    force_default_position: bool,
) -> Result<(String, f64, f64, Option<i32>, Option<i32>), String> {
    let (prev_mode, panel_w, panel_h, saved_x, saved_y) = {
        let mut g = geom.lock().unwrap_or_else(|e| e.into_inner());
        g.suppress_until_ms = now_ms() + GEOM_SUPPRESS_MS;
        (
            g.mode.clone(),
            g.panel_width,
            g.panel_height,
            g.window_x,
            g.window_y,
        )
    };

    let scale = win.scale_factor().unwrap_or(1.0);
    let monitors = collect_monitors(win);

    // Determine reference position & old width before resizing
    let live_visible = win.is_visible().unwrap_or(false) && !win.is_minimized().unwrap_or(false);
    let ref_pos = if live_visible {
        win.outer_position()
            .ok()
            .filter(|p| is_valid_window_pos(p.x, p.y))
            .map(|p| (p.x, p.y))
            .or_else(|| saved_x.zip(saved_y))
    } else {
        saved_x.zip(saved_y)
    };
    let old_logical = target_logical_size(&prev_mode, panel_w, panel_h);
    let old_w_px = if live_visible {
        win.outer_size()
            .ok()
            .filter(|s| s.width > 0)
            .map(|s| s.width as i32)
            .unwrap_or_else(|| (old_logical.0 * scale).round() as i32)
    } else {
        (old_logical.0 * scale).round() as i32
    };

    let (target_w, target_h) = target_logical_size(target_mode, panel_w, panel_h);

    // Apply min/max/resizable in safe order so Windows never clamps capsule height to panel min
    if target_mode == "capsule" {
        let _ = win.set_min_size(Some(LogicalSize::new(CAPSULE_MIN_W, CAPSULE_MIN_H)));
        let _ = win.set_max_size(None::<LogicalSize<f64>>);
        let _ = win.set_resizable(false);
        win.set_size(LogicalSize::new(target_w, target_h))
            .map_err(|e| format!("resize failed: {e}"))?;
    } else {
        let _ = win.set_resizable(true);
        let _ = win.set_min_size(Some(LogicalSize::new(PANEL_MIN_WIDTH, PANEL_MIN_HEIGHT)));
        let _ = win.set_max_size(Some(LogicalSize::new(PANEL_MAX_WIDTH, PANEL_MAX_HEIGHT)));
        win.set_size(LogicalSize::new(target_w, target_h))
            .map_err(|e| format!("resize failed: {e}"))?;
    }

    let final_pos = if force_default_position {
        default_top_right_position((target_w, target_h), scale, &monitors)
    } else if let Some((ox, oy)) = ref_pos {
        let candidate = if anchor_top_right && prev_mode != target_mode {
            let new_w_px = (target_w * scale).round() as i32;
            (ox + (old_w_px - new_w_px), oy)
        } else {
            (ox, oy)
        };
        Some(clamp_position_to_monitors(
            candidate,
            (target_w, target_h),
            scale,
            &monitors,
        ))
    } else {
        default_top_right_position((target_w, target_h), scale, &monitors)
    };

    if let Some((nx, ny)) = final_pos {
        let _ = win.set_position(PhysicalPosition::new(nx, ny));
    }

    {
        let mut g = geom.lock().unwrap_or_else(|e| e.into_inner());
        g.mode = target_mode.to_string();
        g.panel_width = panel_w.clamp(PANEL_MIN_WIDTH, PANEL_MAX_WIDTH).round();
        g.panel_height = panel_h.clamp(PANEL_MIN_HEIGHT, PANEL_MAX_HEIGHT).round();
        if let Some((nx, ny)) = final_pos {
            g.window_x = Some(nx);
            g.window_y = Some(ny);
        }
        g.suppress_until_ms = now_ms() + GEOM_SUPPRESS_MS;
        g.dirty = false;
    }

    Ok((
        target_mode.to_string(),
        panel_w,
        panel_h,
        final_pos.map(|p| p.0),
        final_pos.map(|p| p.1),
    ))
}

fn persist_geom_async(app: &AppHandle, hub: Arc<StateHub>, geom: Arc<Mutex<GeomState>>) {
    let snapshot = {
        let g = geom.lock().unwrap_or_else(|e| e.into_inner());
        (
            g.mode.clone(),
            g.panel_width,
            g.panel_height,
            g.window_x,
            g.window_y,
        )
    };
    let app_clone = app.clone();
    tauri::async_runtime::spawn(async move {
        let updated = hub
            .mutate_settings(true, |s| {
                s.window_mode = snapshot.0;
                s.panel_width = snapshot.1;
                s.panel_height = snapshot.2;
                s.window_x = snapshot.3;
                s.window_y = snapshot.4;
            })
            .await;
        let _ = app_clone.emit("dock:settings-changed", &updated);
    });
}

fn show_and_focus_main(app: &AppHandle, expand_panel: bool) {
    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    let state = app.state::<AppState>();
    let current_mode = state
        .geom
        .lock()
        .map(|g| g.mode.clone())
        .unwrap_or_else(|_| "panel".to_string());

    let target_mode = if expand_panel {
        "panel"
    } else {
        current_mode.as_str()
    };
    let mode_changed = current_mode != target_mode;

    let _ = apply_hud_geometry(&win, &state.geom, target_mode, mode_changed, false);
    if mode_changed {
        let _ = app.emit("dock:mode-changed", target_mode);
        persist_geom_async(app, Arc::clone(&state.hub), Arc::clone(&state.geom));
    }

    let _ = win.show();
    let _ = win.unminimize();
    let _ = win.set_focus();
}

fn hide_main_and_save(app: &AppHandle) {
    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    let state = app.state::<AppState>();
    snapshot_live_geometry(&win, &state.geom);
    persist_geom_async(app, Arc::clone(&state.hub), Arc::clone(&state.geom));
    let _ = win.hide();
}

fn toggle_main_visibility(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let visible = win.is_visible().unwrap_or(false);
        let focused = win.is_focused().unwrap_or(false);
        if visible && focused {
            hide_main_and_save(app);
        } else {
            show_and_focus_main(app, true);
        }
    }
}

fn register_hotkey(app: &AppHandle, shortcut: &str) -> Result<(), String> {
    let gs = app.global_shortcut();
    let _ = gs.unregister_all();
    let trimmed = shortcut.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    gs.on_shortcut(trimmed, |app_handle, _shortcut, event| {
        if event.state == ShortcutState::Pressed {
            toggle_main_visibility(app_handle);
        }
    })
    .map_err(|e| format!("注册全局快捷键「{trimmed}」失败：{e}"))?;
    Ok(())
}

fn spawn_geometry_persister(
    app: AppHandle,
    hub: Arc<StateHub>,
    geom: Arc<Mutex<GeomState>>,
    notify: Arc<Notify>,
) {
    tauri::async_runtime::spawn(async move {
        loop {
            notify.notified().await;
            loop {
                tokio::time::sleep(Duration::from_millis(120)).await;
                let ready = {
                    let g = geom.lock().unwrap_or_else(|e| e.into_inner());
                    if !g.dirty {
                        break;
                    }
                    now_ms() - g.last_event_ms >= GEOM_DEBOUNCE_MS
                };
                if ready {
                    let snap = {
                        let mut g = geom.lock().unwrap_or_else(|e| e.into_inner());
                        g.dirty = false;
                        (
                            g.mode.clone(),
                            g.panel_width,
                            g.panel_height,
                            g.window_x,
                            g.window_y,
                        )
                    };
                    let updated = hub
                        .mutate_settings(true, |s| {
                            s.window_mode = snap.0;
                            s.panel_width = snap.1;
                            s.panel_height = snap.2;
                            s.window_x = snap.3;
                            s.window_y = snap.4;
                        })
                        .await;
                    let _ = app.emit("dock:settings-changed", &updated);
                    break;
                }
            }
        }
    });
}

#[tauri::command]
async fn get_snapshot(state: State<'_, AppState>, app: AppHandle) -> Result<DockSnapshot, String> {
    if let Some(cached) = state.hub.get_cached_snapshot().await {
        return Ok(cached);
    }
    Ok(state.hub.refresh(&app).await)
}

#[tauri::command]
async fn refresh_now(state: State<'_, AppState>, app: AppHandle) -> Result<DockSnapshot, String> {
    Ok(state.hub.refresh(&app).await)
}

#[tauri::command]
async fn jump_to_session(
    state: State<'_, AppState>,
    app: AppHandle,
    agent: AgentKind,
    session_id: String,
) -> Result<JumpOutcome, String> {
    Ok(state.hub.jump(agent, &session_id, &app).await)
}

#[tauri::command]
fn launch_agent_app(state: State<'_, AppState>, agent: AgentKind) -> Result<(), String> {
    state.hub.launch_app(agent)
}

#[tauri::command]
async fn mark_session_read(
    state: State<'_, AppState>,
    app: AppHandle,
    uid: String,
) -> Result<DockSnapshot, String> {
    Ok(state.hub.mark_read(&uid, &app).await)
}

#[tauri::command]
async fn toggle_session_pin(
    state: State<'_, AppState>,
    app: AppHandle,
    uid: String,
) -> Result<DockSnapshot, String> {
    state.hub.toggle_session_pin(&uid, &app).await
}

#[tauri::command]
async fn set_session_tags(
    state: State<'_, AppState>,
    app: AppHandle,
    uid: String,
    tags: Vec<String>,
) -> Result<DockSnapshot, String> {
    state.hub.set_session_tags(&uid, tags, &app).await
}

#[tauri::command]
async fn delete_global_tag(
    state: State<'_, AppState>,
    app: AppHandle,
    tag: String,
) -> Result<DockSnapshot, String> {
    state.hub.delete_global_tag(&tag, &app).await
}

#[tauri::command]
async fn dismiss_alert(state: State<'_, AppState>, app: AppHandle) -> Result<DockSnapshot, String> {
    Ok(state.hub.dismiss_alert(&app).await)
}

#[tauri::command]
fn open_workspace_dir(path: String) -> Result<(), String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("该会话未记录工作区路径".to_string());
    }
    #[cfg(windows)]
    {
        Command::new("explorer.exe")
            .arg(trimmed)
            .spawn()
            .map_err(|e| format!("打开目录失败：{e}"))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        Err("仅支持 Windows".to_string())
    }
}

#[tauri::command]
fn resume_in_terminal(
    agent: AgentKind,
    session_id: String,
    workspace: String,
) -> Result<(), String> {
    match agent {
        AgentKind::Antigravity => {
            #[cfg(windows)]
            {
                let mut cmd = Command::new("cmd.exe");
                cmd.args(["/C", "start", "pwsh", "-NoExit", "-Command"]);
                let ps_cmd = if workspace.trim().is_empty() {
                    format!("agy --conversation {session_id}")
                } else {
                    format!(
                        "Set-Location '{}'; agy --conversation {session_id}",
                        workspace.replace('\'', "''")
                    )
                };
                cmd.arg(ps_cmd);
                cmd.spawn()
                    .map_err(|e| format!("启动终端续接失败：{e}"))?;
                Ok(())
            }
            #[cfg(not(windows))]
            {
                let _ = (session_id, workspace);
                Err("仅支持 Windows".to_string())
            }
        }
        _ => Err("仅 Antigravity 会话支持 agy -r 终端续接".to_string()),
    }
}

#[tauri::command]
async fn get_settings(state: State<'_, AppState>) -> Result<DockSettings, String> {
    Ok(state.hub.get_settings().await)
}

#[tauri::command]
async fn update_settings(
    state: State<'_, AppState>,
    app: AppHandle,
    mut settings: DockSettings,
) -> Result<DockSettings, String> {
    let prev = state.hub.get_settings().await;
    if prev.global_hotkey != settings.global_hotkey {
        register_hotkey(&app, &settings.global_hotkey)?;
    }
    if prev.autostart_enabled != settings.autostart_enabled {
        let mgr = app.autolaunch();
        if settings.autostart_enabled {
            let _ = mgr.enable();
        } else {
            let _ = mgr.disable();
        }
    }
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.set_always_on_top(settings.always_on_top);
    }

    // Preserve authoritative native window geometry from GeomState so UI toggles or opacity
    // slider updates never clobber concurrent drag/resize coordinates.
    if let Ok(g) = state.geom.lock() {
        settings.window_mode = g.mode.clone();
        settings.panel_width = g.panel_width;
        settings.panel_height = g.panel_height;
        settings.window_x = g.window_x;
        settings.window_y = g.window_y;
    }

    let saved = state.hub.update_settings(settings).await?;
    let _ = app.emit("dock:settings-changed", &saved);
    Ok(saved)
}

#[tauri::command]
async fn set_hud_mode(
    state: State<'_, AppState>,
    app: AppHandle,
    mode: String,
    pinned: Option<bool>,
) -> Result<DockSettings, String> {
    let target_mode = if mode == "capsule" {
        "capsule"
    } else {
        "panel"
    };

    if let Some(win) = app.get_webview_window("main") {
        snapshot_live_geometry(&win, &state.geom);
        apply_hud_geometry(&win, &state.geom, target_mode, true, false)?;
    }

    let g_snap = {
        let g = state.geom.lock().unwrap_or_else(|e| e.into_inner());
        (g.panel_width, g.panel_height, g.window_x, g.window_y)
    };

    let updated = state
        .hub
        .mutate_settings(true, |s| {
            s.window_mode = target_mode.to_string();
            if let Some(p) = pinned {
                s.pinned_expanded = p;
            }
            s.panel_width = g_snap.0;
            s.panel_height = g_snap.1;
            s.window_x = g_snap.2;
            s.window_y = g_snap.3;
        })
        .await;
    let _ = app.emit("dock:settings-changed", &updated);
    Ok(updated)
}

#[tauri::command]
async fn reset_window_geometry(
    state: State<'_, AppState>,
    app: AppHandle,
    reset_size: bool,
    reset_position: bool,
) -> Result<DockSettings, String> {
    let current_mode = {
        let mut g = state.geom.lock().unwrap_or_else(|e| e.into_inner());
        if reset_size {
            g.panel_width = DEFAULT_PANEL_WIDTH;
            g.panel_height = DEFAULT_PANEL_HEIGHT;
        }
        if reset_position {
            g.window_x = None;
            g.window_y = None;
        }
        g.mode.clone()
    };

    if let Some(win) = app.get_webview_window("main") {
        apply_hud_geometry(&win, &state.geom, &current_mode, false, reset_position)?;
    }

    let g_snap = {
        let g = state.geom.lock().unwrap_or_else(|e| e.into_inner());
        (
            g.mode.clone(),
            g.panel_width,
            g.panel_height,
            g.window_x,
            g.window_y,
        )
    };

    let updated = state
        .hub
        .mutate_settings(true, |s| {
            s.window_mode = g_snap.0;
            s.panel_width = g_snap.1;
            s.panel_height = g_snap.2;
            s.window_x = g_snap.3;
            s.window_y = g_snap.4;
        })
        .await;
    let _ = app.emit("dock:settings-changed", &updated);
    Ok(updated)
}

#[tauri::command]
fn hide_to_tray(app: AppHandle) {
    hide_main_and_save(&app);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_and_focus_main(app, true);
        }))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(vec!["--minimized"]),
        ))
        .plugin(tauri_plugin_notification::init())
        .setup(|app| {
            let bridge = tauri::async_runtime::block_on(BridgeHub::start())
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
            let hub = StateHub::new(bridge);
            let settings = tauri::async_runtime::block_on(hub.get_settings());
            let geom = Arc::new(Mutex::new(GeomState::from_settings(&settings)));
            let geom_notify = Arc::new(Notify::new());

            let start_minimized = std::env::args().any(|a| a == "--minimized");

            // Restore last saved size & position (or primary monitor top-right on first launch)
            // before showing the window so there is no startup jump/flash.
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.set_always_on_top(settings.always_on_top);
                let _ = win.set_maximizable(false);
                let _ = apply_hud_geometry(&win, &geom, &settings.window_mode, false, false);
                if !start_minimized {
                    let _ = win.show();
                }

                // Track user-initiated drag moves & panel resizes cleanly with debounced save
                let win_for_ev = win.clone();
                let geom_for_ev = Arc::clone(&geom);
                let notify_for_ev = Arc::clone(&geom_notify);
                let hub_for_close = Arc::clone(&hub);
                win.on_window_event(move |event| match event {
                    WindowEvent::Moved(pos) => {
                        if !is_valid_window_pos(pos.x, pos.y)
                            || !win_for_ev.is_visible().unwrap_or(false)
                            || win_for_ev.is_minimized().unwrap_or(false)
                        {
                            return;
                        }
                        let now = now_ms();
                        let mut changed = false;
                        if let Ok(mut g) = geom_for_ev.lock() {
                            if now >= g.suppress_until_ms
                                && (g.window_x != Some(pos.x) || g.window_y != Some(pos.y))
                            {
                                g.window_x = Some(pos.x);
                                g.window_y = Some(pos.y);
                                g.dirty = true;
                                g.last_event_ms = now;
                                changed = true;
                            }
                        }
                        if changed {
                            notify_for_ev.notify_one();
                        }
                    }
                    WindowEvent::Resized(size) => {
                        if size.width == 0
                            || size.height == 0
                            || !win_for_ev.is_visible().unwrap_or(false)
                            || win_for_ev.is_minimized().unwrap_or(false)
                        {
                            return;
                        }
                        let now = now_ms();
                        let scale = win_for_ev.scale_factor().unwrap_or(1.0);
                        let lw = (size.width as f64 / scale).round();
                        let lh = (size.height as f64 / scale).round();
                        let live_pos = win_for_ev
                            .outer_position()
                            .ok()
                            .filter(|p| is_valid_window_pos(p.x, p.y));

                        let mut changed = false;
                        if let Ok(mut g) = geom_for_ev.lock() {
                            if now >= g.suppress_until_ms
                                && g.mode == "panel"
                                && lw >= PANEL_MIN_WIDTH - 4.0
                                && lh >= PANEL_MIN_HEIGHT - 4.0
                            {
                                let cw = lw.clamp(PANEL_MIN_WIDTH, PANEL_MAX_WIDTH);
                                let ch = lh.clamp(PANEL_MIN_HEIGHT, PANEL_MAX_HEIGHT);
                                if (g.panel_width - cw).abs() >= 1.0
                                    || (g.panel_height - ch).abs() >= 1.0
                                {
                                    g.panel_width = cw;
                                    g.panel_height = ch;
                                    g.dirty = true;
                                    g.last_event_ms = now;
                                    changed = true;
                                }
                                if let Some(p) = live_pos {
                                    if g.window_x != Some(p.x) || g.window_y != Some(p.y) {
                                        g.window_x = Some(p.x);
                                        g.window_y = Some(p.y);
                                        g.dirty = true;
                                        g.last_event_ms = now;
                                        changed = true;
                                    }
                                }
                            }
                        }
                        if changed {
                            notify_for_ev.notify_one();
                        }
                    }
                    WindowEvent::CloseRequested { .. } => {
                        snapshot_live_geometry(&win_for_ev, &geom_for_ev);
                        let g_snap = geom_for_ev.lock().ok().map(|g| {
                            (
                                g.mode.clone(),
                                g.panel_width,
                                g.panel_height,
                                g.window_x,
                                g.window_y,
                            )
                        });
                        if let Some((mode, pw, ph, wx, wy)) = g_snap {
                            let h = Arc::clone(&hub_for_close);
                            tauri::async_runtime::spawn(async move {
                                let _ = h
                                    .mutate_settings(true, |s| {
                                        s.window_mode = mode;
                                        s.panel_width = pw;
                                        s.panel_height = ph;
                                        s.window_x = wx;
                                        s.window_y = wy;
                                    })
                                    .await;
                            });
                        }
                    }
                    _ => {}
                });
            }

            // Build system tray
            let show_item = MenuItem::with_id(app, "show_panel", "展开会话面板", true, None::<&str>)?;
            let capsule_item = MenuItem::with_id(app, "to_capsule", "切换迷你胶囊", true, None::<&str>)?;
            let refresh_item = MenuItem::with_id(app, "refresh", "立即刷新状态", true, None::<&str>)?;
            let hide_item = MenuItem::with_id(app, "hide", "隐藏到托盘", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "退出 Agents Dock", true, None::<&str>)?;
            let menu = Menu::with_items(
                app,
                &[&show_item, &capsule_item, &refresh_item, &hide_item, &quit_item],
            )?;

            let tray_rgba = render_tray_rgba(32, SessionState::Idle);
            let tray_icon = Image::new_owned(tray_rgba, 32, 32);

            let hub_for_menu = Arc::clone(&hub);
            let geom_for_menu = Arc::clone(&geom);
            TrayIconBuilder::with_id("main-tray")
                .icon(tray_icon)
                .tooltip("Agents Dock")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        toggle_main_visibility(tray.app_handle());
                    }
                })
                .on_menu_event(move |app_handle, event| match event.id.as_ref() {
                    "show_panel" => show_and_focus_main(app_handle, true),
                    "to_capsule" => {
                        if let Some(win) = app_handle.get_webview_window("main") {
                            snapshot_live_geometry(&win, &geom_for_menu);
                            let _ = apply_hud_geometry(&win, &geom_for_menu, "capsule", true, false);
                            let _ = win.show();
                            let _ = app_handle.emit("dock:mode-changed", "capsule");
                            persist_geom_async(
                                app_handle,
                                Arc::clone(&hub_for_menu),
                                Arc::clone(&geom_for_menu),
                            );
                        }
                    }
                    "refresh" => {
                        let h = Arc::clone(&hub_for_menu);
                        let a = app_handle.clone();
                        tauri::async_runtime::spawn(async move {
                            let _ = h.refresh(&a).await;
                        });
                    }
                    "hide" => hide_main_and_save(app_handle),
                    "quit" => {
                        if let Some(win) = app_handle.get_webview_window("main") {
                            snapshot_live_geometry(&win, &geom_for_menu);
                        }
                        let snap = geom_for_menu.lock().ok().map(|g| {
                            (
                                g.mode.clone(),
                                g.panel_width,
                                g.panel_height,
                                g.window_x,
                                g.window_y,
                            )
                        });
                        if let Some((mode, pw, ph, wx, wy)) = snap {
                            let mut current = tauri::async_runtime::block_on(hub_for_menu.get_settings());
                            current.window_mode = mode;
                            current.panel_width = pw;
                            current.panel_height = ph;
                            current.window_x = wx;
                            current.window_y = wy;
                            let _ = save_settings(&current.sanitized());
                        } else {
                            let _ = tauri::async_runtime::block_on(hub_for_menu.flush_settings());
                        }
                        app_handle.exit(0);
                    }
                    _ => {}
                })
                .build(app)?;

            // Register global shortcut (ignore registration error so app still launches if key conflicts)
            let _ = register_hotkey(app.handle(), &settings.global_hotkey);

            spawn_background_watchers(Arc::clone(&hub), app.handle().clone());
            spawn_geometry_persister(
                app.handle().clone(),
                Arc::clone(&hub),
                Arc::clone(&geom),
                geom_notify,
            );
            app.manage(AppState { hub, geom });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_snapshot,
            refresh_now,
            jump_to_session,
            launch_agent_app,
            mark_session_read,
            toggle_session_pin,
            set_session_tags,
            delete_global_tag,
            dismiss_alert,
            open_workspace_dir,
            resume_in_terminal,
            get_settings,
            update_settings,
            set_hud_mode,
            reset_window_geometry,
            hide_to_tray,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Agents Dock");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_saved_position_across_multi_monitor_and_disconnected_screen() {
        let monitors = vec![
            MonitorRect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
                scale_milli: 1000,
            },
            MonitorRect {
                x: -1920,
                y: 0,
                width: 1920,
                height: 1080,
                scale_milli: 1000,
            },
        ];

        // Exact position on primary monitor is preserved untouched
        assert_eq!(
            clamp_position_to_monitors((120, 80), (404.0, 560.0), 1.0, &monitors),
            (120, 80)
        );
        // Exact position on left secondary monitor (negative X) is preserved untouched
        assert_eq!(
            clamp_position_to_monitors((-1400, 100), (404.0, 560.0), 1.0, &monitors),
            (-1400, 100)
        );
        // Saved position from a disconnected right monitor is clamped back onto primary monitor
        let primary_only = vec![monitors[0]];
        assert_eq!(
            clamp_position_to_monitors((2500, 200), (404.0, 560.0), 1.0, &primary_only),
            (1920 - 404, 200)
        );
    }
}
