mod adapters;
mod bridge_server;
mod core;
mod win32;

use std::process::Command;
use std::sync::Arc;

use tauri::image::Image;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, State};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt as AutostartExt};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

use crate::bridge_server::BridgeHub;
use crate::core::hub::{render_tray_rgba, spawn_background_watchers, StateHub};
use crate::core::types::{AgentKind, DockSettings, DockSnapshot, JumpOutcome, SessionState};

const CAPSULE_W: f64 = 276.0;
const CAPSULE_H: f64 = 44.0;
const PANEL_W: f64 = 404.0;
const PANEL_H: f64 = 560.0;

struct AppState {
    hub: Arc<StateHub>,
}

fn show_and_focus_main(app: &AppHandle, expand_panel: bool) {
    if let Some(win) = app.get_webview_window("main") {
        if expand_panel {
            let _ = resize_hud_window(&win, "panel");
            let _ = app.emit("dock:mode-changed", "panel");
        }
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
}

fn toggle_main_visibility(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let visible = win.is_visible().unwrap_or(false);
        let focused = win.is_focused().unwrap_or(false);
        if visible && focused {
            let _ = win.hide();
        } else {
            show_and_focus_main(app, true);
        }
    }
}

fn resize_hud_window(win: &tauri::WebviewWindow, mode: &str) -> Result<(), String> {
    let (target_w, target_h) = if mode == "capsule" {
        (CAPSULE_W, CAPSULE_H)
    } else {
        (PANEL_W, PANEL_H)
    };

    let scale = win.scale_factor().unwrap_or(1.0);
    let old_size = win.outer_size().ok();
    let old_pos = win.outer_position().ok();

    win.set_size(LogicalSize::new(target_w, target_h))
        .map_err(|e| format!("resize failed: {e}"))?;

    // Keep top-right edge anchored when resizing and clamp inside current monitor bounds
    if let (Some(os), Some(op)) = (old_size, old_pos) {
        let new_w_px = (target_w * scale).round() as i32;
        let new_h_px = (target_h * scale).round() as i32;
        let old_w_px = os.width as i32;
        let mut nx = op.x + (old_w_px - new_w_px);
        let mut ny = op.y;

        if let Ok(Some(mon)) = win.current_monitor() {
            let mp = mon.position();
            let ms = mon.size();
            let min_x = mp.x + 8;
            let max_x = mp.x + ms.width as i32 - new_w_px - 8;
            let min_y = mp.y + 8;
            let max_y = mp.y + ms.height as i32 - new_h_px - 48;
            nx = nx.clamp(min_x, max_x.max(min_x));
            ny = ny.clamp(min_y, max_y.max(min_y));
        }
        let _ = win.set_position(PhysicalPosition::new(nx, ny));
    }
    Ok(())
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
    settings: DockSettings,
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
    state.hub.update_settings(settings).await
}

#[tauri::command]
async fn set_hud_mode(
    state: State<'_, AppState>,
    app: AppHandle,
    mode: String,
    pinned: Option<bool>,
) -> Result<DockSettings, String> {
    let mut settings = state.hub.get_settings().await;
    settings.window_mode = mode.clone();
    if let Some(p) = pinned {
        settings.pinned_expanded = p;
    }
    if let Some(win) = app.get_webview_window("main") {
        resize_hud_window(&win, &mode)?;
    }
    state.hub.update_settings(settings).await
}

#[tauri::command]
fn hide_to_tray(app: AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.hide();
    }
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

            // Position initial window near top-right corner of primary monitor
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.set_always_on_top(settings.always_on_top);
                let _ = resize_hud_window(&win, &settings.window_mode);
                if let Ok(Some(mon)) = win.primary_monitor() {
                    let mp = mon.position();
                    let ms = mon.size();
                    let scale = win.scale_factor().unwrap_or(1.0);
                    let w_px = (if settings.window_mode == "capsule" {
                        CAPSULE_W
                    } else {
                        PANEL_W
                    } * scale)
                        .round() as i32;
                    let x = mp.x + ms.width as i32 - w_px - 24;
                    let y = mp.y + 24;
                    let _ = win.set_position(PhysicalPosition::new(x.max(mp.x + 8), y));
                }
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
                            let _ = resize_hud_window(&win, "capsule");
                            let _ = win.show();
                            let _ = app_handle.emit("dock:mode-changed", "capsule");
                        }
                    }
                    "refresh" => {
                        let h = Arc::clone(&hub_for_menu);
                        let a = app_handle.clone();
                        tauri::async_runtime::spawn(async move {
                            let _ = h.refresh(&a).await;
                        });
                    }
                    "hide" => {
                        if let Some(win) = app_handle.get_webview_window("main") {
                            let _ = win.hide();
                        }
                    }
                    "quit" => {
                        app_handle.exit(0);
                    }
                    _ => {}
                })
                .build(app)?;

            // Register global shortcut (ignore registration error so app still launches if key conflicts)
            let _ = register_hotkey(app.handle(), &settings.global_hotkey);

            spawn_background_watchers(Arc::clone(&hub), app.handle().clone());
            app.manage(AppState { hub });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_snapshot,
            refresh_now,
            jump_to_session,
            launch_agent_app,
            mark_session_read,
            dismiss_alert,
            open_workspace_dir,
            resume_in_terminal,
            get_settings,
            update_settings,
            set_hud_mode,
            hide_to_tray,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Agents Dock");
}
