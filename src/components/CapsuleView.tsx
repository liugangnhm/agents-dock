import { useEffect, useMemo, useRef } from 'react';
import { GripVertical, Maximize2, Minus } from 'lucide-react';
import type { DockSnapshot } from '../types';
import { createDragOrDoubleClickHandler } from '../utils/titlebarGesture';

interface Props {
  snapshot: DockSnapshot | null;
  borderWidth?: number;
  onExpand: () => void;
  onHide: () => void;
  onStartDrag: () => void;
}

export function CapsuleView({
  snapshot,
  borderWidth = 3,
  onExpand,
  onHide,
  onStartDrag,
}: Props) {
  const startDragRef = useRef(onStartDrag);
  startDragRef.current = onStartDrag;
  const expandRef = useRef(onExpand);
  expandRef.current = onExpand;

  const dragGesture = useMemo(
    () =>
      createDragOrDoubleClickHandler({
        onStartDrag: () => startDragRef.current(),
        onDoubleClick: () => expandRef.current(),
      }),
    [],
  );

  useEffect(() => () => dragGesture.dispose(), [dragGesture]);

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

  const dominantState = hasAttention
    ? 'attention'
    : hasError
      ? 'error'
      : counts.running > 0
        ? 'running'
        : counts.done > 0
          ? 'done'
          : 'idle';

  const orbClass = `dot dot-${dominantState}`;
  const showGlowBorder = borderWidth > 0;

  return (
    <div className="capsule-shell">
      {showGlowBorder && (
        <div className={`hud-glow-ring capsule-ring glow-${dominantState}`} aria-hidden="true" />
      )}
      <div
        className={`capsule-bar${hasAttention ? ' has-attention' : hasError ? ' has-error' : ''}${
          showGlowBorder ? '' : ' no-glow-border'
        }`}
        title={
          snapshot?.lastAlert?.message
            ? `${snapshot.lastAlert.message}（按住拖动位置，双击展开）`
            : '按住拖动胶囊位置，双击展开面板'
        }
        onMouseDown={dragGesture.onMouseDown}
      >
        <div className="capsule-drag">
          <GripVertical size={13} />
          <span className={orbClass} />
        </div>

        <div className="capsule-counts">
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
        </div>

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
