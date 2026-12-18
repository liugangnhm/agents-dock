import { useState } from 'react';
import { Check, Copy, Play } from 'lucide-react';
import type { BridgeDiagnostics, DockSettings } from '../types';

interface Props {
  settings: DockSettings;
  diagnostics: BridgeDiagnostics | null;
  onSave: (next: DockSettings) => Promise<void>;
  onLaunchDsh: () => void;
  onNotify: (msg: string) => void;
}

const HOTKEY_PRESETS = ['Alt+Shift+D', 'Ctrl+Alt+D', 'Alt+Shift+A'];

export function SettingsView({
  settings,
  diagnostics,
  onSave,
  onLaunchDsh,
  onNotify,
}: Props) {
  const [hotkey, setHotkey] = useState(settings.globalHotkey);
  const [savingHotkey, setSavingHotkey] = useState(false);
  const [copiedCmd, setCopiedCmd] = useState(false);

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
