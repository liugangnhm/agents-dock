use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Mutex;
use std::time::Duration;

use chrono::DateTime;
use rusqlite::{Connection, OpenFlags};

use crate::adapters::{basename_from_path, decode_file_uri, now_ms};
use crate::core::types::{AgentKind, JumpOutcome, SessionItem, SessionState};
use crate::win32::uia::jump_antigravity_session;
use crate::win32::window::find_app_windows;

const MAX_RECENT_ROOTS: usize = 40;
const UNREAD_TIME_TOLERANCE_MS: i64 = 2_000;
const TRANSCRIPT_TAIL_BYTES: u64 = 64 * 1024;

#[derive(Debug, Default)]
struct TranscriptHint {
    last_type: String,
    last_status: String,
    /// Tool names emitted by the latest turn's PLANNER_RESPONSE (when no newer turn boundary exists).
    active_turn_tools: Vec<String>,
    /// Number of GENERIC tool-result entries appearing after that latest PLANNER_RESPONSE.
    after_generic_count: usize,
    /// True if any entry in the active turn carries a WAITING status.
    any_waiting_status: bool,
    /// True if an interactive user-prompt tool (e.g. ask_question) from the latest PLANNER_RESPONSE
    /// has not yet received its result entry.
    waiting_user_question: bool,
}

#[derive(Debug, Default)]
struct ConversationAnnotation {
    title: Option<String>,
    last_user_view_ms: Option<i64>,
    archived: bool,
    marked_as_unread: bool,
}

pub struct AntigravityAdapter {
    /// Sessions manually dismissed ("标记已读") in Agents Dock: conv_id -> modified_ms at dismissal.
    dismissed_at: Mutex<HashMap<String, i64>>,
    /// Latest known modified_ms per session (used when marking read).
    latest_modified: Mutex<HashMap<String, i64>>,
    cached_meta: Mutex<HashMap<String, (String, String)>>, // conv_id -> (title, project_name)
}

impl AntigravityAdapter {
    pub fn new() -> Self {
        Self {
            dismissed_at: Mutex::new(HashMap::new()),
            latest_modified: Mutex::new(HashMap::new()),
            cached_meta: Mutex::new(HashMap::new()),
        }
    }

    pub fn base_dir() -> PathBuf {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".gemini")
            .join("antigravity")
    }

    pub fn annotations_dir() -> PathBuf {
        Self::base_dir().join("annotations")
    }

    pub fn db_path() -> PathBuf {
        Self::base_dir().join("conversation_summaries.db")
    }

    pub fn db_exists() -> bool {
        Self::db_path().exists()
    }

    pub fn is_app_running() -> bool {
        !find_app_windows("Antigravity.exe").is_empty()
    }

    pub fn mark_read(&self, session_id: &str) {
        let mod_ms = self
            .latest_modified
            .lock()
            .ok()
            .and_then(|m| m.get(session_id).copied())
            .unwrap_or_else(now_ms);
        if let Ok(mut guard) = self.dismissed_at.lock() {
            guard.insert(session_id.to_string(), mod_ms);
        }
    }

    pub fn snapshot(&self, pinned_ids: &HashSet<String>) -> Vec<SessionItem> {
        let db = Self::db_path();
        if !db.exists() {
            return Vec::new();
        }
        let Ok(con) = Connection::open_with_flags(
            &db,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        ) else {
            return Vec::new();
        };
        let _ = con.busy_timeout(Duration::from_millis(1200));

        let app_running = Self::is_app_running();

        // Fetch top-level recent/active conversations
        let mut root_stmt = match con.prepare(
            "SELECT conversation_id, title, status, not_fully_idle, killed,
                    step_count, last_modified_time, workspace_uris
             FROM conversation_summaries
             WHERE parent_conversation_id = ''
             ORDER BY
                 CASE WHEN status != 'CASCADE_RUN_STATUS_IDLE' OR not_fully_idle = 1 THEN 0 ELSE 1 END,
                 last_modified_time DESC
             LIMIT ?",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };

        struct RawRow {
            id: String,
            parent_id: Option<String>,
            title: String,
            status: String,
            nfi: bool,
            killed: bool,
            steps: i64,
            modified_ms: i64,
            workspace: String,
            project: String,
        }

        let mut roots: Vec<RawRow> = root_stmt
            .query_map([MAX_RECENT_ROOTS as i64], |r| {
                let ws_raw: String = r.get(7)?;
                let (ws, proj) = parse_workspace_uris(&ws_raw);
                let mod_str: String = r.get(6)?;
                Ok(RawRow {
                    id: r.get(0)?,
                    parent_id: None,
                    title: r.get::<_, String>(1).unwrap_or_default(),
                    status: r.get::<_, String>(2).unwrap_or_default(),
                    nfi: r.get::<_, i64>(3).unwrap_or(0) != 0,
                    killed: r.get::<_, i64>(4).unwrap_or(0) != 0,
                    steps: r.get::<_, i64>(5).unwrap_or(0),
                    modified_ms: parse_timestamp_ms(&mod_str),
                    workspace: ws,
                    project: proj,
                })
            })
            .ok()
            .map(|iter| iter.filter_map(Result::ok).collect())
            .unwrap_or_default();

        let mut root_ids: HashSet<String> = roots.iter().map(|r| r.id.clone()).collect();

        // Ensure pinned/bookmarked sessions remain resident even when older than MAX_RECENT_ROOTS
        if !pinned_ids.is_empty() {
            if let Ok(mut pin_stmt) = con.prepare(
                "SELECT conversation_id, title, status, not_fully_idle, killed,
                        step_count, last_modified_time, workspace_uris
                 FROM conversation_summaries
                 WHERE conversation_id = ? AND parent_conversation_id = ''",
            ) {
                for pid in pinned_ids {
                    if root_ids.contains(pid) {
                        continue;
                    }
                    if let Ok(row) = pin_stmt.query_row([pid.as_str()], |r| {
                        let ws_raw: String = r.get(7)?;
                        let (ws, proj) = parse_workspace_uris(&ws_raw);
                        let mod_str: String = r.get(6)?;
                        Ok(RawRow {
                            id: r.get(0)?,
                            parent_id: None,
                            title: r.get::<_, String>(1).unwrap_or_default(),
                            status: r.get::<_, String>(2).unwrap_or_default(),
                            nfi: r.get::<_, i64>(3).unwrap_or(0) != 0,
                            killed: r.get::<_, i64>(4).unwrap_or(0) != 0,
                            steps: r.get::<_, i64>(5).unwrap_or(0),
                            modified_ms: parse_timestamp_ms(&mod_str),
                            workspace: ws,
                            project: proj,
                        })
                    }) {
                        root_ids.insert(row.id.clone());
                        roots.push(row);
                    }
                }
            }
        }

        // Fetch child sub-agents for those roots
        let mut child_stmt = match con.prepare(
            "SELECT conversation_id, parent_conversation_id, title, status, not_fully_idle, killed,
                    step_count, last_modified_time, workspace_uris
             FROM conversation_summaries
             WHERE parent_conversation_id != ''
             ORDER BY last_modified_time DESC
             LIMIT 120",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };

        let mut children_by_parent: HashMap<String, Vec<RawRow>> = HashMap::new();
        if let Ok(iter) = child_stmt.query_map([], |r| {
            let parent_id: String = r.get(1)?;
            let ws_raw: String = r.get(8)?;
            let (ws, proj) = parse_workspace_uris(&ws_raw);
            let mod_str: String = r.get(7)?;
            Ok(RawRow {
                id: r.get(0)?,
                parent_id: Some(parent_id),
                title: r.get::<_, String>(2).unwrap_or_default(),
                status: r.get::<_, String>(3).unwrap_or_default(),
                nfi: r.get::<_, i64>(4).unwrap_or(0) != 0,
                killed: r.get::<_, i64>(5).unwrap_or(0) != 0,
                steps: r.get::<_, i64>(6).unwrap_or(0),
                modified_ms: parse_timestamp_ms(&mod_str),
                workspace: ws,
                project: proj,
            })
        }) {
            for child in iter.filter_map(Result::ok) {
                if let Some(ref pid) = child.parent_id {
                    if root_ids.contains(pid) {
                        children_by_parent
                            .entry(pid.clone())
                            .or_default()
                            .push(child);
                    }
                }
            }
        }

        let mut dismissed_at = self
            .dismissed_at
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut latest_modified = self
            .latest_modified
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut meta_cache = self
            .cached_meta
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        let mut items = Vec::new();

        for row in roots {
            let kids = children_by_parent.remove(&row.id).unwrap_or_default();
            let active_kids = kids
                .iter()
                .filter(|k| k.status != "CASCADE_RUN_STATUS_IDLE" || k.nfi)
                .count();
            let total_kids = kids.len();

            // Pre-classify active child sub-agents so any child awaiting user input bubbles up to its parent.
            let mut child_states: Vec<(SessionState, Option<String>)> =
                Vec::with_capacity(kids.len());
            let mut attention_kids = 0usize;
            for k in &kids {
                let k_busy = k.status != "CASCADE_RUN_STATUS_IDLE" || k.nfi;
                let (k_state, k_detail) = if k.killed {
                    (SessionState::Error, Some("已中止".to_string()))
                } else if k_busy {
                    let k_hint = inspect_transcript_tail(&k.id);
                    if k.status.to_ascii_uppercase().contains("WAITING")
                        || k_hint.any_waiting_status
                        || k_hint.waiting_user_question
                    {
                        attention_kids += 1;
                        (SessionState::Attention, Some("子代理等待确认".to_string()))
                    } else {
                        (SessionState::Running, Some("子代理执行中".to_string()))
                    }
                } else {
                    (SessionState::Idle, None)
                };
                child_states.push((k_state, k_detail));
            }

            latest_modified.insert(row.id.clone(), row.modified_ms);

            let ann = read_conversation_annotation(&row.id);

            // If this session advanced after manual dismissal, clear the dismissal automatically.
            let manually_dismissed = match dismissed_at.get(&row.id).copied() {
                Some(ts) if row.modified_ms <= ts => true,
                Some(_) => {
                    dismissed_at.remove(&row.id);
                    false
                }
                None => false,
            };

            let is_live_busy = row.status != "CASCADE_RUN_STATUS_IDLE" || row.nfi || active_kids > 0;
            if is_live_busy {
                dismissed_at.remove(&row.id);
            }

            let is_unread = !ann.archived
                && !row.killed
                && !is_live_busy
                && !manually_dismissed
                && (ann.marked_as_unread
                    || match ann.last_user_view_ms {
                        Some(view_ms) => row.modified_ms > view_ms + UNREAD_TIME_TOLERANCE_MS,
                        None => row.steps > 0,
                    });

            let (state, detail) = classify_antigravity_row(
                &row.id,
                &row.status,
                row.nfi,
                row.killed,
                active_kids,
                attention_kids,
                is_unread,
                ann.marked_as_unread,
            );

            // Prefer user-renamed title from annotations/<id>.pbtxt over older DB title
            let effective_title = ann
                .title
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| row.title.clone());
            let title = if effective_title.trim().is_empty() {
                "(未命名会话)".to_string()
            } else {
                effective_title
            };
            meta_cache.insert(row.id.clone(), (title.clone(), row.project.clone()));

            items.push(SessionItem {
                uid: format!("antigravity:{}", row.id),
                agent: AgentKind::Antigravity,
                session_id: row.id.clone(),
                parent_id: None,
                title,
                workspace: row.workspace.clone(),
                project_name: row.project.clone(),
                state,
                state_detail: detail,
                updated_at: row.modified_ms,
                can_jump_exact: app_running,
                app_running,
                step_count: Some(row.steps),
                subagent_count: total_kids,
                active_subagent_count: active_kids,
                pinned: false,
                tags: Vec::new(),
            });

            // Include child sub-agents (active ones always, plus recent completed ones up to 5)
            for (idx, (k, (k_state, k_detail))) in
                kids.into_iter().zip(child_states.into_iter()).enumerate()
            {
                let k_busy = k.status != "CASCADE_RUN_STATUS_IDLE" || k.nfi;
                if !k_busy && idx >= 4 {
                    continue;
                }
                let k_title = if k.title.trim().is_empty() {
                    format!("子任务 {}", &k.id[..k.id.len().min(6)])
                } else {
                    k.title
                };
                items.push(SessionItem {
                    uid: format!("antigravity:{}", k.id),
                    agent: AgentKind::Antigravity,
                    session_id: k.id,
                    parent_id: Some(row.id.clone()),
                    title: k_title,
                    workspace: if k.workspace.is_empty() {
                        row.workspace.clone()
                    } else {
                        k.workspace
                    },
                    project_name: if k.project.is_empty() {
                        row.project.clone()
                    } else {
                        k.project
                    },
                    state: k_state,
                    state_detail: k_detail,
                    updated_at: k.modified_ms,
                    can_jump_exact: false,
                    app_running,
                    step_count: Some(k.steps),
                    subagent_count: 0,
                    active_subagent_count: 0,
                    pinned: false,
                    tags: Vec::new(),
                });
            }
        }

        items
    }

    pub fn lookup_meta(&self, session_id: &str) -> (String, String) {
        if let Ok(guard) = self.cached_meta.lock() {
            if let Some(pair) = guard.get(session_id) {
                return pair.clone();
            }
        }
        let ann_title = read_conversation_annotation(session_id)
            .title
            .filter(|t| !t.trim().is_empty());
        // Fallback direct DB query
        let db = Self::db_path();
        if let Ok(con) = Connection::open_with_flags(
            &db,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        ) {
            if let Ok((title, ws_raw)) = con.query_row(
                "SELECT title, workspace_uris FROM conversation_summaries WHERE conversation_id = ?",
                [session_id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            ) {
                let (_, proj) = parse_workspace_uris(&ws_raw);
                return (ann_title.unwrap_or(title), proj);
            }
        }
        (ann_title.unwrap_or_default(), String::new())
    }

    pub async fn jump(&self, session_id: &str) -> JumpOutcome {
        let (title, project) = self.lookup_meta(session_id);
        let cid = session_id.to_string();
        let outcome = tokio::task::spawn_blocking(move || jump_antigravity_session(&cid, &title, &project))
            .await
            .unwrap_or_else(|e| JumpOutcome {
                ok: false,
                tier: "internal_error".to_string(),
                verified: false,
                elapsed_ms: 0,
                message: format!("跳转线程异常：{e}"),
                app_not_running: false,
            });
        if outcome.ok {
            self.mark_read(session_id);
        }
        outcome
    }

    pub fn launch_app() -> Result<(), String> {
        let exe = dirs::data_local_dir()
            .unwrap_or_default()
            .join("Programs")
            .join("antigravity")
            .join("Antigravity.exe");
        if !exe.exists() {
            return Err(format!("未找到 Antigravity 可执行文件：{}", exe.display()));
        }
        Command::new(&exe)
            .spawn()
            .map_err(|e| format!("启动 Antigravity 失败：{e}"))?;
        Ok(())
    }
}

fn is_interactive_user_tool(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "ask_question" | "ask_user_question" | "request_user_input" | "confirm_action"
    )
}

fn classify_antigravity_row(
    conv_id: &str,
    db_status: &str,
    nfi: bool,
    killed: bool,
    active_kids: usize,
    attention_kids: usize,
    is_unread_done: bool,
    explicitly_marked_unread: bool,
) -> (SessionState, Option<String>) {
    let is_running = db_status != "CASCADE_RUN_STATUS_IDLE";
    let hint = if !killed && (is_running || nfi || active_kids > 0) {
        inspect_transcript_tail(conv_id)
    } else {
        TranscriptHint::default()
    };
    classify_antigravity_with_hint(
        db_status,
        nfi,
        killed,
        active_kids,
        attention_kids,
        is_unread_done,
        explicitly_marked_unread,
        &hint,
    )
}

#[allow(clippy::too_many_arguments)]
fn classify_antigravity_with_hint(
    db_status: &str,
    nfi: bool,
    killed: bool,
    active_kids: usize,
    attention_kids: usize,
    is_unread_done: bool,
    explicitly_marked_unread: bool,
    hint: &TranscriptHint,
) -> (SessionState, Option<String>) {
    if killed {
        return (SessionState::Error, Some("已中止".to_string()));
    }
    let is_running = db_status != "CASCADE_RUN_STATUS_IDLE";
    if is_running || nfi || active_kids > 0 {
        let st_upper = db_status.to_ascii_uppercase();
        let tr_upper = hint.last_status.to_ascii_uppercase();
        if st_upper.contains("WAITING")
            || tr_upper.contains("WAITING")
            || hint.any_waiting_status
            || hint.waiting_user_question
        {
            return (SessionState::Attention, Some("等待你回答问题".to_string()));
        }
        if attention_kids > 0 {
            return (
                SessionState::Attention,
                Some("子任务等待你确认".to_string()),
            );
        }
        if !is_running && active_kids > 0 {
            return (
                SessionState::Running,
                Some(format!("{active_kids} 个子任务运行中")),
            );
        }
        if hint.after_generic_count < hint.active_turn_tools.len() {
            if let Some(tool) = hint
                .active_turn_tools
                .get(hint.after_generic_count)
                .or_else(|| hint.active_turn_tools.last())
            {
                return (SessionState::Running, Some(format!("执行中 · {tool}")));
            }
        }
        let last_type_upper = hint.last_type.to_ascii_uppercase();
        if !hint.active_turn_tools.is_empty()
            || matches!(
                last_type_upper.as_str(),
                "GENERIC" | "USER_INPUT" | "SYSTEM_MESSAGE"
            )
        {
            return (SessionState::Running, Some("思考中".to_string()));
        }
        return (SessionState::Running, Some("运行中".to_string()));
    }
    if is_unread_done {
        let label = if explicitly_marked_unread {
            "标为未读"
        } else {
            "已完成未读"
        };
        return (SessionState::Done, Some(label.to_string()));
    }
    (SessionState::Idle, None)
}

fn read_conversation_annotation(conv_id: &str) -> ConversationAnnotation {
    let path = AntigravityAdapter::annotations_dir().join(format!("{conv_id}.pbtxt"));
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return ConversationAnnotation::default();
    };
    parse_annotation_pbtxt(&raw)
}

fn parse_annotation_pbtxt(raw: &str) -> ConversationAnnotation {
    let mut ann = ConversationAnnotation::default();
    ann.archived = raw.contains("archived:true") || raw.contains("archived: true");
    ann.marked_as_unread =
        raw.contains("marked_as_unread:true") || raw.contains("marked_as_unread: true");

    if let Some(start) = raw.find("last_user_view_time:") {
        let slice = &raw[start..];
        if let Some(open) = slice.find('{') {
            if let Some(close) = slice[open..].find('}') {
                let inner = &slice[open + 1..open + close];
                let secs = extract_pb_int(inner, "seconds:").unwrap_or(0);
                let nanos = extract_pb_int(inner, "nanos:").unwrap_or(0);
                if secs > 0 {
                    ann.last_user_view_ms = Some(secs * 1000 + nanos / 1_000_000);
                }
            }
        }
    }

    if let Some(t) = extract_pb_string(raw, "title:") {
        if !t.trim().is_empty() {
            ann.title = Some(t);
        }
    }
    ann
}

fn extract_pb_int(s: &str, key: &str) -> Option<i64> {
    let pos = s.find(key)?;
    let rest = s[pos + key.len()..].trim_start();
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<i64>().ok()
}

fn extract_pb_string(s: &str, key: &str) -> Option<String> {
    let pos = s.find(key)?;
    let rest = s[pos + key.len()..].trim_start();
    let rest = rest.strip_prefix('"')?;
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len().min(128));
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' {
            break;
        }
        if b == b'\\' && i + 1 < bytes.len() {
            let next = bytes[i + 1];
            match next {
                b'"' => {
                    out.push(b'"');
                    i += 2;
                }
                b'\\' => {
                    out.push(b'\\');
                    i += 2;
                }
                b'n' => {
                    out.push(b'\n');
                    i += 2;
                }
                b't' => {
                    out.push(b'\t');
                    i += 2;
                }
                b'0'..=b'7' if i + 3 < bytes.len() => {
                    if let Ok(oct) =
                        u8::from_str_radix(&String::from_utf8_lossy(&bytes[i + 1..i + 4]), 8)
                    {
                        out.push(oct);
                        i += 4;
                    } else {
                        out.push(next);
                        i += 2;
                    }
                }
                _ => {
                    out.push(next);
                    i += 2;
                }
            }
        } else {
            out.push(b);
            i += 1;
        }
    }
    Some(String::from_utf8_lossy(&out).to_string())
}

fn inspect_transcript_tail(conv_id: &str) -> TranscriptHint {
    let path = AntigravityAdapter::base_dir()
        .join("brain")
        .join(conv_id)
        .join(".system_generated")
        .join("logs")
        .join("transcript.jsonl");
    let Ok(mut file) = File::open(&path) else {
        return TranscriptHint::default();
    };
    let Ok(meta) = file.metadata() else {
        return TranscriptHint::default();
    };
    let len = meta.len();
    let seek_to = len.saturating_sub(TRANSCRIPT_TAIL_BYTES);
    if file.seek(SeekFrom::Start(seek_to)).is_err() {
        return TranscriptHint::default();
    }
    let mut raw = Vec::with_capacity((len - seek_to) as usize);
    if file.read_to_end(&mut raw).is_err() {
        return TranscriptHint::default();
    }
    parse_transcript_bytes(&raw, seek_to > 0)
}

fn parse_transcript_bytes(raw: &[u8], started_mid_file: bool) -> TranscriptHint {
    // When seeking into the middle of a large UTF-8 JSONL file, skip up to the first newline
    // so we never fail on split multi-byte Chinese characters or partial JSON lines.
    let slice = if started_mid_file {
        match raw.iter().position(|&b| b == b'\n') {
            Some(pos) => &raw[pos + 1..],
            None => raw,
        }
    } else {
        raw
    };
    let text = String::from_utf8_lossy(slice);
    let parsed: Vec<serde_json::Value> = text
        .lines()
        .filter_map(|l| {
            let trimmed = l.trim();
            if trimmed.starts_with('{') {
                serde_json::from_str(trimmed).ok()
            } else {
                None
            }
        })
        .collect();
    parse_transcript_values(&parsed)
}

fn parse_transcript_values(parsed: &[serde_json::Value]) -> TranscriptHint {
    let mut hint = TranscriptHint::default();
    let Some(last) = parsed.last() else {
        return hint;
    };
    hint.last_type = last
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    hint.last_status = last
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();

    for item in parsed.iter().rev() {
        let tp = item
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_ascii_uppercase();
        let st = item
            .get("status")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_ascii_uppercase();
        if st.contains("WAITING") {
            hint.any_waiting_status = true;
        }
        if tp == "GENERIC" {
            hint.after_generic_count += 1;
            continue;
        }
        if tp == "PLANNER_RESPONSE" {
            if let Some(arr) = item.get("tool_calls").and_then(|v| v.as_array()) {
                hint.active_turn_tools = arr
                    .iter()
                    .filter_map(|tc| {
                        tc.get("name")
                            .or_else(|| tc.get("tool_name"))
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string())
                    })
                    .collect();
            }
            if hint
                .active_turn_tools
                .iter()
                .any(|t| is_interactive_user_tool(t))
                && hint.after_generic_count < hint.active_turn_tools.len()
            {
                hint.waiting_user_question = true;
            }
            break;
        }
        // Any other turn boundary (USER_INPUT / SYSTEM_MESSAGE / CHECKPOINT / ERROR_MESSAGE)
        // means the previous PLANNER_RESPONSE turn has already concluded.
        break;
    }

    hint
}

fn parse_workspace_uris(raw: &str) -> (String, String) {
    if let Ok(uris) = serde_json::from_str::<Vec<String>>(raw) {
        if let Some(first) = uris.first() {
            let path = decode_file_uri(first);
            let proj = basename_from_path(&path);
            return (path, proj);
        }
    }
    (String::new(), String::new())
}

fn parse_timestamp_ms(raw: &str) -> i64 {
    if raw.is_empty() {
        return 0;
    }
    // Antigravity SQLite stores e.g. "2026-12-18 02:48:53.123456+00:00"
    let normalized = if raw.contains(' ') && !raw.contains('T') {
        raw.replacen(' ', "T", 1)
    } else {
        raw.to_string()
    };
    DateTime::parse_from_rfc3339(&normalized)
        .map(|dt| dt.timestamp_millis())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_percent_encoded_chinese_workspace_uri() {
        let raw = r#"["file:///d%3A/work/%E7%A4%BA%E4%BE%8B%E9%A1%B9%E7%9B%AE"]"#;
        let (ws, proj) = parse_workspace_uris(raw);
        assert_eq!(ws, r"d:\work\示例项目");
        assert_eq!(proj, "示例项目");
    }

    #[test]
    fn parses_antigravity_sqlite_timestamp() {
        let ms = parse_timestamp_ms("2026-12-18 02:48:53.123456+00:00");
        assert!(ms > 1_700_000_000_000);
    }

    #[test]
    fn parses_annotation_pbtxt_view_time_and_title() {
        let sample = r#"title:"编码智能体全局监控" last_user_view_time:{seconds:1797582180 nanos:990000000} marked_as_unread:true"#;
        let ann = parse_annotation_pbtxt(sample);
        assert_eq!(ann.title.as_deref(), Some("编码智能体全局监控"));
        assert_eq!(ann.last_user_view_ms, Some(1_797_582_180_990));
        assert!(ann.marked_as_unread);
        assert!(!ann.archived);
    }

    #[test]
    fn detects_pending_ask_question_when_planner_response_is_done() {
        let jsonl = concat!(
            r#"{"step_index":35,"type":"GENERIC","status":"DONE"}"#,
            "\n",
            r#"{"step_index":36,"type":"PLANNER_RESPONSE","status":"DONE","tool_calls":[{"name":"ask_question"}]}"#,
            "\n"
        );
        let hint = parse_transcript_bytes(jsonl.as_bytes(), false);
        assert!(hint.waiting_user_question);
        let (state, detail) = classify_antigravity_with_hint(
            "CASCADE_RUN_STATUS_RUNNING",
            true,
            false,
            0,
            0,
            false,
            false,
            &hint,
        );
        assert_eq!(state, SessionState::Attention);
        assert_eq!(detail.as_deref(), Some("等待你回答问题"));
    }

    #[test]
    fn detects_pending_ask_question_after_parallel_tool_completes() {
        let jsonl = concat!(
            r#"{"step_index":10,"type":"PLANNER_RESPONSE","status":"DONE","tool_calls":[{"name":"update_focus"},{"name":"ask_question"}]}"#,
            "\n",
            r#"{"step_index":11,"type":"GENERIC","status":"DONE"}"#,
            "\n"
        );
        let hint = parse_transcript_bytes(jsonl.as_bytes(), false);
        assert!(hint.waiting_user_question);
        let (state, _) = classify_antigravity_with_hint(
            "CASCADE_RUN_STATUS_RUNNING",
            true,
            false,
            0,
            0,
            false,
            false,
            &hint,
        );
        assert_eq!(state, SessionState::Attention);
    }

    #[test]
    fn clears_attention_once_ask_question_result_is_written() {
        let jsonl = concat!(
            r#"{"step_index":36,"type":"PLANNER_RESPONSE","status":"DONE","tool_calls":[{"name":"ask_question"}]}"#,
            "\n",
            r#"{"step_index":37,"type":"GENERIC","status":"DONE","content":"A1: yes"}"#,
            "\n"
        );
        let hint = parse_transcript_bytes(jsonl.as_bytes(), false);
        assert!(!hint.waiting_user_question);
        let (state, detail) = classify_antigravity_with_hint(
            "CASCADE_RUN_STATUS_RUNNING",
            true,
            false,
            0,
            0,
            false,
            false,
            &hint,
        );
        assert_eq!(state, SessionState::Running);
        assert_eq!(detail.as_deref(), Some("思考中"));
    }

    #[test]
    fn handles_mid_utf8_tail_slice_without_failing() {
        // Start with invalid UTF-8 continuation bytes simulating a seek inside a Chinese char.
        let mut raw: Vec<u8> = vec![0xE4, 0xB8, 0xAD][1..].to_vec();
        raw.extend_from_slice(b"truncated\"}\n");
        raw.extend_from_slice(
            br#"{"step_index":99,"type":"PLANNER_RESPONSE","status":"DONE","tool_calls":[{"name":"ask_question"}]}"#,
        );
        let hint = parse_transcript_bytes(&raw, true);
        assert!(hint.waiting_user_question);
    }

    #[test]
    fn bubbles_child_attention_to_parent() {
        let hint = TranscriptHint::default();
        let (state, detail) = classify_antigravity_with_hint(
            "CASCADE_RUN_STATUS_IDLE",
            true,
            false,
            1,
            1,
            false,
            false,
            &hint,
        );
        assert_eq!(state, SessionState::Attention);
        assert_eq!(detail.as_deref(), Some("子任务等待你确认"));
    }

    #[test]
    fn snapshot_reads_local_db_without_locking() {
        let adapter = AntigravityAdapter::new();
        let items = adapter.snapshot(&HashSet::new());
        if AntigravityAdapter::db_exists() {
            assert!(!items.is_empty(), "expected local Antigravity sessions");
        }
    }
}
