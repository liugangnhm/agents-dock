export type AgentKind = 'antigravity' | 'dsh' | 'claude_code' | 'codex' | 'kimi' | 'terminal';

export type SessionState = 'attention' | 'error' | 'running' | 'done' | 'idle';

export interface SessionItem {
  uid: string;
  agent: AgentKind;
  sessionId: string;
  parentId: string | null;
  title: string;
  workspace: string;
  projectName: string;
  state: SessionState;
  stateDetail: string | null;
  updatedAt: number;
  canJumpExact: boolean;
  appRunning: boolean;
  stepCount: number | null;
  subagentCount: number;
  activeSubagentCount: number;
  pinned: boolean;
  tags: string[];
}

export interface StateCounts {
  attention: number;
  error: number;
  running: number;
  done: number;
  idle: number;
  total: number;
}

export interface BridgeDiagnostics {
  loopbackPort: number;
  dshAppRunning: boolean;
  dshBridgeConnected: boolean;
  dshClientCount: number;
  dshLastSnapshotAt: number;
  dshPluginInstallCmd: string;
  antigravityAppRunning: boolean;
  antigravityDbFound: boolean;
}

export interface AlertEvent {
  id: string;
  uid: string;
  agent: AgentKind;
  sessionId: string;
  title: string;
  state: SessionState;
  message: string;
  createdAt: number;
}

export interface DockSnapshot {
  sessions: SessionItem[];
  counts: StateCounts;
  diagnostics: BridgeDiagnostics;
  generatedAt: number;
  lastAlert: AlertEvent | null;
  allTags: string[];
}

export interface JumpOutcome {
  ok: boolean;
  tier: string;
  verified: boolean;
  elapsedMs: number;
  message: string;
  appNotRunning: boolean;
}

export interface DockSettings {
  theme: 'dark' | 'light' | 'system' | string;
  globalHotkey: string;
  notificationsEnabled: boolean;
  autostartEnabled: boolean;
  autoCollapseAfterJump: boolean;
  pinnedExpanded: boolean;
  alwaysOnTop: boolean;
  showSubagents: boolean;
  windowMode: 'capsule' | 'panel' | string;
  windowOpacity: number;
  borderWidth: number;
  panelWidth: number;
  panelHeight: number;
  windowX: number | null;
  windowY: number | null;
}

export const STATE_LABELS: Record<SessionState, string> = {
  attention: '待处理',
  error: '异常',
  running: '运行中',
  done: '已完成',
  idle: '空闲',
};

export const AGENT_LABELS: Record<AgentKind, string> = {
  antigravity: 'AGY',
  dsh: 'DSH',
  claude_code: 'CC',
  codex: 'Codex',
  kimi: 'Kimi',
  terminal: 'Term',
};

export function tagColorIndex(tag: string): number {
  let hash = 0;
  const s = tag.toLowerCase();
  for (let i = 0; i < s.length; i += 1) {
    hash = (hash * 31 + s.charCodeAt(i)) >>> 0;
  }
  return hash % 6;
}

export function formatRelativeTime(tsMs: number): string {
  if (!tsMs || tsMs <= 0) return '';
  const diffSec = Math.max(0, Math.floor((Date.now() - tsMs) / 1000));
  if (diffSec < 60) return '刚刚';
  if (diffSec < 3600) return `${Math.floor(diffSec / 60)}m`;
  if (diffSec < 86400) return `${Math.floor(diffSec / 3600)}h`;
  return `${Math.floor(diffSec / 86400)}d`;
}
