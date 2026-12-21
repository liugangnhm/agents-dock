use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentKind {
    Antigravity,
    Dsh,
    // Reserved for Phase 2 terminal adapters:
    ClaudeCode,
    Codex,
    Kimi,
    Terminal,
}

impl AgentKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Antigravity => "antigravity",
            Self::Dsh => "dsh",
            Self::ClaudeCode => "claude_code",
            Self::Codex => "codex",
            Self::Kimi => "kimi",
            Self::Terminal => "terminal",
        }
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Antigravity => "Antigravity",
            Self::Dsh => "DSH",
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex",
            Self::Kimi => "Kimi",
            Self::Terminal => "Terminal",
        }
    }

    pub fn exe_name(&self) -> Option<&'static str> {
        match self {
            Self::Antigravity => Some("Antigravity.exe"),
            Self::Dsh => Some("DeepSeek Harness.exe"),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    Attention,
    Error,
    Running,
    Done,
    Idle,
}

impl SessionState {
    pub fn priority_rank(&self) -> u8 {
        match self {
            Self::Attention => 0,
            Self::Error => 1,
            Self::Running => 2,
            Self::Done => 3,
            Self::Idle => 4,
        }
    }

    pub fn label_zh(&self) -> &'static str {
        match self {
            Self::Attention => "待处理",
            Self::Error => "异常",
            Self::Running => "运行中",
            Self::Done => "已完成",
            Self::Idle => "空闲",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionItem {
    pub uid: String,
    pub agent: AgentKind,
    pub session_id: String,
    pub parent_id: Option<String>,
    pub title: String,
    pub workspace: String,
    pub project_name: String,
    pub state: SessionState,
    pub state_detail: Option<String>,
    pub updated_at: i64,
    pub can_jump_exact: bool,
    pub app_running: bool,
    pub step_count: Option<i64>,
    pub subagent_count: usize,
    pub active_subagent_count: usize,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StateCounts {
    pub attention: usize,
    pub error: usize,
    pub running: usize,
    pub done: usize,
    pub idle: usize,
    pub total: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JumpOutcome {
    pub ok: bool,
    pub tier: String,
    pub verified: bool,
    pub elapsed_ms: u64,
    pub message: String,
    pub app_not_running: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeDiagnostics {
    pub loopback_port: u16,
    pub dsh_app_running: bool,
    pub dsh_bridge_connected: bool,
    pub dsh_client_count: usize,
    pub dsh_last_snapshot_at: i64,
    pub dsh_plugin_install_cmd: String,
    pub antigravity_app_running: bool,
    pub antigravity_db_found: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlertEvent {
    pub id: String,
    pub uid: String,
    pub agent: AgentKind,
    pub session_id: String,
    pub title: String,
    pub state: SessionState,
    pub message: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockSnapshot {
    pub sessions: Vec<SessionItem>,
    pub counts: StateCounts,
    pub diagnostics: BridgeDiagnostics,
    pub generated_at: i64,
    pub last_alert: Option<AlertEvent>,
    #[serde(default)]
    pub all_tags: Vec<String>,
}

pub const DEFAULT_PANEL_WIDTH: f64 = 404.0;
pub const DEFAULT_PANEL_HEIGHT: f64 = 560.0;
pub const PANEL_MIN_WIDTH: f64 = 320.0;
pub const PANEL_MIN_HEIGHT: f64 = 340.0;
pub const PANEL_MAX_WIDTH: f64 = 960.0;
pub const PANEL_MAX_HEIGHT: f64 = 1200.0;
pub const DEFAULT_WINDOW_OPACITY: f64 = 0.95;
pub const MIN_WINDOW_OPACITY: f64 = 0.30;
pub const MAX_WINDOW_OPACITY: f64 = 1.00;
pub const DEFAULT_BORDER_WIDTH: f64 = 3.0;
pub const MIN_BORDER_WIDTH: f64 = 0.0;
pub const MAX_BORDER_WIDTH: f64 = 6.0;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DockSettings {
    pub theme: String,
    pub global_hotkey: String,
    pub notifications_enabled: bool,
    pub autostart_enabled: bool,
    pub auto_collapse_after_jump: bool,
    pub pinned_expanded: bool,
    pub always_on_top: bool,
    pub show_subagents: bool,
    pub window_mode: String,
    pub window_opacity: f64,
    pub border_width: f64,
    pub panel_width: f64,
    pub panel_height: f64,
    pub window_x: Option<i32>,
    pub window_y: Option<i32>,
}

impl Default for DockSettings {
    fn default() -> Self {
        Self {
            theme: "dark".to_string(),
            global_hotkey: "Alt+Shift+D".to_string(),
            notifications_enabled: true,
            autostart_enabled: false,
            auto_collapse_after_jump: true,
            pinned_expanded: false,
            always_on_top: true,
            show_subagents: false,
            window_mode: "panel".to_string(),
            window_opacity: DEFAULT_WINDOW_OPACITY,
            border_width: DEFAULT_BORDER_WIDTH,
            panel_width: DEFAULT_PANEL_WIDTH,
            panel_height: DEFAULT_PANEL_HEIGHT,
            window_x: None,
            window_y: None,
        }
    }
}

impl DockSettings {
    pub fn sanitized(mut self) -> Self {
        if !self.window_opacity.is_finite() {
            self.window_opacity = DEFAULT_WINDOW_OPACITY;
        }
        self.window_opacity =
            (self.window_opacity.clamp(MIN_WINDOW_OPACITY, MAX_WINDOW_OPACITY) * 100.0).round()
                / 100.0;

        if !self.border_width.is_finite() {
            self.border_width = DEFAULT_BORDER_WIDTH;
        }
        self.border_width = self
            .border_width
            .clamp(MIN_BORDER_WIDTH, MAX_BORDER_WIDTH)
            .round();

        if !self.panel_width.is_finite() {
            self.panel_width = DEFAULT_PANEL_WIDTH;
        }
        self.panel_width = self
            .panel_width
            .clamp(PANEL_MIN_WIDTH, PANEL_MAX_WIDTH)
            .round();

        if !self.panel_height.is_finite() {
            self.panel_height = DEFAULT_PANEL_HEIGHT;
        }
        self.panel_height = self
            .panel_height
            .clamp(PANEL_MIN_HEIGHT, PANEL_MAX_HEIGHT)
            .round();

        if self.window_mode != "capsule" {
            self.window_mode = "panel".to_string();
        }
        // Discard obviously invalid minimized sentinel coordinates (e.g. -32000 on Windows)
        if let (Some(x), Some(y)) = (self.window_x, self.window_y) {
            if x <= -10_000 || y <= -10_000 || x >= 50_000 || y >= 50_000 {
                self.window_x = None;
                self.window_y = None;
            }
        } else {
            self.window_x = None;
            self.window_y = None;
        }
        self
    }
}
