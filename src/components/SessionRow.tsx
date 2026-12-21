import type React from 'react';
import {
  Check,
  ChevronDown,
  ChevronRight,
  Copy,
  FolderOpen,
  Pin,
  PinOff,
  Play,
  Tag,
  Terminal,
} from 'lucide-react';
import {
  AGENT_LABELS,
  STATE_LABELS,
  formatRelativeTime,
  tagColorIndex,
  type SessionItem,
} from '../types';

interface Props {
  item: SessionItem;
  isChild?: boolean;
  showSubagents?: boolean;
  hasChildren?: boolean;
  collapsed?: boolean;
  onToggleCollapse?: () => void;
  onJump: (item: SessionItem) => void;
  onTogglePin: (item: SessionItem) => void;
  onEditTags: (item: SessionItem) => void;
  onClickTag: (tag: string) => void;
  onMarkRead: (item: SessionItem) => void;
  onOpenDir: (item: SessionItem) => void;
  onCopyId: (item: SessionItem) => void;
  onResumeTerminal: (item: SessionItem) => void;
  onLaunchApp: (item: SessionItem) => void;
  onContextMenu: (e: React.MouseEvent, item: SessionItem) => void;
}

export function SessionRow({
  item,
  isChild = false,
  showSubagents = false,
  hasChildren = false,
  collapsed = false,
  onToggleCollapse,
  onJump,
  onTogglePin,
  onEditTags,
  onClickTag,
  onMarkRead,
  onOpenDir,
  onCopyId,
  onResumeTerminal,
  onLaunchApp,
  onContextMenu,
}: Props) {
  const stop = (e: React.MouseEvent) => e.stopPropagation();

  return (
    <div
      className={`session-row state-${item.state}${isChild ? ' child' : ''}${
        !isChild && item.pinned ? ' is-pinned' : ''
      }${!item.appRunning ? ' offline' : ''}`}
      onClick={() => onJump(item)}
      onContextMenu={(e) => onContextMenu(e, item)}
      title={item.workspace ? `${item.title}\n${item.workspace}` : item.title}
    >
      {showSubagents &&
        (!isChild && hasChildren ? (
          <button
            type="button"
            className="twisty-btn"
            onClick={(e) => {
              stop(e);
              onToggleCollapse?.();
            }}
            title={collapsed ? '展开子 Agent' : '收起子 Agent'}
          >
            {collapsed ? <ChevronRight size={12} /> : <ChevronDown size={12} />}
          </button>
        ) : (
          <span className="twisty-spacer" />
        ))}

      <span className={`dot dot-${item.state}`} />

      {!isChild && <span className={`agent-badge ${item.agent}`}>{AGENT_LABELS[item.agent]}</span>}

      <div className="row-main">
        <div className="row-top">
          {!isChild && item.pinned && (
            <span className="pin-indicator" title="已置顶常驻">
              <Pin size={10} />
            </span>
          )}
          <span className="row-title">{item.title}</span>
          {!isChild && showSubagents && item.subagentCount > 0 && (
            <span
              className="subagent-count-badge"
              title={`含 ${item.subagentCount} 个子任务`}
            >
              {item.subagentCount} 子任务
            </span>
          )}
        </div>
        <div className="row-sub">
          {item.projectName && <span className="row-project">{item.projectName}</span>}
          {item.stateDetail && <span className="row-detail">{item.stateDetail}</span>}
        </div>
        {!isChild && item.tags.length > 0 && (
          <div className="row-tags" onClick={stop}>
            {item.tags.map((t) => (
              <button
                key={t}
                type="button"
                className={`tag-chip tag-c-${tagColorIndex(t)}`}
                title={`按标签 #${t} 筛选`}
                onClick={() => onClickTag(t)}
              >
                #{t}
              </button>
            ))}
          </div>
        )}
      </div>

      <div className="row-right">
        <div className="row-meta-idle" style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
          <span className={`row-state-tag ${item.state}`}>{STATE_LABELS[item.state]}</span>
          {item.updatedAt > 0 && (
            <span className="row-time">{formatRelativeTime(item.updatedAt)}</span>
          )}
        </div>

        <div className="row-hover-actions" onClick={stop}>
          {!isChild && (
            <>
              <button
                type="button"
                className={`icon-btn sm${item.pinned ? ' active' : ''}`}
                title={item.pinned ? '取消置顶常驻' : '置顶/常驻收藏'}
                onClick={() => onTogglePin(item)}
              >
                {item.pinned ? <PinOff size={12} /> : <Pin size={12} />}
              </button>
              <button
                type="button"
                className={`icon-btn sm${item.tags.length > 0 ? ' active' : ''}`}
                title="管理标签"
                onClick={() => onEditTags(item)}
              >
                <Tag size={12} />
              </button>
            </>
          )}
          {!item.appRunning && (
            <button
              type="button"
              className="icon-btn sm"
              title="启动目标应用"
              onClick={() => onLaunchApp(item)}
            >
              <Play size={12} />
            </button>
          )}
          {item.state === 'done' && (
            <button
              type="button"
              className="icon-btn sm"
              title="标记已读"
              onClick={() => onMarkRead(item)}
            >
              <Check size={12} />
            </button>
          )}
          {item.workspace && (
            <button
              type="button"
              className="icon-btn sm"
              title="打开项目目录"
              onClick={() => onOpenDir(item)}
            >
              <FolderOpen size={12} />
            </button>
          )}
          {item.agent === 'antigravity' && !isChild && (
            <button
              type="button"
              className="icon-btn sm"
              title="在终端用 agy -r 续接"
              onClick={() => onResumeTerminal(item)}
            >
              <Terminal size={12} />
            </button>
          )}
          <button
            type="button"
            className="icon-btn sm"
            title="复制会话 ID"
            onClick={() => onCopyId(item)}
          >
            <Copy size={12} />
          </button>
        </div>
      </div>
    </div>
  );
}
