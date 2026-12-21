use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use tauri::image::Image;
use tauri::{AppHandle, Emitter};
use tauri_plugin_notification::NotificationExt;
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::adapters::antigravity::AntigravityAdapter;
use crate::adapters::dsh::DshBridgeAdapter;
use crate::adapters::now_ms;
use crate::bridge_server::BridgeHub;
use crate::core::session_meta::{load_session_meta, save_session_meta, SessionMetaStore};
use crate::core::settings::{load_settings, save_settings};
use crate::core::types::{
    AgentKind, AlertEvent, BridgeDiagnostics, DockSettings, DockSnapshot, JumpOutcome, SessionItem,
    SessionState, StateCounts,
};
use crate::win32::window::is_app_foreground;

const NOTIFY_COOLDOWN_MS: i64 = 60_000;

fn resolve_dsh_install_cmd() -> String {
    if let Ok(exe) = std::env::current_exe() {
        // Walk up from exe (e.g. target/release/agents-dock.exe or portable folder) to locate bridges/dsh-bridge
        for ancestor in exe.ancestors().take(5) {
            let candidate = ancestor.join("bridges").join("dsh-bridge");
            if candidate.exists() {
                return format!("dsh plugin --profile desktop add {}", candidate.display());
            }
        }
    }
    "dsh plugin --profile desktop add <path-to-agents-dock>/bridges/dsh-bridge".to_string()
}

struct HubInner {
    settings: DockSettings,
    session_meta: SessionMetaStore,
    last_snapshot: Option<DockSnapshot>,
    prev_states: HashMap<String, SessionState>,
    notified_at: HashMap<String, i64>,
    last_alert: Option<AlertEvent>,
    seeded: bool,
    last_tray_badge: Option<SessionState>,
}

pub struct StateHub {
    pub antigravity: Arc<AntigravityAdapter>,
    pub dsh: Arc<DshBridgeAdapter>,
    pub bridge: Arc<BridgeHub>,
    inner: Mutex<HubInner>,
}

impl StateHub {
    pub fn new(bridge: Arc<BridgeHub>) -> Arc<Self> {
        let settings = load_settings();
        let session_meta = load_session_meta();
        Arc::new(Self {
            antigravity: Arc::new(AntigravityAdapter::new()),
            dsh: Arc::new(DshBridgeAdapter::new(Arc::clone(&bridge))),
            bridge,
            inner: Mutex::new(HubInner {
                settings,
                session_meta,
                last_snapshot: None,
                prev_states: HashMap::new(),
                notified_at: HashMap::new(),
                last_alert: None,
                seeded: false,
                last_tray_badge: None,
            }),
        })
    }

    pub async fn get_settings(&self) -> DockSettings {
        self.inner.lock().await.settings.clone()
    }

    pub async fn update_settings(&self, next: DockSettings) -> Result<DockSettings, String> {
        let cleaned = next.sanitized();
        save_settings(&cleaned)?;
        let mut guard = self.inner.lock().await;
        guard.settings = cleaned.clone();
        Ok(cleaned)
    }

    pub async fn mutate_settings<F>(&self, persist: bool, f: F) -> DockSettings
    where
        F: FnOnce(&mut DockSettings),
    {
        let cleaned = {
            let mut guard = self.inner.lock().await;
            f(&mut guard.settings);
            let next = guard.settings.clone().sanitized();
            guard.settings = next.clone();
            next
        };
        if persist {
            let _ = save_settings(&cleaned);
        }
        cleaned
    }

    pub async fn flush_settings(&self) -> DockSettings {
        let snapshot = self.inner.lock().await.settings.clone();
        let _ = save_settings(&snapshot);
        snapshot
    }

    pub async fn get_cached_snapshot(&self) -> Option<DockSnapshot> {
        self.inner.lock().await.last_snapshot.clone()
    }

    pub async fn dismiss_alert(&self, app: &AppHandle) -> DockSnapshot {
        {
            let mut guard = self.inner.lock().await;
            guard.last_alert = None;
            if let Some(ref mut snap) = guard.last_snapshot {
                snap.last_alert = None;
            }
        }
        self.refresh(app).await
    }

    pub async fn mark_read(&self, uid: &str, app: &AppHandle) -> DockSnapshot {
        if let Some(sid) = uid.strip_prefix("antigravity:") {
            self.antigravity.mark_read(sid);
        } else if let Some(sid) = uid.strip_prefix("dsh:") {
            self.dsh.mark_read(sid);
        }
        {
            let mut guard = self.inner.lock().await;
            if guard
                .last_alert
                .as_ref()
                .map(|a| a.uid == uid)
                .unwrap_or(false)
            {
                guard.last_alert = None;
            }
        }
        self.refresh(app).await
    }

    pub async fn toggle_session_pin(&self, uid: &str, app: &AppHandle) -> Result<DockSnapshot, String> {
        let now = now_ms();
        let store_copy = {
            let mut guard = self.inner.lock().await;
            guard.session_meta.toggle_pin(uid, now);
            guard.session_meta.clone()
        };
        save_session_meta(&store_copy)?;
        Ok(self.refresh(app).await)
    }

    pub async fn set_session_tags(
        &self,
        uid: &str,
        tags: Vec<String>,
        app: &AppHandle,
    ) -> Result<DockSnapshot, String> {
        let store_copy = {
            let mut guard = self.inner.lock().await;
            guard.session_meta.set_tags(uid, tags);
            guard.session_meta.clone()
        };
        save_session_meta(&store_copy)?;
        Ok(self.refresh(app).await)
    }

    pub async fn delete_global_tag(&self, tag: &str, app: &AppHandle) -> Result<DockSnapshot, String> {
        let store_copy = {
            let mut guard = self.inner.lock().await;
            guard.session_meta.delete_tag(tag);
            guard.session_meta.clone()
        };
        save_session_meta(&store_copy)?;
        Ok(self.refresh(app).await)
    }

    pub async fn jump(&self, agent: AgentKind, session_id: &str, app: &AppHandle) -> JumpOutcome {
        let uid = format!("{}:{}", agent.as_str(), session_id);
        {
            let mut guard = self.inner.lock().await;
            if guard
                .last_alert
                .as_ref()
                .map(|a| a.uid == uid)
                .unwrap_or(false)
            {
                guard.last_alert = None;
            }
        }
        let outcome = match agent {
            AgentKind::Antigravity => self.antigravity.jump(session_id).await,
            AgentKind::Dsh => self.dsh.jump(session_id).await,
            _ => JumpOutcome {
                ok: false,
                tier: "unimplemented".to_string(),
                verified: false,
                elapsed_ms: 0,
                message: "该 Agent 适配器将在二期接入。".to_string(),
                app_not_running: false,
            },
        };
        let _ = self.refresh(app).await;
        outcome
    }

    pub fn launch_app(&self, agent: AgentKind) -> Result<(), String> {
        match agent {
            AgentKind::Antigravity => AntigravityAdapter::launch_app(),
            AgentKind::Dsh => DshBridgeAdapter::launch_app(),
            _ => Err("该 Agent 暂不支持一键启动".to_string()),
        }
    }

    pub async fn refresh(&self, app: &AppHandle) -> DockSnapshot {
        let (retained_agy_ids, retained_dsh_ids, meta_snapshot) = {
            let guard = self.inner.lock().await;
            (
                guard.session_meta.retained_ids_for("antigravity:"),
                guard.session_meta.retained_ids_for("dsh:"),
                guard.session_meta.clone(),
            )
        };

        // Collect Antigravity snapshot on blocking pool (SQLite + file tail)
        let agy_adapter = Arc::clone(&self.antigravity);
        let agy_items = tokio::task::spawn_blocking(move || agy_adapter.snapshot(&retained_agy_ids))
            .await
            .unwrap_or_default();
        let dsh_items = self.dsh.snapshot(&retained_dsh_ids).await;
        let (dsh_running, dsh_connected, dsh_clients, dsh_last_ts) =
            self.dsh.diagnostics_info().await;

        let mut sessions = Vec::with_capacity(agy_items.len() + dsh_items.len());
        sessions.extend(agy_items);
        sessions.extend(dsh_items);

        // Hydrate per-session pinned & tags metadata on root sessions
        for s in &mut sessions {
            if s.parent_id.is_none() {
                if let Some(entry) = meta_snapshot.get(&s.uid) {
                    s.pinned = entry.pinned;
                    s.tags = entry.tags.clone();
                }
            }
        }

        sort_sessions(&mut sessions);
        let all_tags = meta_snapshot.all_tags();

        let counts = compute_counts(&sessions);
        let diagnostics = BridgeDiagnostics {
            loopback_port: self.bridge.port,
            dsh_app_running: dsh_running,
            dsh_bridge_connected: dsh_connected,
            dsh_client_count: dsh_clients,
            dsh_last_snapshot_at: dsh_last_ts,
            dsh_plugin_install_cmd: resolve_dsh_install_cmd(),
            antigravity_app_running: AntigravityAdapter::is_app_running(),
            antigravity_db_found: AntigravityAdapter::db_exists(),
        };

        let now = now_ms();
        let mut new_alerts: Vec<AlertEvent> = Vec::new();
        let notifications_enabled;
        let last_alert;
        let badge_changed;
        let top_badge = dominant_badge(&counts);

        {
            let mut guard = self.inner.lock().await;
            notifications_enabled = guard.settings.notifications_enabled;

            if guard.seeded {
                for s in &sessions {
                    // Alert only for root sessions (avoid noisy sub-agent spam unless attention/error)
                    if s.parent_id.is_some()
                        && !matches!(s.state, SessionState::Attention | SessionState::Error)
                    {
                        continue;
                    }
                    let prev = guard.prev_states.get(&s.uid).copied();
                    let should_alert = match (prev, s.state) {
                        (Some(p), SessionState::Attention) if p != SessionState::Attention => true,
                        (Some(p), SessionState::Error) if p != SessionState::Error => true,
                        (Some(SessionState::Running), SessionState::Done) => true,
                        (None, SessionState::Attention) => true,
                        _ => false,
                    };
                    if !should_alert {
                        continue;
                    }
                    // Skip notification if user is already focused on that target App
                    if let Some(exe) = s.agent.exe_name() {
                        if is_app_foreground(exe) {
                            continue;
                        }
                    }
                    let key = format!("{}:{:?}", s.uid, s.state);
                    let last_t = guard.notified_at.get(&key).copied().unwrap_or(0);
                    if now - last_t < NOTIFY_COOLDOWN_MS {
                        continue;
                    }
                    guard.notified_at.insert(key, now);

                    let msg = match s.state {
                        SessionState::Attention => {
                            format!("[{}] 「{}」等待你处理", s.agent.display_name(), s.title)
                        }
                        SessionState::Error => {
                            format!("[{}] 「{}」执行异常/中断", s.agent.display_name(), s.title)
                        }
                        SessionState::Done => {
                            format!("[{}] 「{}」已完成", s.agent.display_name(), s.title)
                        }
                        _ => continue,
                    };

                    let alert = AlertEvent {
                        id: Uuid::new_v4().to_string(),
                        uid: s.uid.clone(),
                        agent: s.agent,
                        session_id: s.session_id.clone(),
                        title: s.title.clone(),
                        state: s.state,
                        message: msg,
                        created_at: now,
                    };
                    guard.last_alert = Some(alert.clone());
                    new_alerts.push(alert);
                }
            } else {
                guard.seeded = true;
            }

            // Expire old HUD alert banner after 90s
            if let Some(ref a) = guard.last_alert {
                if now - a.created_at > 90_000 {
                    guard.last_alert = None;
                }
            }

            guard.prev_states = sessions.iter().map(|s| (s.uid.clone(), s.state)).collect();
            last_alert = guard.last_alert.clone();

            badge_changed = guard.last_tray_badge != Some(top_badge);
            guard.last_tray_badge = Some(top_badge);
        }

        if notifications_enabled {
            for alert in &new_alerts {
                let title = format!(
                    "Agents Dock · {}",
                    alert.state.label_zh()
                );
                let _ = app
                    .notification()
                    .builder()
                    .title(&title)
                    .body(&alert.message)
                    .show();
            }
        }

        if badge_changed {
            update_tray_visuals(app, top_badge, &counts);
        } else {
            update_tray_tooltip(app, &counts);
        }

        let snapshot = DockSnapshot {
            sessions,
            counts,
            diagnostics,
            generated_at: now,
            last_alert,
            all_tags,
        };

        {
            let mut guard = self.inner.lock().await;
            guard.last_snapshot = Some(snapshot.clone());
        }

        let _ = app.emit("dock:snapshot", &snapshot);
        snapshot
    }
}

pub fn sort_sessions(sessions: &mut [SessionItem]) {
    sessions.sort_by(|a, b| {
        b.pinned
            .cmp(&a.pinned)
            .then_with(|| a.state.priority_rank().cmp(&b.state.priority_rank()))
            .then_with(|| b.updated_at.cmp(&a.updated_at))
    });
}

pub fn compute_counts(sessions: &[SessionItem]) -> StateCounts {
    let mut c = StateCounts::default();
    for s in sessions {
        if s.parent_id.is_some() {
            continue;
        }
        c.total += 1;
        match s.state {
            SessionState::Attention => c.attention += 1,
            SessionState::Error => c.error += 1,
            SessionState::Running => c.running += 1,
            SessionState::Done => c.done += 1,
            SessionState::Idle => c.idle += 1,
        }
    }
    c
}

fn dominant_badge(c: &StateCounts) -> SessionState {
    if c.attention > 0 {
        SessionState::Attention
    } else if c.error > 0 {
        SessionState::Error
    } else if c.running > 0 {
        SessionState::Running
    } else if c.done > 0 {
        SessionState::Done
    } else {
        SessionState::Idle
    }
}

fn update_tray_tooltip(app: &AppHandle, c: &StateCounts) {
    if let Some(tray) = app.tray_by_id("main-tray") {
        let tip = format!(
            "Agents Dock — 待处理 {} · 异常 {} · 运行中 {} · 已完成 {}",
            c.attention, c.error, c.running, c.done
        );
        let _ = tray.set_tooltip(Some(&tip));
    }
}

fn update_tray_visuals(app: &AppHandle, badge: SessionState, c: &StateCounts) {
    if let Some(tray) = app.tray_by_id("main-tray") {
        let rgba = render_tray_rgba(32, badge);
        let img = Image::new_owned(rgba, 32, 32);
        let _ = tray.set_icon(Some(img));
        update_tray_tooltip(app, c);
    }
}

pub fn render_tray_rgba(size: u32, badge: SessionState) -> Vec<u8> {
    let mut buf = vec![0u8; (size * size * 4) as usize];
    let s = size as f32;
    let cx = (s - 1.0) / 2.0;
    let cy = (s - 1.0) / 2.0;
    let half = s * 0.45;
    let corner = s * 0.22;

    let badge_rgb: Option<(u8, u8, u8)> = match badge {
        SessionState::Attention => Some((250, 204, 21)),
        SessionState::Error => Some((248, 113, 113)),
        SessionState::Running => Some((96, 165, 250)),
        SessionState::Done => Some((74, 222, 128)),
        SessionState::Idle => None,
    };

    for y in 0..size {
        for x in 0..size {
            let fx = x as f32;
            let fy = y as f32;
            let dx = (fx - cx).abs() - (half - corner);
            let dy = (fy - cy).abs() - (half - corner);
            let d = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - corner;

            let mut r = 20u8;
            let mut g = 25u8;
            let mut b = 38u8;
            let mut a = 0u8;

            if d <= 1.0 {
                a = ((1.0 - d).clamp(0.0, 1.0) * 255.0) as u8;
                if (-1.4..=0.2).contains(&d) {
                    r = 96;
                    g = 165;
                    b = 250;
                }
                // Center geometric dock bars
                let rel_x = fx - cx;
                let rel_y = fy - cy;
                if rel_x.abs() < s * 0.24 && (rel_y + s * 0.12).abs() < s * 0.06 {
                    r = 226;
                    g = 232;
                    b = 240;
                } else if rel_x.abs() < s * 0.24 && (rel_y - s * 0.12).abs() < s * 0.06 {
                    r = 148;
                    g = 163;
                    b = 184;
                }
            }

            // Status notification dot at top-right corner
            if let Some((br, bg, bb)) = badge_rgb {
                let bx = s * 0.77;
                let by = s * 0.23;
                let bd = (fx - bx).hypot(fy - by);
                let dot_r = s * 0.20;
                if bd <= dot_r + 1.4 {
                    if bd <= dot_r {
                        r = br;
                        g = bg;
                        b = bb;
                        a = 255;
                    } else {
                        // Dark ring separator around badge dot
                        r = 15;
                        g = 18;
                        b = 28;
                        a = 255;
                    }
                }
            }

            let idx = ((y * size + x) * 4) as usize;
            buf[idx] = r;
            buf[idx + 1] = g;
            buf[idx + 2] = b;
            buf[idx + 3] = a;
        }
    }
    buf
}

pub fn spawn_background_watchers(hub: Arc<StateHub>, app: AppHandle) {
    // 1. Fast bridge push wake-up loop (DSH live snapshots)
    let bridge_hub = Arc::clone(&hub);
    let bridge_app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            bridge_hub.bridge.wait_for_snapshot().await;
            tokio::time::sleep(Duration::from_millis(60)).await;
            let _ = bridge_hub.refresh(&bridge_app).await;
        }
    });

    // 2. Filesystem watcher on ~/.gemini/antigravity (SQLite WAL + annotations/*.pbtxt unread changes)
    let fs_hub = Arc::clone(&hub);
    let fs_app = app.clone();
    tauri::async_runtime::spawn(async move {
        use notify::{Config, Event, RecommendedWatcher, RecursiveMode, Watcher};
        let agy_dir = AntigravityAdapter::base_dir();
        if !agy_dir.exists() {
            return;
        }
        let ann_dir = AntigravityAdapter::annotations_dir();
        let (tx, mut rx) = tokio::sync::mpsc::channel::<()>(8);
        let watcher_res = RecommendedWatcher::new(
            move |res: Result<Event, notify::Error>| {
                if let Ok(ev) = res {
                    let relevant = ev.paths.iter().any(|p| {
                        let fname = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                        fname.starts_with("conversation_summaries.db") || fname.ends_with(".pbtxt")
                    });
                    if relevant {
                        let _ = tx.try_send(());
                    }
                }
            },
            Config::default(),
        );
        if let Ok(mut watcher) = watcher_res {
            let ok1 = watcher.watch(&agy_dir, RecursiveMode::NonRecursive).is_ok();
            let ok2 = ann_dir.exists()
                && watcher.watch(&ann_dir, RecursiveMode::NonRecursive).is_ok();
            if ok1 || ok2 {
                while rx.recv().await.is_some() {
                    tokio::time::sleep(Duration::from_millis(120)).await;
                    while rx.try_recv().is_ok() {}
                    let _ = fs_hub.refresh(&fs_app).await;
                }
            }
        }
    });

    // 3. Periodic lightweight fallback loop (process status + transcript tail + timers)
    let poll_hub = Arc::clone(&hub);
    let poll_app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _ = poll_hub.refresh(&poll_app).await;
        let mut interval = tokio::time::interval(Duration::from_millis(1500));
        loop {
            interval.tick().await;
            let _ = poll_hub.refresh(&poll_app).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_item(uid: &str, state: SessionState, parent_id: Option<&str>) -> SessionItem {
        SessionItem {
            uid: uid.to_string(),
            agent: AgentKind::Antigravity,
            session_id: uid.to_string(),
            parent_id: parent_id.map(str::to_string),
            title: uid.to_string(),
            workspace: String::new(),
            project_name: String::new(),
            state,
            state_detail: None,
            updated_at: 100,
            can_jump_exact: true,
            app_running: true,
            step_count: None,
            subagent_count: 0,
            active_subagent_count: 0,
            pinned: false,
            tags: Vec::new(),
        }
    }

    #[test]
    fn pinned_sessions_sort_first_with_state_priority_inside_group() {
        let mut pinned_idle = sample_item("pinned-idle", SessionState::Idle, None);
        pinned_idle.pinned = true;
        let mut pinned_attn = sample_item("pinned-attn", SessionState::Attention, None);
        pinned_attn.pinned = true;
        let unpinned_run = sample_item("unpinned-run", SessionState::Running, None);

        let mut items = vec![unpinned_run, pinned_idle, pinned_attn];
        sort_sessions(&mut items);
        let ids: Vec<&str> = items.iter().map(|i| i.uid.as_str()).collect();
        assert_eq!(ids, vec!["pinned-attn", "pinned-idle", "unpinned-run"]);
    }

    #[test]
    fn counts_exclude_child_subagents_and_rank_dominant_badge() {
        let items = vec![
            sample_item("root-run", SessionState::Running, None),
            sample_item("child-run", SessionState::Running, Some("root-run")),
            sample_item("root-attn", SessionState::Attention, None),
            sample_item("root-idle", SessionState::Idle, None),
        ];
        let c = compute_counts(&items);
        assert_eq!(c.total, 3);
        assert_eq!(c.attention, 1);
        assert_eq!(c.running, 1);
        assert_eq!(c.idle, 1);
        assert_eq!(dominant_badge(&c), SessionState::Attention);
    }

    #[test]
    fn tray_icon_renders_valid_rgba_buffer() {
        let rgba = render_tray_rgba(32, SessionState::Running);
        assert_eq!(rgba.len(), 32 * 32 * 4);
    }
}
