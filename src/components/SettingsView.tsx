import { useEffect, useRef, useState } from 'react';
import { Check, Copy, Play, RotateCcw } from 'lucide-react';
import type { BridgeDiagnostics, DockSettings } from '../types';

interface Props {
  settings: DockSettings;
  diagnostics: BridgeDiagnostics | null;
  onSave: (next: DockSettings) => Promise<void>;
  onPreviewOpacity: (opacity: number) => void;
  onPreviewBorderWidth: (width: number) => void;
  onResetGeometry: (resetSize: boolean, resetPosition: boolean) => Promise<void>;
  onLaunchDsh: () => void;
  onNotify: (msg: string) => void;
}

const HOTKEY_PRESETS = ['Alt+Shift+D', 'Ctrl+Alt+D', 'Alt+Shift+A'];
const OPACITY_PRESETS = [0.5, 0.7, 0.85, 1.0];
const BORDER_WIDTH_PRESETS = [0, 2, 3, 4, 6];

export function SettingsView({
  settings,
  diagnostics,
  onSave,
  onPreviewOpacity,
  onPreviewBorderWidth,
  onResetGeometry,
  onLaunchDsh,
  onNotify,
}: Props) {
  const [hotkey, setHotkey] = useState(settings.globalHotkey);
  const [savingHotkey, setSavingHotkey] = useState(false);
  const [copiedCmd, setCopiedCmd] = useState(false);
  const opacityTimerRef = useRef<number | null>(null);
  const borderTimerRef = useRef<number | null>(null);

  useEffect(() => {
    setHotkey(settings.globalHotkey);
  }, [settings.globalHotkey]);

  useEffect(() => {
    return () => {
      if (opacityTimerRef.current !== null) {
        window.clearTimeout(opacityTimerRef.current);
      }
      if (borderTimerRef.current !== null) {
        window.clearTimeout(borderTimerRef.current);
      }
    };
  }, []);

  const scheduleBorderSave = (next: number) => {
    if (borderTimerRef.current !== null) {
      window.clearTimeout(borderTimerRef.current);
    }
    borderTimerRef.current = window.setTimeout(() => {
      borderTimerRef.current = null;
      void patch({ borderWidth: next });
    }, 220);
  };

  const commitBorderNow = (next: number) => {
    if (borderTimerRef.current !== null) {
      window.clearTimeout(borderTimerRef.current);
      borderTimerRef.current = null;
    }
    void patch({ borderWidth: next });
  };

  const borderWidthPx = Math.round(
    Math.min(6, Math.max(0, typeof settings.borderWidth === 'number' ? settings.borderWidth : 3)),
  );

  const scheduleOpacitySave = (next: number) => {
    if (opacityTimerRef.current !== null) {
      window.clearTimeout(opacityTimerRef.current);
    }
    opacityTimerRef.current = window.setTimeout(() => {
      opacityTimerRef.current = null;
      void patch({ windowOpacity: next });
    }, 220);
  };

  const commitOpacityNow = (next: number) => {
    if (opacityTimerRef.current !== null) {
      window.clearTimeout(opacityTimerRef.current);
      opacityTimerRef.current = null;
    }
    void patch({ windowOpacity: next });
  };

  const opacityPct = Math.round(
    Math.min(1, Math.max(0.3, settings.windowOpacity ?? 0.95)) * 100,
  );

  const patch = async (partial: Partial<DockSettings>) => {
    await onSave({ ...settings, ...partial });
  };

  const applyHotkey = async (val: string) => {
    setSavingHotkey(true);
    try {
      await patch({ globalHotkey: val.trim() });
      setHotkey(val.trim());
      onNotify(`全局快捷键已更新为 ${val.trim() || '禁用'}`);
    } catch (err) {
      onNotify(String(err));
    } finally {
      setSavingHotkey(false);
    }
  };

  const copyInstallCmd = async () => {
    if (!diagnostics?.dshPluginInstallCmd) return;
    await navigator.clipboard.writeText(diagnostics.dshPluginInstallCmd);
    setCopiedCmd(true);
    onNotify('已复制 DSH 静默桥接插件安装命令');
    setTimeout(() => setCopiedCmd(false), 1800);
  };

  return (
    <div className="settings-body">
      <div className="settings-group">
        <div className="settings-group-title">快捷键与外观</div>
        <div className="setting-label">
          <span>全局呼出快捷键</span>
          <span className="setting-desc">默认 Alt+Shift+D，避开 uTools 与微信截图冲突键</span>
        </div>
        <div className="hotkey-input-row">
          <input
            className="text-input"
            value={hotkey}
            onChange={(e) => setHotkey(e.target.value)}
            placeholder="例如 Alt+Shift+D"
          />
          <button
            type="button"
            className="btn-primary"
            disabled={savingHotkey}
            onClick={() => applyHotkey(hotkey)}
          >
            保存
          </button>
        </div>
        <div className="preset-row">
          {HOTKEY_PRESETS.map((p) => (
            <button
              key={p}
              type="button"
              className="btn-ghost"
              onClick={() => applyHotkey(p)}
            >
              {p}
            </button>
          ))}
        </div>

        <div className="setting-row" style={{ marginTop: 4 }}>
          <span>界面主题</span>
          <div className="segmented">
            {[
              { id: 'dark', label: '深色' },
              { id: 'system', label: '跟随系统' },
              { id: 'light', label: '浅色' },
            ].map((t) => (
              <button
                key={t.id}
                type="button"
                className={`seg-btn${settings.theme === t.id ? ' active' : ''}`}
                onClick={() => patch({ theme: t.id })}
              >
                {t.label}
              </button>
            ))}
          </div>
        </div>

        <div className="setting-block" style={{ marginTop: 4 }}>
          <div className="setting-row">
            <span className="setting-label">
              <span>窗口透明度</span>
              <span className="setting-desc">实时生效并自动保存（低透明度时高亮流光边框仍保持清晰可见）</span>
            </span>
            <span className="opacity-value">{opacityPct}%</span>
          </div>
          <div className="opacity-slider-row">
            <input
              type="range"
              className="opacity-range"
              min={30}
              max={100}
              step={1}
              value={opacityPct}
              aria-label="窗口透明度"
              onChange={(e) => {
                const next = Number(e.target.value) / 100;
                onPreviewOpacity(next);
                scheduleOpacitySave(next);
              }}
              onPointerUp={(e) => {
                const next = Number((e.target as HTMLInputElement).value) / 100;
                commitOpacityNow(next);
              }}
              onKeyUp={(e) => {
                const next = Number((e.target as HTMLInputElement).value) / 100;
                commitOpacityNow(next);
              }}
            />
          </div>
          <div className="preset-row">
            {OPACITY_PRESETS.map((v) => {
              const pct = Math.round(v * 100);
              return (
                <button
                  key={pct}
                  type="button"
                  className={`btn-ghost${Math.abs(opacityPct - pct) <= 1 ? ' active' : ''}`}
                  onClick={() => {
                    onPreviewOpacity(v);
                    commitOpacityNow(v);
                  }}
                >
                  {pct}%
                </button>
              );
            })}
          </div>
        </div>

        <div className="setting-block" style={{ marginTop: 4 }}>
          <div className="setting-row">
            <span className="setting-label">
              <span>高亮流光边框粗细</span>
              <span className="setting-desc">0px 可关闭动画边框，1–6px 实时调整并自动保存</span>
            </span>
            <span className="opacity-value">{borderWidthPx === 0 ? '关闭' : `${borderWidthPx}px`}</span>
          </div>
          <div className="opacity-slider-row">
            <input
              type="range"
              className="opacity-range"
              min={0}
              max={6}
              step={1}
              value={borderWidthPx}
              aria-label="高亮流光边框粗细"
              onChange={(e) => {
                const next = Number(e.target.value);
                onPreviewBorderWidth(next);
                scheduleBorderSave(next);
              }}
              onPointerUp={(e) => {
                const next = Number((e.target as HTMLInputElement).value);
                commitBorderNow(next);
              }}
              onKeyUp={(e) => {
                const next = Number((e.target as HTMLInputElement).value);
                commitBorderNow(next);
              }}
            />
          </div>
          <div className="preset-row">
            {BORDER_WIDTH_PRESETS.map((v) => (
              <button
                key={v}
                type="button"
                className={`btn-ghost${borderWidthPx === v ? ' active' : ''}`}
                onClick={() => {
                  onPreviewBorderWidth(v);
                  commitBorderNow(v);
                }}
              >
                {v === 0 ? '关闭' : `${v}px`}
              </button>
            ))}
          </div>
        </div>

        <div className="setting-block" style={{ marginTop: 4 }}>
          <div className="setting-row">
            <span className="setting-label">
              <span>窗口大小与位置记忆</span>
              <span className="setting-desc">
                拖拽边缘或右下角缩放，下次启动/呼出自动还原（当前 {Math.round(settings.panelWidth)} ×{' '}
                {Math.round(settings.panelHeight)}
                {settings.windowX !== null && settings.windowY !== null
                  ? ` · 位置 (${settings.windowX}, ${settings.windowY})`
                  : ''}
                ）
              </span>
            </span>
          </div>
          <div className="preset-row">
            <button
              type="button"
              className="btn-ghost"
              onClick={() => void onResetGeometry(true, false)}
            >
              <RotateCcw size={11} /> 重置大小
            </button>
            <button
              type="button"
              className="btn-ghost"
              onClick={() => void onResetGeometry(false, true)}
            >
              <RotateCcw size={11} /> 重置位置
            </button>
          </div>
        </div>
      </div>

      <div className="settings-group">
        <div className="settings-group-title">行为与系统集成</div>

        <label className="setting-row">
          <span className="setting-label">
            <span>Windows 系统通知</span>
            <span className="setting-desc">目标 App 不在前台且进入待处理/异常/完成时提醒</span>
          </span>
          <input
            type="checkbox"
            checked={settings.notificationsEnabled}
            onChange={(e) => patch({ notificationsEnabled: e.target.checked })}
          />
        </label>

        <label className="setting-row">
          <span className="setting-label">
            <span>显示子任务（Sub-agent）</span>
            <span className="setting-desc">默认关闭；开启后显示子任务数并可展开查看子代理</span>
          </span>
          <input
            type="checkbox"
            checked={Boolean(settings.showSubagents)}
            onChange={(e) => patch({ showSubagents: e.target.checked })}
          />
        </label>

        <label className="setting-row">
          <span className="setting-label">
            <span>跳转后自动收起为迷你胶囊</span>
            <span className="setting-desc">点击图钉锁定展开时不会自动收起</span>
          </span>
          <input
            type="checkbox"
            checked={settings.autoCollapseAfterJump}
            onChange={(e) => patch({ autoCollapseAfterJump: e.target.checked })}
          />
        </label>

        <label className="setting-row">
          <span className="setting-label">
            <span>窗口始终置顶</span>
            <span className="setting-desc">悬浮胶囊与展开面板保持在最前</span>
          </span>
          <input
            type="checkbox"
            checked={settings.alwaysOnTop}
            onChange={(e) => patch({ alwaysOnTop: e.target.checked })}
          />
        </label>

        <label className="setting-row">
          <span className="setting-label">
            <span>开机自动启动</span>
            <span className="setting-desc">默认关闭，开启后登录 Windows 时自动运行</span>
          </span>
          <input
            type="checkbox"
            checked={settings.autostartEnabled}
            onChange={(e) => patch({ autostartEnabled: e.target.checked })}
          />
        </label>
      </div>

      <div className="settings-group">
        <div className="settings-group-title">数据源与 DSH 桥接诊断</div>

        <div className="setting-row">
          <span>Antigravity 本地库 / 窗口</span>
          <span style={{ color: diagnostics?.antigravityDbFound ? 'var(--state-done)' : 'var(--state-error)' }}>
            {diagnostics?.antigravityDbFound ? 'SQLite 已就绪' : '未找到 DB'} ·{' '}
            {diagnostics?.antigravityAppRunning ? '运行中' : '未启动'}
          </span>
        </div>

        <div className="setting-row">
          <span>DSH 静默桥接状态</span>
          <span
            style={{
              color: diagnostics?.dshBridgeConnected
                ? 'var(--state-done)'
                : diagnostics?.dshAppRunning
                  ? 'var(--state-attention)'
                  : 'var(--text-muted)',
            }}
          >
            {diagnostics?.dshBridgeConnected
              ? `已连接（${diagnostics.dshClientCount} 客户端 · 端口 ${diagnostics.loopbackPort}）`
              : diagnostics?.dshAppRunning
                ? 'DSH 已运行，未连桥接插件'
                : 'DSH 未启动'}
          </span>
        </div>

        {!diagnostics?.dshBridgeConnected && (
          <>
            <span className="setting-desc">
              在终端执行以下命令安装无 UI 静默桥接插件并重启一次 DeepSeek Harness，即可获得实时四态、子 Agent 树和精准直切会话能力：
            </span>
            <div className="code-box">{diagnostics?.dshPluginInstallCmd}</div>
            <div className="preset-row">
              <button type="button" className="btn-primary" onClick={copyInstallCmd}>
                {copiedCmd ? <Check size={12} /> : <Copy size={12} />}{' '}
                {copiedCmd ? '已复制' : '复制安装命令'}
              </button>
              {!diagnostics?.dshAppRunning && (
                <button type="button" className="btn-ghost" onClick={onLaunchDsh}>
                  <Play size={11} /> 启动 DeepSeek Harness
                </button>
              )}
            </div>
          </>
        )}
      </div>
    </div>
  );
}
