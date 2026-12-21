use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::adapters::{basename_from_path, now_ms};
use crate::bridge_server::{BridgeHub, DshLiveEnvelope};
use crate::core::settings::dock_home_dir;
use crate::core::types::{AgentKind, JumpOutcome, SessionItem, SessionState};
use crate::win32::window::{activate_window, find_app_windows, get_window_title};

const LIVE_FILE_FRESHNESS_MS: i64 = 45_000;
const MAX_FALLBACK_SESSIONS: usize = 25;

pub struct DshBridgeAdapter {
    bridge: Arc<BridgeHub>,
    dismissed_done: Mutex<HashSet<String>>,
    cached_titles: Mutex<HashMap<String, String>>,
}

impl DshBridgeAdapter {
    pub fn new(bridge: Arc<BridgeHub>) -> Self {
        Self {
            bridge,
            dismissed_done: Mutex::new(HashSet::new()),
            cached_titles: Mutex::new(HashMap::new()),
        }
    }

    pub fn is_app_running() -> bool {
        !find_app_windows("DeepSeek Harness.exe").is_empty()
    }

    pub fn mark_read(&self, session_id: &str) {
        if let Ok(mut guard) = self.dismissed_done.lock() {
            guard.insert(session_id.to_string());
        }
    }

    pub async fn diagnostics_info(&self) -> (bool, bool, usize, i64) {
        let running = Self::is_app_running();
        let connected = self.bridge.is_dsh_connected();
        let env = self.resolve_live_envelope(running).await;
        let clients = env.as_ref().map(|e| e.client_count).unwrap_or(0);
        let last_ts = env.as_ref().map(|e| e.updated_at).unwrap_or(0);
        (running, connected, clients, last_ts)
    }

    async fn resolve_live_envelope(&self, app_running: bool) -> Option<DshLiveEnvelope> {
        let now = now_ms();
        if let Some(env) = self.bridge.latest_dsh_snapshot().await {
            if app_running && (self.bridge.is_dsh_connected() || now - env.updated_at < LIVE_FILE_FRESHNESS_MS) {
                return Some(env);
            }
        }
        // Fallback: check atomic live snapshot file written by dsh-bridge host
        let live_path = dock_home_dir().join("sources").join("dsh-live.json");
        if let Ok(raw) = fs::read_to_string(&live_path) {
            if let Ok(env) = serde_json::from_str::<DshLiveEnvelope>(&raw) {
                if app_running && now - env.updated_at < LIVE_FILE_FRESHNESS_MS {
                    return Some(env);
                }
            }
        }
        None
    }

    pub async fn snapshot(&self, pinned_ids: &HashSet<String>) -> Vec<SessionItem> {
        let app_running = Self::is_app_running();
        let bridge_connected = self.bridge.is_dsh_connected();

        if let Some(env) = self.resolve_live_envelope(app_running).await {
            if env.snapshot_at > 0 || !env.sessions.is_empty() {
                return self.project_live_envelope(env, app_running, bridge_connected);
            }
        }

        // Graceful fallback: read local DSH session_projcache.json so user still sees recent DSH sessions
        self.read_disk_projcache_fallback(app_running, pinned_ids)
    }

    fn project_live_envelope(
        &self,
        env: DshLiveEnvelope,
        app_running: bool,
        bridge_connected: bool,
    ) -> Vec<SessionItem> {
        let mut dismissed = self
            .dismissed_done
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut titles = self
            .cached_titles
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        // Count sub-agents per parent
        let mut child_counts: HashMap<String, (usize, usize)> = HashMap::new();
        for s in &env.sessions {
            if let Some(ref pid) = s.parent_id {
                let entry = child_counts.entry(pid.clone()).or_insert((0, 0));
                entry.0 += 1;
                if s.state == "running" || s.state == "attention" {
                    entry.1 += 1;
                }
            }
        }

        let mut items = Vec::with_capacity(env.sessions.len());
        for s in env.sessions {
            if s.blank && s.state == "idle" {
                continue;
            }
            let mut state = match s.state.as_str() {
                "attention" => SessionState::Attention,
                "error" => SessionState::Error,
                "running" => SessionState::Running,
                "done" => SessionState::Done,
                _ => SessionState::Idle,
            };
            if state != SessionState::Done {
                dismissed.remove(&s.id);
            } else if dismissed.contains(&s.id) {
                state = SessionState::Idle;
            }

            let detail = match state {
                SessionState::Attention => Some("等待你审批/交互".to_string()),
                SessionState::Error => Some("执行异常".to_string()),
                SessionState::Running => {
                    let (_, active_kids) = child_counts.get(&s.id).copied().unwrap_or((0, 0));
                    if active_kids > 0 && !s.running {
                        Some(format!("{active_kids} 个子代理运行中"))
                    } else {
                        Some("运行中".to_string())
                    }
                }
                SessionState::Done => Some("刚完成未读".to_string()),
                SessionState::Idle => None,
            };

            let (sub_total, sub_active) = child_counts.get(&s.id).copied().unwrap_or((0, 0));
            let title = if s.title.trim().is_empty() {
                s.id.clone()
            } else {
                s.title.clone()
            };
            titles.insert(s.id.clone(), title.clone());

            items.push(SessionItem {
                uid: format!("dsh:{}", s.id),
                agent: AgentKind::Dsh,
                session_id: s.id,
                parent_id: s.parent_id,
                title,
                project_name: basename_from_path(&s.cwd),
                workspace: s.cwd,
                state,
                state_detail: detail,
                updated_at: s.updated_at,
                can_jump_exact: app_running && bridge_connected,
                app_running,
                step_count: None,
                subagent_count: sub_total,
                active_subagent_count: sub_active,
                pinned: false,
                tags: Vec::new(),
            });
        }
        items
    }

    fn read_disk_projcache_fallback(
        &self,
        app_running: bool,
        pinned_ids: &HashSet<String>,
    ) -> Vec<SessionItem> {
        let path = dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".dsh")
            .join("storages")
            .join("session_projcache.json");
        let Ok(raw) = fs::read_to_string(&path) else {
            return Vec::new();
        };
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
            return Vec::new();
        };
        let Some(sessions_obj) = val
            .get("tables")
            .and_then(|t| t.get("sessions"))
            .and_then(|s| s.as_object())
        else {
            return Vec::new();
        };

        let mut titles = self
            .cached_titles
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut items = Vec::new();

        for (sid, entry) in sessions_obj {
            let cwd = entry
                .get("identity")
                .and_then(|i| i.get("cwd"))
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let created_at = entry
                .get("identity")
                .and_then(|i| i.get("createdAt"))
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let rows = entry.get("rows");
            let title = rows
                .and_then(|r| r.get("title"))
                .and_then(|t| t.get("val"))
                .and_then(|v| v.as_str())
                .unwrap_or(sid)
                .to_string();
            let last_prompt = rows
                .and_then(|r| r.get("sessionListMetadata"))
                .and_then(|m| m.get("val"))
                .and_then(|v| v.get("lastPromptAt"))
                .and_then(|v| v.as_i64())
                .unwrap_or(created_at);
            let steps = rows
                .and_then(|r| r.get("sessionStats"))
                .and_then(|s| s.get("val"))
                .and_then(|v| v.get("steps"))
                .and_then(|v| v.as_i64());

            titles.insert(sid.clone(), title.clone());
            items.push(SessionItem {
                uid: format!("dsh:{sid}"),
                agent: AgentKind::Dsh,
                session_id: sid.clone(),
                parent_id: None,
                title,
                project_name: basename_from_path(&cwd),
                workspace: cwd,
                state: SessionState::Idle,
                state_detail: if app_running {
                    Some("未连桥接插件（仅离线历史）".to_string())
                } else {
                    Some("DSH 未运行".to_string())
                },
                updated_at: last_prompt,
                can_jump_exact: false,
                app_running,
                step_count: steps,
                subagent_count: 0,
                active_subagent_count: 0,
                pinned: false,
                tags: Vec::new(),
            });
        }

        items.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        // Keep top MAX_FALLBACK_SESSIONS plus any older pinned sessions
        let mut kept = Vec::with_capacity(items.len().min(MAX_FALLBACK_SESSIONS + pinned_ids.len()));
        for (idx, it) in items.into_iter().enumerate() {
            if idx < MAX_FALLBACK_SESSIONS || pinned_ids.contains(&it.session_id) {
                kept.push(it);
            }
        }
        kept
    }

    pub async fn jump(&self, session_id: &str) -> JumpOutcome {
        let start = Instant::now();
        self.mark_read(session_id);

        let windows = find_app_windows("DeepSeek Harness.exe");
        let Some(win) = windows.first() else {
            return JumpOutcome {
                ok: false,
                tier: "app_not_running".to_string(),
                verified: false,
                elapsed_ms: start.elapsed().as_millis() as u64,
                message: "DeepSeek Harness 未运行，可点击启动按钮打开。".to_string(),
                app_not_running: true,
            };
        };

        let hwnd = win.hwnd;
        let expected_title = self
            .cached_titles
            .lock()
            .ok()
            .and_then(|m| m.get(session_id).cloned())
            .unwrap_or_default();

        // 1. Send openSession command via live DSH bridge if connected
        let bridge_res = if self.bridge.is_dsh_connected() {
            Some(
                self.bridge
                    .send_open_session(session_id, Duration::from_millis(1200))
                    .await,
            )
        } else {
            None
        };

        // 2. Activate DeepSeek Harness window via Win32
        let _act = tokio::task::spawn_blocking(move || activate_window(hwnd)).await;

        let ms = start.elapsed().as_millis() as u64;
        match bridge_res {
            Some(Ok(ack)) if ack.ok => {
                // Verify window title switched
                let prefix: String = expected_title
                    .chars()
                    .take(14)
                    .collect::<String>()
                    .to_lowercase();
                let mut verified = prefix.is_empty();
                if !verified {
                    for _ in 0..8 {
                        if get_window_title(hwnd).to_lowercase().contains(&prefix) {
                            verified = true;
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(60)).await;
                    }
                }
                JumpOutcome {
                    ok: true,
                    tier: "dsh_bridge_open_session".to_string(),
                    verified,
                    elapsed_ms: start.elapsed().as_millis() as u64,
                    message: format!("已通过 DSH 桥接精准切至目标会话（{} ms）", start.elapsed().as_millis()),
                    app_not_running: false,
                }
            }
            Some(Ok(ack)) => JumpOutcome {
                ok: true,
                tier: "fallback_window_only".to_string(),
                verified: false,
                elapsed_ms: ms,
                message: format!(
                    "已置顶 DeepSeek Harness 窗口（桥接切换返回：{}）",
                    ack.error.unwrap_or_else(|| "未知错误".to_string())
                ),
                app_not_running: false,
            },
            Some(Err(err)) => JumpOutcome {
                ok: true,
                tier: "fallback_window_only".to_string(),
                verified: false,
                elapsed_ms: ms,
                message: format!("已置顶 DeepSeek Harness 窗口（桥接通信失败：{err}）"),
                app_not_running: false,
            },
            None => JumpOutcome {
                ok: true,
                tier: "fallback_window_only".to_string(),
                verified: false,
                elapsed_ms: ms,
                message: "已置顶 DeepSeek Harness 窗口。安装并启用 dsh-bridge 插件后即可精准直切会话。".to_string(),
                app_not_running: false,
            },
        }
    }

    pub fn launch_app() -> Result<(), String> {
        let exe = dirs::data_local_dir()
            .unwrap_or_default()
            .join("Programs")
            .join("DeepSeek Harness")
            .join("DeepSeek Harness.exe");
        if !exe.exists() {
            return Err(format!(
                "未找到 DeepSeek Harness 可执行文件：{}",
                exe.display()
            ));
        }
        Command::new(&exe)
            .spawn()
            .map_err(|e| format!("启动 DeepSeek Harness 失败：{e}"))?;
        Ok(())
    }
}
