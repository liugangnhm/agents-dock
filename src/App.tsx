import { useCallback, useEffect, useMemo, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWindow } from '@tauri-apps/api/window';
import {
  ArrowLeft,
  Check,
  Copy,
  FolderOpen,
  Minimize2,
  Pin,
  Play,
  RefreshCw,
  Search,
  Settings,
  Terminal,
  X,
} from 'lucide-react';
import { CapsuleView } from './components/CapsuleView';
import { SessionRow } from './components/SessionRow';
import { SettingsView } from './components/SettingsView';
import type {
  AgentKind,
  DockSettings,
  DockSnapshot,
  JumpOutcome,
  SessionItem,
} from './types';

const DEFAULT_SETTINGS: DockSettings = {
  theme: 'dark',
  globalHotkey: 'Alt+Shift+D',
  notificationsEnabled: true,
  autostartEnabled: false,
  autoCollapseAfterJump: true,
  pinnedExpanded: false,
  alwaysOnTop: true,
  windowMode: 'panel',
};

export function App() {
  const [snapshot, setSnapshot] = useState<DockSnapshot | null>(null);
  const [settings, setSettings] = useState<DockSettings>(DEFAULT_SETTINGS);
  const [mode, setMode] = useState<'capsule' | 'panel'>('panel');
  const [showSettings, setShowSettings] = useState(false);
  const [filterView, setFilterView] = useState<'active' | 'all'>('active');
  const [agentFilter, setAgentFilter] = useState<'all' | 'antigravity' | 'dsh'>('all');
  const [query, setQuery] = useState('');
  const [expandedParents, setExpandedParents] = useState<Map<string, boolean>>(() => new Map());
  const [toast, setToast] = useState<{ text: string; warn?: boolean; launchAgent?: AgentKind } | null>(null);
  const [ctxMenu, setCtxMenu] = useState<{ x: number; y: number; item: SessionItem } | null>(null);
  const [refreshing, setRefreshing] = useState(false);

  const showToast = useCallback((text: string, warn = false, launchAgent?: AgentKind) => {
    setToast({ text, warn, launchAgent });
  }, []);

  useEffect(() => {
    if (!toast) return;
    const t = setTimeout(() => setToast(null), 5000);
    return () => clearTimeout(t);
  }, [toast]);

  // Apply theme attribute
  useEffect(() => {
    const applyTheme = () => {
      let resolved = settings.theme;
      if (resolved === 'system') {
        resolved = window.matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark';
      }
      document.documentElement.setAttribute('data-theme', resolved);
    };
    applyTheme();
    const mq = window.matchMedia('(prefers-color-scheme: light)');
    mq.addEventListener('change', applyTheme);
    return () => mq.removeEventListener('change', applyTheme);
  }, [settings.theme]);

  // Initial load & live event subscriptions
  useEffect(() => {
    let alive = true;
    (async () => {
      try {
        const [snap, cfg] = await Promise.all([
          invoke<DockSnapshot>('get_snapshot'),
          invoke<DockSettings>('get_settings'),
        ]);
        if (!alive) return;
        setSnapshot(snap);
        setSettings(cfg);
        setMode(cfg.windowMode === 'capsule' ? 'capsule' : 'panel');
      } catch (err) {
        console.error('init failed', err);
      }
    })();

    const unlistenSnap = listen<DockSnapshot>('dock:snapshot', (ev) => {
      if (alive) setSnapshot(ev.payload);
    });
    const unlistenMode = listen<string>('dock:mode-changed', (ev) => {
      if (!alive) return;
      setMode(ev.payload === 'capsule' ? 'capsule' : 'panel');
      if (ev.payload === 'capsule') setShowSettings(false);
    });

    const closeCtx = () => setCtxMenu(null);
    window.addEventListener('click', closeCtx);

    return () => {
      alive = false;
      unlistenSnap.then((u) => u());
      unlistenMode.then((u) => u());
      window.removeEventListener('click', closeCtx);
    };
  }, []);

  const handleStartDrag = () => {
    getCurrentWindow().startDragging().catch(() => {});
  };

  const switchHudMode = useCallback(async (nextMode: 'capsule' | 'panel', pinned?: boolean) => {
    setMode(nextMode);
    if (nextMode === 'capsule') setShowSettings(false);
    try {
      const updated = await invoke<DockSettings>('set_hud_mode', {
        mode: nextMode,
        pinned: pinned ?? null,
      });
      setSettings(updated);
    } catch (err) {
      showToast(`切换模式失败：${String(err)}`, true);
    }
  }, [showToast]);

  const handleSaveSettings = useCallback(async (next: DockSettings) => {
    const saved = await invoke<DockSettings>('update_settings', { settings: next });
    setSettings(saved);
  }, []);

  const handleRefresh = async () => {
    setRefreshing(true);
    try {
      const snap = await invoke<DockSnapshot>('refresh_now');
      setSnapshot(snap);
    } finally {
      setTimeout(() => setRefreshing(false), 260);
    }
  };

  const handleJump = useCallback(
    async (item: SessionItem) => {
      // Child sub-agents jump to their parent session
      const targetId = item.parentId ?? item.sessionId;
      try {
        const res = await invoke<JumpOutcome>('jump_to_session', {
          agent: item.agent,
          sessionId: targetId,
        });
        if (res.appNotRunning) {
          showToast(res.message, true, item.agent);
          return;
        }
        const isFallbackOnly = !res.verified && res.tier === 'fallback_window_only';
        showToast(res.message, isFallbackOnly);
        if (res.ok && !isFallbackOnly && settings.autoCollapseAfterJump && !settings.pinnedExpanded) {
          await switchHudMode('capsule');
        }
      } catch (err) {
        showToast(`跳转异常：${String(err)}`, true);
      }
    },
    [settings.autoCollapseAfterJump, settings.pinnedExpanded, showToast, switchHudMode],
  );

  const handleLaunchApp = useCallback(
    async (agent: AgentKind) => {
      try {
        await invoke('launch_agent_app', { agent });
        showToast(`正在启动 ${agent === 'antigravity' ? 'Antigravity' : 'DeepSeek Harness'}...`);
      } catch (err) {
        showToast(String(err), true);
      }
    },
    [showToast],
  );

  const handleMarkRead = async (item: SessionItem) => {
    const snap = await invoke<DockSnapshot>('mark_session_read', { uid: item.uid });
    setSnapshot(snap);
  };

  const handleOpenDir = async (item: SessionItem) => {
    try {
      await invoke('open_workspace_dir', { path: item.workspace });
    } catch (err) {
      showToast(String(err), true);
    }
  };

  const handleCopyId = async (item: SessionItem) => {
    await navigator.clipboard.writeText(item.sessionId);
    showToast(`已复制 ID: ${item.sessionId.slice(0, 12)}…`);
  };

  const handleResumeTerminal = async (item: SessionItem) => {
    try {
      await invoke('resume_in_terminal', {
        agent: item.agent,
        sessionId: item.sessionId,
        workspace: item.workspace,
      });
      showToast('已在终端打开 agy 续接会话');
    } catch (err) {
      showToast(String(err), true);
    }
  };

  const handleHide = () => {
    invoke('hide_to_tray').catch(() => {});
  };

  // Build hierarchical root + children display list
  const displayedTree = useMemo(() => {
    const all = snapshot?.sessions ?? [];
    const q = query.trim().toLowerCase();

    const childrenByParent = new Map<string, SessionItem[]>();
    const roots: SessionItem[] = [];
    for (const s of all) {
      if (agentFilter !== 'all' && s.agent !== agentFilter) continue;
      if (s.parentId) {
        const key = `${s.agent}:${s.parentId}`;
        const list = childrenByParent.get(key) ?? [];
        list.push(s);
        childrenByParent.set(key, list);
      } else {
        roots.push(s);
      }
    }

    const result: Array<{ root: SessionItem; children: SessionItem[] }> = [];
    for (const root of roots) {
      const kids = childrenByParent.get(root.uid) ?? [];
      const activeKids = kids.filter((k) => k.state !== 'idle');

      if (q) {
        const matchesSelf =
          root.title.toLowerCase().includes(q) ||
          root.projectName.toLowerCase().includes(q) ||
          root.sessionId.toLowerCase().includes(q);
        const matchedKids = kids.filter((k) => k.title.toLowerCase().includes(q));
        if (!matchesSelf && matchedKids.length === 0) continue;
        result.push({ root, children: matchesSelf ? kids : matchedKids });
        continue;
      }

      if (filterView === 'active') {
        const rootActive = root.state !== 'idle';
        if (!rootActive && activeKids.length === 0) continue;
        result.push({ root, children: activeKids });
      } else {
        result.push({ root, children: kids });
      }
    }
    return result;
  }, [snapshot, filterView, agentFilter, query]);

  if (mode === 'capsule') {
    return (
      <CapsuleView
        snapshot={snapshot}
        onExpand={() => switchHudMode('panel')}
        onHide={handleHide}
        onStartDrag={handleStartDrag}
      />
    );
  }

  const counts = snapshot?.counts;
  const diag = snapshot?.diagnostics ?? null;
  const alert = snapshot?.lastAlert ?? null;

  return (
    <div className="panel-shell">
      <div className="panel-card">
        {/* Header */}
        <div
          className="panel-header"
          onMouseDown={(e) => {
            if (e.button === 0 && (e.target as HTMLElement).closest('button') === null) {
              handleStartDrag();
            }
          }}
        >
          <div className="brand-row">
            {showSettings ? (
              <button
                type="button"
                className="icon-btn sm"
                onClick={() => setShowSettings(false)}
                title="返回会话列表"
              >
                <ArrowLeft size={14} />
              </button>
            ) : (
              <span
                className={`dot dot-${
                  counts?.attention
                    ? 'attention'
                    : counts?.error
                      ? 'error'
                      : counts?.running
                        ? 'running'
                        : counts?.done
                          ? 'done'
                          : 'idle'
                }`}
              />
            )}
            <span className="brand-title">{showSettings ? '设置与诊断' : 'Agents Dock'}</span>
            {!showSettings && counts && (
              <span className="header-summary">
                {counts.attention > 0 && <span style={{ color: 'var(--state-attention)' }}>待 {counts.attention}</span>}
                {counts.running > 0 && <span style={{ color: 'var(--state-running)' }}>跑 {counts.running}</span>}
                {counts.done > 0 && <span style={{ color: 'var(--state-done)' }}>完 {counts.done}</span>}
              </span>
            )}
          </div>

          <div className="header-actions">
            {!showSettings && (
              <>
                <button
                  type="button"
                  className="icon-btn"
                  onClick={handleRefresh}
                  title="立即刷新"
                >
                  <RefreshCw size={13} style={{ transform: refreshing ? 'rotate(180deg)' : undefined, transition: 'transform 0.25s' }} />
                </button>
                <button
                  type="button"
                  className={`icon-btn${settings.pinnedExpanded ? ' active' : ''}`}
                  onClick={() =>
                    handleSaveSettings({
                      ...settings,
                      pinnedExpanded: !settings.pinnedExpanded,
                    })
                  }
                  title={settings.pinnedExpanded ? '已锁定展开（点击取消锁定）' : '图钉：跳转后保持展开'}
                >
                  <Pin size={13} />
                </button>
                <button
                  type="button"
                  className="icon-btn"
                  onClick={() => switchHudMode('capsule')}
                  title="收起为迷你悬浮胶囊"
                >
                  <Minimize2 size={13} />
                </button>
              </>
            )}
            <button
              type="button"
              className={`icon-btn${showSettings ? ' active' : ''}`}
              onClick={() => setShowSettings((v) => !v)}
              title="设置与桥接诊断"
            >
              <Settings size={13} />
            </button>
            <button
              type="button"
              className="icon-btn"
              onClick={handleHide}
              title="隐藏到系统托盘"
            >
              <X size={14} />
            </button>
          </div>
        </div>

        {showSettings ? (
          <SettingsView
            settings={settings}
            diagnostics={diag}
            onSave={handleSaveSettings}
            onLaunchDsh={() => handleLaunchApp('dsh')}
            onNotify={(m) => showToast(m)}
          />
        ) : (
          <>
            {/* Interactive Alert Banner */}
            {alert && (
              <div className={`alert-banner ${alert.state}`}>
                <span className={`dot dot-${alert.state}`} />
                <span className="alert-msg" title={alert.message}>
                  {alert.message}
                </span>
                <button
                  type="button"
                  className="alert-jump-btn"
                  onClick={() =>
                    handleJump({
                      uid: alert.uid,
                      agent: alert.agent,
                      sessionId: alert.sessionId,
                      parentId: null,
                      title: alert.title,
                      workspace: '',
                      projectName: '',
                      state: alert.state,
                      stateDetail: null,
                      updatedAt: alert.createdAt,
                      canJumpExact: true,
                      appRunning: true,
                      stepCount: null,
                      subagentCount: 0,
                      activeSubagentCount: 0,
                    })
                  }
                >
                  跳转
                </button>
                <button
                  type="button"
                  className="icon-btn sm"
                  onClick={async () => {
                    const snap = await invoke<DockSnapshot>('dismiss_alert');
                    setSnapshot(snap);
                  }}
                  title="忽略提示"
                >
                  <X size={12} />
                </button>
              </div>
            )}

            {/* Filters */}
            <div className="toolbar">
              <div className="filter-row">
                <div className="segmented">
                  <button
                    type="button"
                    className={`seg-btn${filterView === 'active' ? ' active' : ''}`}
                    onClick={() => setFilterView('active')}
                  >
                    活跃
                  </button>
                  <button
                    type="button"
                    className={`seg-btn${filterView === 'all' ? ' active' : ''}`}
                    onClick={() => setFilterView('all')}
                  >
                    全部
                  </button>
                </div>

                <div className="segmented">
                  {(
                    [
                      { id: 'all', label: '全部源' },
                      { id: 'antigravity', label: 'AGY' },
                      { id: 'dsh', label: 'DSH' },
                    ] as const
                  ).map((a) => (
                    <button
                      key={a.id}
                      type="button"
                      className={`seg-btn${agentFilter === a.id ? ' active' : ''}`}
                      onClick={() => setAgentFilter(a.id)}
                    >
                      {a.label}
                    </button>
                  ))}
                </div>
              </div>

              <div className="search-box">
                <Search size={12} />
                <input
                  className="search-input"
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                  placeholder="筛选标题、项目名或会话 ID..."
                />
                {query && (
                  <button
                    type="button"
                    className="icon-btn sm"
                    onClick={() => setQuery('')}
                  >
                    <X size={11} />
                  </button>
                )}
              </div>
            </div>

            {/* Session List */}
            <div className="session-list">
              {displayedTree.length === 0 ? (
                <div className="empty-state">
                  <span>
                    {query
                      ? '没有匹配的会话'
                      : filterView === 'active'
                        ? '当前没有活跃中的 Agent 会话'
                        : '暂无可读取的会话记录'}
                  </span>
                  {filterView === 'active' && !query && (
                    <button
                      type="button"
                      className="empty-link"
                      onClick={() => setFilterView('all')}
                    >
                      查看全部近期会话
                    </button>
                  )}
                </div>
              ) : (
                displayedTree.map(({ root, children }) => {
                  const defaultExpanded = root.activeSubagentCount > 0;
                  const isExpanded = expandedParents.has(root.uid)
                    ? Boolean(expandedParents.get(root.uid))
                    : defaultExpanded;
                  const isCollapsed = !isExpanded;
                  return (
                    <div key={root.uid} style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
                      <SessionRow
                        item={root}
                        hasChildren={children.length > 0}
                        collapsed={isCollapsed}
                        onToggleCollapse={() =>
                          setExpandedParents((prev) => {
                            const next = new Map(prev);
                            next.set(root.uid, isCollapsed);
                            return next;
                          })
                        }
                        onJump={handleJump}
                        onMarkRead={handleMarkRead}
                        onOpenDir={handleOpenDir}
                        onCopyId={handleCopyId}
                        onResumeTerminal={handleResumeTerminal}
                        onLaunchApp={(it) => handleLaunchApp(it.agent)}
                        onContextMenu={(e, it) => {
                          e.preventDefault();
                          setCtxMenu({
                            x: Math.min(e.clientX, window.innerWidth - 170),
                            y: Math.min(e.clientY, window.innerHeight - 150),
                            item: it,
                          });
                        }}
                      />
                      {!isCollapsed &&
                        children.map((kid) => (
                          <SessionRow
                            key={kid.uid}
                            item={kid}
                            isChild
                            onJump={handleJump}
                            onMarkRead={handleMarkRead}
                            onOpenDir={handleOpenDir}
                            onCopyId={handleCopyId}
                            onResumeTerminal={handleResumeTerminal}
                            onLaunchApp={(it) => handleLaunchApp(it.agent)}
                            onContextMenu={(e, it) => {
                              e.preventDefault();
                              setCtxMenu({
                                x: Math.min(e.clientX, window.innerWidth - 170),
                                y: Math.min(e.clientY, window.innerHeight - 150),
                                item: it,
                              });
                            }}
                          />
                        ))}
                    </div>
                  );
                })
              )}
            </div>
          </>
        )}

        {/* Context Menu */}
        {ctxMenu && (
          <div
            className="ctx-menu"
            style={{ left: ctxMenu.x, top: ctxMenu.y }}
            onClick={(e) => e.stopPropagation()}
          >
            {!ctxMenu.item.appRunning && (
              <button
                type="button"
                className="ctx-item"
                onClick={() => {
                  handleLaunchApp(ctxMenu.item.agent);
                  setCtxMenu(null);
                }}
              >
                <Play size={12} /> 启动应用
              </button>
            )}
            {ctxMenu.item.state === 'done' && (
              <button
                type="button"
                className="ctx-item"
                onClick={() => {
                  handleMarkRead(ctxMenu.item);
                  setCtxMenu(null);
                }}
              >
                <Check size={12} /> 标记已读
              </button>
            )}
            {ctxMenu.item.workspace && (
              <button
                type="button"
                className="ctx-item"
                onClick={() => {
                  handleOpenDir(ctxMenu.item);
                  setCtxMenu(null);
                }}
              >
                <FolderOpen size={12} /> 打开工作区目录
              </button>
            )}
            {ctxMenu.item.agent === 'antigravity' && (
              <button
                type="button"
                className="ctx-item"
                onClick={() => {
                  handleResumeTerminal(ctxMenu.item);
                  setCtxMenu(null);
                }}
              >
                <Terminal size={12} /> 用 agy -r 终端续接
              </button>
            )}
            <button
              type="button"
              className="ctx-item"
              onClick={() => {
                handleCopyId(ctxMenu.item);
                setCtxMenu(null);
              }}
            >
              <Copy size={12} /> 复制会话 ID
            </button>
          </div>
        )}

        {/* Footer */}
        <div className="panel-footer">
          {toast && (
            <div className={`toast-strip${toast.warn ? ' warn' : ''}`}>
              <span style={{ flex: 1, minWidth: 0 }}>{toast.text}</span>
              {toast.launchAgent && (
                <button
                  type="button"
                  className="alert-jump-btn"
                  onClick={() => handleLaunchApp(toast.launchAgent!)}
                >
                  启动
                </button>
              )}
            </div>
          )}

          <div className="status-strip">
            <div className="conn-badges">
              <button
                type="button"
                className="conn-item"
                onClick={() => setShowSettings(true)}
                title="Antigravity 状态"
              >
                <span
                  className={`conn-dot ${
                    diag?.antigravityAppRunning
                      ? 'ok'
                      : diag?.antigravityDbFound
                        ? 'warn'
                        : ''
                  }`}
                />
                AGY {diag?.antigravityAppRunning ? '在线' : '未启动'}
              </button>

              <button
                type="button"
                className="conn-item"
                onClick={() => setShowSettings(true)}
                title={
                  diag?.dshBridgeConnected
                    ? 'DSH 静默桥接已连接'
                    : '点击查看 DSH 桥接安装指引'
                }
              >
                <span
                  className={`conn-dot ${
                    diag?.dshBridgeConnected
                      ? 'ok'
                      : diag?.dshAppRunning
                        ? 'warn'
                        : ''
                  }`}
                />
                DSH{' '}
                {diag?.dshBridgeConnected
                  ? '桥接已连'
                  : diag?.dshAppRunning
                    ? '未装桥接'
                    : '未启动'}
              </button>
            </div>
            <span>{settings.globalHotkey || '热键未设'}</span>
          </div>
        </div>
      </div>
    </div>
  );
}
