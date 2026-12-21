import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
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
  PinOff,
  Play,
  RefreshCw,
  Search,
  Settings,
  Tag,
  Terminal,
  X,
} from 'lucide-react';
import { CapsuleView } from './components/CapsuleView';
import { SessionRow } from './components/SessionRow';
import { SettingsView } from './components/SettingsView';
import { TagEditorModal } from './components/TagEditorModal';
import { createDragOrDoubleClickHandler } from './utils/titlebarGesture';
import {
  tagColorIndex,
  type AgentKind,
  type DockSettings,
  type DockSnapshot,
  type JumpOutcome,
  type SessionItem,
} from './types';

type ResizeDirection =
  | 'East'
  | 'North'
  | 'NorthEast'
  | 'NorthWest'
  | 'South'
  | 'SouthEast'
  | 'SouthWest'
  | 'West';

const RESIZE_HANDLES: Array<{ dir: ResizeDirection; cls: string }> = [
  { dir: 'North', cls: 'resize-n' },
  { dir: 'South', cls: 'resize-s' },
  { dir: 'East', cls: 'resize-e' },
  { dir: 'West', cls: 'resize-w' },
  { dir: 'NorthWest', cls: 'resize-nw' },
  { dir: 'NorthEast', cls: 'resize-ne' },
  { dir: 'SouthWest', cls: 'resize-sw' },
  { dir: 'SouthEast', cls: 'resize-se' },
];

const DEFAULT_SETTINGS: DockSettings = {
  theme: 'dark',
  globalHotkey: 'Alt+Shift+D',
  notificationsEnabled: true,
  autostartEnabled: false,
  autoCollapseAfterJump: true,
  pinnedExpanded: false,
  alwaysOnTop: true,
  showSubagents: false,
  windowMode: 'panel',
  windowOpacity: 0.95,
  borderWidth: 3,
  panelWidth: 404,
  panelHeight: 560,
  windowX: null,
  windowY: null,
};

export function App() {
  const [snapshot, setSnapshot] = useState<DockSnapshot | null>(null);
  const [settings, setSettings] = useState<DockSettings>(DEFAULT_SETTINGS);
  const [mode, setMode] = useState<'capsule' | 'panel'>('panel');
  const [showSettings, setShowSettings] = useState(false);
  const [filterView, setFilterView] = useState<'active' | 'all'>('active');
  const [agentFilter, setAgentFilter] = useState<'all' | 'antigravity' | 'dsh'>('all');
  const [selectedTag, setSelectedTag] = useState<string | null>(null);
  const [pinnedOnly, setPinnedOnly] = useState(false);
  const [tagEditorUid, setTagEditorUid] = useState<string | null>(null);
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

  // Apply window opacity CSS variable smoothly for both panel & capsule
  useEffect(() => {
    const raw = typeof settings.windowOpacity === 'number' ? settings.windowOpacity : 0.95;
    const clamped = Math.min(1, Math.max(0.3, raw));
    document.documentElement.style.setProperty('--dock-opacity', String(clamped));
  }, [settings.windowOpacity]);

  // Apply glow border width CSS variable smoothly for both panel & capsule
  useEffect(() => {
    const raw = typeof settings.borderWidth === 'number' ? settings.borderWidth : 3;
    const clamped = Math.round(Math.min(6, Math.max(0, raw)));
    document.documentElement.style.setProperty('--dock-border-width', `${clamped}px`);
  }, [settings.borderWidth]);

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
    const unlistenSettings = listen<DockSettings>('dock:settings-changed', (ev) => {
      if (!alive) return;
      setSettings(ev.payload);
      setMode(ev.payload.windowMode === 'capsule' ? 'capsule' : 'panel');
    });

    const closeCtx = () => setCtxMenu(null);
    window.addEventListener('click', closeCtx);

    return () => {
      alive = false;
      unlistenSnap.then((u) => u());
      unlistenMode.then((u) => u());
      unlistenSettings.then((u) => u());
      window.removeEventListener('click', closeCtx);
    };
  }, []);

  const handleStartDrag = useCallback(() => {
    getCurrentWindow().startDragging().catch(() => {});
  }, []);

  const handleStartResize = (direction: ResizeDirection) => (e: React.MouseEvent) => {
    if (e.button !== 0) return;
    e.preventDefault();
    e.stopPropagation();
    getCurrentWindow().startResizeDragging(direction).catch(() => {});
  };

  const handlePreviewOpacity = useCallback((opacity: number) => {
    const clamped = Math.min(1, Math.max(0.3, Math.round(opacity * 100) / 100));
    setSettings((prev) => ({ ...prev, windowOpacity: clamped }));
  }, []);

  const handlePreviewBorderWidth = useCallback((width: number) => {
    const clamped = Math.round(Math.min(6, Math.max(0, width)));
    setSettings((prev) => ({ ...prev, borderWidth: clamped }));
  }, []);

  const handleResetGeometry = useCallback(
    async (resetSize: boolean, resetPosition: boolean) => {
      try {
        const updated = await invoke<DockSettings>('reset_window_geometry', {
          resetSize,
          resetPosition,
        });
        setSettings(updated);
        if (resetSize && resetPosition) {
          showToast('已恢复默认窗口大小与位置');
        } else if (resetSize) {
          showToast(`已恢复默认尺寸（${Math.round(updated.panelWidth)} × ${Math.round(updated.panelHeight)}）`);
        } else if (resetPosition) {
          showToast('已恢复窗口到主屏右上角');
        }
      } catch (err) {
        showToast(`重置窗口失败：${String(err)}`, true);
      }
    },
    [showToast],
  );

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

  const switchHudModeRef = useRef(switchHudMode);
  switchHudModeRef.current = switchHudMode;
  const startDragRef = useRef(handleStartDrag);
  startDragRef.current = handleStartDrag;

  const headerGesture = useMemo(
    () =>
      createDragOrDoubleClickHandler({
        onStartDrag: () => startDragRef.current(),
        onDoubleClick: () => {
          void switchHudModeRef.current('capsule');
        },
      }),
    [],
  );

  useEffect(() => () => headerGesture.dispose(), [headerGesture]);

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

  const handleTogglePin = useCallback(
    async (item: SessionItem) => {
      try {
        const snap = await invoke<DockSnapshot>('toggle_session_pin', { uid: item.uid });
        setSnapshot(snap);
        showToast(item.pinned ? `已取消置顶：${item.title}` : `已置顶常驻：${item.title}`);
      } catch (err) {
        showToast(`更新置顶状态失败：${String(err)}`, true);
      }
    },
    [showToast],
  );

  const handleSaveTags = useCallback(
    async (uid: string, tags: string[]) => {
      try {
        const snap = await invoke<DockSnapshot>('set_session_tags', { uid, tags });
        setSnapshot(snap);
      } catch (err) {
        showToast(`保存标签失败：${String(err)}`, true);
      }
    },
    [showToast],
  );

  const handleDeleteGlobalTag = useCallback(
    async (tag: string) => {
      try {
        const snap = await invoke<DockSnapshot>('delete_global_tag', { tag });
        setSnapshot(snap);
        setSelectedTag((prev) =>
          prev && prev.toLowerCase() === tag.toLowerCase() ? null : prev,
        );
        showToast(`已删除全局标签 #${tag}`);
      } catch (err) {
        showToast(`删除标签失败：${String(err)}`, true);
      }
    },
    [showToast],
  );

  const handleClickTag = useCallback((tag: string) => {
    setSelectedTag((prev) =>
      prev && prev.toLowerCase() === tag.toLowerCase() ? null : tag,
    );
  }, []);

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

  // Aggregate pinned count & tag counts for filter bar (scoped by agentFilter)
  const { pinnedCount, tagEntries } = useMemo(() => {
    const all = snapshot?.sessions ?? [];
    let pins = 0;
    const counts = new Map<string, { label: string; count: number }>();
    for (const s of all) {
      if (s.parentId) continue;
      if (agentFilter !== 'all' && s.agent !== agentFilter) continue;
      if (s.pinned) pins += 1;
      for (const t of s.tags ?? []) {
        const key = t.toLowerCase();
        const prev = counts.get(key);
        if (prev) {
          prev.count += 1;
        } else {
          counts.set(key, { label: t, count: 1 });
        }
      }
    }
    const entries = Array.from(counts.values()).sort(
      (a, b) => b.count - a.count || a.label.localeCompare(b.label, 'zh-CN'),
    );
    return { pinnedCount: pins, tagEntries: entries };
  }, [snapshot, agentFilter]);

  const tagEditorItem = useMemo(() => {
    if (!tagEditorUid) return null;
    return (snapshot?.sessions ?? []).find((s) => s.uid === tagEditorUid) ?? null;
  }, [snapshot, tagEditorUid]);

  // Build hierarchical root + children display list
  const displayedTree = useMemo(() => {
    const all = snapshot?.sessions ?? [];
    const q = query.trim().toLowerCase();
    const qTag = q.startsWith('#') ? q.slice(1) : q;
    const tagFilterKey = selectedTag ? selectedTag.toLowerCase() : null;
    const showSubagents = Boolean(settings.showSubagents);

    const childrenByParent = new Map<string, SessionItem[]>();
    const roots: SessionItem[] = [];
    for (const s of all) {
      if (agentFilter !== 'all' && s.agent !== agentFilter) continue;
      if (s.parentId) {
        if (!showSubagents) continue;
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
      if (pinnedOnly && !root.pinned) continue;
      if (
        tagFilterKey &&
        !(root.tags ?? []).some((t) => t.toLowerCase() === tagFilterKey)
      ) {
        continue;
      }

      const kids = showSubagents ? (childrenByParent.get(root.uid) ?? []) : [];
      const activeKids = kids.filter((k) => k.state !== 'idle');

      if (q) {
        const matchesSelf =
          root.title.toLowerCase().includes(q) ||
          root.projectName.toLowerCase().includes(q) ||
          root.sessionId.toLowerCase().includes(q) ||
          (qTag.length > 0 &&
            (root.tags ?? []).some((t) => t.toLowerCase().includes(qTag)));
        const matchedKids = showSubagents
          ? kids.filter((k) => k.title.toLowerCase().includes(q))
          : [];
        if (!matchesSelf && matchedKids.length === 0) continue;
        result.push({ root, children: matchesSelf ? kids : matchedKids });
        continue;
      }

      // When user explicitly filters by pinnedOnly or a specific tag, show all matching sessions
      // even if currently idle. Otherwise in 'active' view, keep active + pinned resident sessions.
      if (filterView === 'active' && !pinnedOnly && !tagFilterKey) {
        const rootActiveOrPinned = root.pinned || root.state !== 'idle';
        if (!rootActiveOrPinned && activeKids.length === 0) continue;
        result.push({ root, children: activeKids });
      } else {
        result.push({ root, children: kids });
      }
    }
    return result;
  }, [snapshot, filterView, agentFilter, selectedTag, pinnedOnly, query, settings.showSubagents]);

  if (mode === 'capsule') {
    return (
      <CapsuleView
        snapshot={snapshot}
        borderWidth={settings.borderWidth}
        onExpand={() => switchHudMode('panel')}
        onHide={handleHide}
        onStartDrag={handleStartDrag}
      />
    );
  }

  const counts = snapshot?.counts;
  const diag = snapshot?.diagnostics ?? null;
  const alert = snapshot?.lastAlert ?? null;
  const showGlowBorder = (typeof settings.borderWidth === 'number' ? settings.borderWidth : 3) > 0;
  const dominantState = counts?.attention
    ? 'attention'
    : counts?.error
      ? 'error'
      : counts?.running
        ? 'running'
        : counts?.done
          ? 'done'
          : 'idle';

  return (
    <div className="panel-shell">
      {showGlowBorder && (
        <div className={`hud-glow-ring panel-ring glow-${dominantState}`} aria-hidden="true" />
      )}
      {RESIZE_HANDLES.map(({ dir, cls }) => (
        <div
          key={dir}
          className={`resize-handle ${cls}`}
          onMouseDown={handleStartResize(dir)}
          aria-hidden="true"
        />
      ))}
      <div className={`panel-card${showGlowBorder ? '' : ' no-glow-border'}`}>
        {/* Header */}
        <div
          className="panel-header"
          title="拖动移动位置，双击收起为迷你胶囊"
          onMouseDown={headerGesture.onMouseDown}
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
              <span className={`dot dot-${dominantState}`} />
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
            onPreviewOpacity={handlePreviewOpacity}
            onPreviewBorderWidth={handlePreviewBorderWidth}
            onResetGeometry={handleResetGeometry}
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
                      pinned: false,
                      tags: [],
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
                  placeholder="筛选标题、项目名、标签或会话 ID..."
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

              {(pinnedCount > 0 || tagEntries.length > 0 || pinnedOnly || selectedTag) && (
                <div className="tag-filter-bar">
                  {(pinnedCount > 0 || pinnedOnly) && (
                    <button
                      type="button"
                      className={`filter-pill pin-pill${pinnedOnly ? ' active' : ''}`}
                      onClick={() => setPinnedOnly((v) => !v)}
                      title="仅查看已置顶常驻的会话"
                    >
                      <Pin size={10} />
                      <span>置顶</span>
                      <span className="pill-count">{pinnedCount}</span>
                    </button>
                  )}
                  {tagEntries.map((entry) => {
                    const isActive =
                      selectedTag !== null &&
                      selectedTag.toLowerCase() === entry.label.toLowerCase();
                    return (
                      <button
                        key={entry.label}
                        type="button"
                        className={`filter-pill tag-c-${tagColorIndex(entry.label)}${
                          isActive ? ' active' : ''
                        }`}
                        onClick={() => handleClickTag(entry.label)}
                        title={isActive ? '点击取消标签筛选' : `筛选标签 #${entry.label}`}
                      >
                        <span>#{entry.label}</span>
                        <span className="pill-count">{entry.count}</span>
                      </button>
                    );
                  })}
                  {(pinnedOnly || selectedTag) && (
                    <button
                      type="button"
                      className="filter-clear-btn"
                      onClick={() => {
                        setPinnedOnly(false);
                        setSelectedTag(null);
                      }}
                    >
                      清除筛选
                    </button>
                  )}
                </div>
              )}
            </div>

            {/* Session List */}
            <div className="session-list">
              {displayedTree.length === 0 ? (
                <div className="empty-state">
                  <span>
                    {query || selectedTag || pinnedOnly
                      ? '没有符合筛选条件的会话'
                      : filterView === 'active'
                        ? '当前没有活跃或置顶的 Agent 会话'
                        : '暂无可读取的会话记录'}
                  </span>
                  {(selectedTag || pinnedOnly) && (
                    <button
                      type="button"
                      className="empty-link"
                      onClick={() => {
                        setPinnedOnly(false);
                        setSelectedTag(null);
                      }}
                    >
                      清除标签/置顶筛选
                    </button>
                  )}
                  {filterView === 'active' && !query && !selectedTag && !pinnedOnly && (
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
                  const showSubagents = Boolean(settings.showSubagents);
                  const defaultExpanded = root.activeSubagentCount > 0;
                  const isExpanded = expandedParents.has(root.uid)
                    ? Boolean(expandedParents.get(root.uid))
                    : defaultExpanded;
                  const isCollapsed = !isExpanded;
                  return (
                    <div key={root.uid} style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
                      <SessionRow
                        item={root}
                        showSubagents={showSubagents}
                        hasChildren={showSubagents && children.length > 0}
                        collapsed={isCollapsed}
                        onToggleCollapse={() =>
                          setExpandedParents((prev) => {
                            const next = new Map(prev);
                            next.set(root.uid, isCollapsed);
                            return next;
                          })
                        }
                        onJump={handleJump}
                        onTogglePin={handleTogglePin}
                        onEditTags={(it) => setTagEditorUid(it.uid)}
                        onClickTag={handleClickTag}
                        onMarkRead={handleMarkRead}
                        onOpenDir={handleOpenDir}
                        onCopyId={handleCopyId}
                        onResumeTerminal={handleResumeTerminal}
                        onLaunchApp={(it) => handleLaunchApp(it.agent)}
                        onContextMenu={(e, it) => {
                          e.preventDefault();
                          setCtxMenu({
                            x: Math.min(e.clientX, window.innerWidth - 176),
                            y: Math.min(e.clientY, window.innerHeight - 210),
                            item: it,
                          });
                        }}
                      />
                      {showSubagents &&
                        !isCollapsed &&
                        children.map((kid) => (
                          <SessionRow
                            key={kid.uid}
                            item={kid}
                            isChild
                            onJump={handleJump}
                            onTogglePin={handleTogglePin}
                            onEditTags={(it) => setTagEditorUid(it.uid)}
                            onClickTag={handleClickTag}
                            onMarkRead={handleMarkRead}
                            onOpenDir={handleOpenDir}
                            onCopyId={handleCopyId}
                            onResumeTerminal={handleResumeTerminal}
                            onLaunchApp={(it) => handleLaunchApp(it.agent)}
                            onContextMenu={(e, it) => {
                              e.preventDefault();
                              setCtxMenu({
                                x: Math.min(e.clientX, window.innerWidth - 176),
                                y: Math.min(e.clientY, window.innerHeight - 210),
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
            {!ctxMenu.item.parentId && (
              <>
                <button
                  type="button"
                  className="ctx-item"
                  onClick={() => {
                    void handleTogglePin(ctxMenu.item);
                    setCtxMenu(null);
                  }}
                >
                  {ctxMenu.item.pinned ? <PinOff size={12} /> : <Pin size={12} />}{' '}
                  {ctxMenu.item.pinned ? '取消置顶常驻' : '置顶 / 常驻收藏'}
                </button>
                <button
                  type="button"
                  className="ctx-item"
                  onClick={() => {
                    setTagEditorUid(ctxMenu.item.uid);
                    setCtxMenu(null);
                  }}
                >
                  <Tag size={12} /> 管理标签…
                </button>
              </>
            )}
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

        {/* Tag Editor Modal */}
        {tagEditorItem && (
          <TagEditorModal
            item={tagEditorItem}
            allTags={snapshot?.allTags ?? []}
            onSaveTags={handleSaveTags}
            onDeleteGlobalTag={handleDeleteGlobalTag}
            onClose={() => setTagEditorUid(null)}
          />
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
          <div
            className="resize-corner-grip"
            title="拖拽调整窗口大小"
            onMouseDown={handleStartResize('SouthEast')}
            aria-hidden="true"
          />
        </div>
      </div>
    </div>
  );
}
