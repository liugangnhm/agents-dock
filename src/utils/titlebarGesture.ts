import type React from 'react';

export interface DragOrDoubleClickOptions {
  onStartDrag: () => void;
  onDoubleClick: () => void;
  dragThresholdPx?: number;
  doubleClickMs?: number;
  doubleClickMaxDistPx?: number;
}

export interface DragOrDoubleClickHandler {
  onMouseDown: (e: React.MouseEvent) => void;
  dispose: () => void;
}

/**
 * Delays native window dragging until pointer movement exceeds a small threshold
 * so Windows doesn't enter its modal move/caption loop and swallow double-clicks
 * or accidentally maximize a frameless resizable window.
 */
export function createDragOrDoubleClickHandler(
  options: DragOrDoubleClickOptions,
): DragOrDoubleClickHandler {
  const dragThresholdPx = options.dragThresholdPx ?? 4;
  const doubleClickMs = options.doubleClickMs ?? 360;
  const doubleClickMaxDistPx = options.doubleClickMaxDistPx ?? 6;

  let lastTap = { time: 0, x: 0, y: 0 };
  let cleanup: (() => void) | null = null;

  const dispose = () => {
    cleanup?.();
    cleanup = null;
  };

  const onMouseDown = (e: React.MouseEvent) => {
    if (e.button !== 0) return;
    const target = e.target as HTMLElement | null;
    if (target && target.closest('button, input, textarea, select, a') !== null) {
      return;
    }

    dispose();

    const now = performance.now();
    const startX = e.screenX;
    const startY = e.screenY;

    const isDoubleTap =
      e.detail >= 2 ||
      (now - lastTap.time <= doubleClickMs &&
        Math.hypot(startX - lastTap.x, startY - lastTap.y) <= doubleClickMaxDistPx);

    if (isDoubleTap) {
      lastTap = { time: 0, x: 0, y: 0 };
      e.preventDefault();
      options.onDoubleClick();
      return;
    }

    lastTap = { time: now, x: startX, y: startY };

    const handleMove = (ev: MouseEvent) => {
      if (Math.hypot(ev.screenX - startX, ev.screenY - startY) >= dragThresholdPx) {
        dispose();
        lastTap = { time: 0, x: 0, y: 0 };
        options.onStartDrag();
      }
    };

    const handleUpOrBlur = () => {
      dispose();
    };

    window.addEventListener('mousemove', handleMove);
    window.addEventListener('mouseup', handleUpOrBlur);
    window.addEventListener('blur', handleUpOrBlur);

    cleanup = () => {
      window.removeEventListener('mousemove', handleMove);
      window.removeEventListener('mouseup', handleUpOrBlur);
      window.removeEventListener('blur', handleUpOrBlur);
    };
  };

  return { onMouseDown, dispose };
}
