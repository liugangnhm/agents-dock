import { GripVertical, Maximize2, Minus } from 'lucide-react';
import type { DockSnapshot } from '../types';

interface Props {
  snapshot: DockSnapshot | null;
  onExpand: () => void;
  onHide: () => void;
  onStartDrag: () => void;
}

export function CapsuleView({ snapshot, onExpand, onHide, onStartDrag }: Props) {
  const counts = snapshot?.counts ?? {
    attention: 0,
    error: 0,
    running: 0,
    done: 0,
    idle: 0,
    total: 0,
  };

  const hasAttention = counts.attention > 0;
  const hasError = counts.error > 0;
  const hasActive = counts.attention + counts.error + counts.running + counts.done > 0;

  const orbClass = hasAttention
    ? 'dot dot-attention'
    : hasError
      ? 'dot dot-error'
      : counts.running > 0
        ? 'dot dot-running'
        : counts.done > 0
          ? 'dot dot-done'
          : 'dot dot-idle';

  return (
    <div className="capsule-shell">
      <div
        className={`capsule-bar${hasAttention ? ' has-attention' : hasError ? ' has-error' : ''}`}
      >
        <div
          className="capsule-drag"
          title="拖动胶囊位置"
          onMouseDown={(e) => {
            if (e.button === 0) onStartDrag();
          }}
        >
          <GripVertical size={13} />
          <span className={orbClass} />
        </div>

        <button
          type="button"
          className="capsule-counts"
          onClick={onExpand}
          title={
            snapshot?.lastAlert?.message
              ? `${snapshot.lastAlert.message}（点击展开跳转）`
              : '点击展开 Agents Dock 会话面板'
          }
        >
          {hasActive ? (
            <>
              {counts.attention > 0 && (
                <span className="capsule-pill attention">待 {counts.attention}</span>
              )}
              {counts.error > 0 && <span className="capsule-pill error">异 {counts.error}</span>}
              {counts.running > 0 && (
                <span className="capsule-pill running">跑 {counts.running}</span>
              )}
              {counts.done > 0 && <span className="capsule-pill done">完 {counts.done}</span>}
            </>
          ) : (
            <span className="capsule-idle-text">Agents 空闲</span>
          )}
        </button>

        <div className="capsule-actions">
          <button
            type="button"
            className="icon-btn sm"
            onClick={onExpand}
            title="展开面板"
          >
            <Maximize2 size={12} />
          </button>
          <button
            type="button"
            className="icon-btn sm"
            onClick={onHide}
            title="隐藏到托盘"
          >
            <Minus size={12} />
          </button>
        </div>
      </div>
    </div>
  );
}
