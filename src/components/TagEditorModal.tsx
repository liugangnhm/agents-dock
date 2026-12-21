import { useEffect, useRef, useState } from 'react';
import { Plus, Tag, Trash2, X } from 'lucide-react';
import { tagColorIndex, type SessionItem } from '../types';

interface Props {
  item: SessionItem;
  allTags: string[];
  onSaveTags: (uid: string, tags: string[]) => Promise<void>;
  onDeleteGlobalTag: (tag: string) => Promise<void>;
  onClose: () => void;
}

export function TagEditorModal({
  item,
  allTags,
  onSaveTags,
  onDeleteGlobalTag,
  onClose,
}: Props) {
  const [draft, setDraft] = useState('');
  const [busy, setBusy] = useState(false);
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    inputRef.current?.focus();
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [onClose]);

  const hasTag = (tag: string) =>
    item.tags.some((t) => t.toLowerCase() === tag.toLowerCase());

  const commitTags = async (next: string[]) => {
    setBusy(true);
    try {
      await onSaveTags(item.uid, next);
    } finally {
      setBusy(false);
    }
  };

  const addFromInput = async () => {
    const parts = draft
      .split(/[,，\s]+/)
      .map((s) => s.trim().replace(/^#+/, '').trim())
      .filter(Boolean);
    if (parts.length === 0) return;

    const next = [...item.tags];
    for (const p of parts) {
      if (!next.some((t) => t.toLowerCase() === p.toLowerCase())) {
        next.push(p);
      }
    }
    setDraft('');
    await commitTags(next);
  };

  const toggleTag = async (tag: string) => {
    if (hasTag(tag)) {
      await commitTags(item.tags.filter((t) => t.toLowerCase() !== tag.toLowerCase()));
    } else {
      await commitTags([...item.tags, tag]);
    }
  };

  const handleRemoveGlobal = async (tag: string) => {
    setBusy(true);
    try {
      await onDeleteGlobalTag(tag);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      className="tag-modal-backdrop"
      onClick={onClose}
      role="dialog"
      aria-label="管理会话标签"
    >
      <div className="tag-modal" onClick={(e) => e.stopPropagation()}>
        <div className="tag-modal-header">
          <div className="tag-modal-title-wrap">
            <Tag size={13} />
            <span className="tag-modal-title" title={item.title}>
              标签 · {item.title}
            </span>
          </div>
          <button
            type="button"
            className="icon-btn sm"
            onClick={onClose}
            title="关闭"
          >
            <X size={13} />
          </button>
        </div>

        <div className="tag-editor-section">
          <div className="tag-editor-label">当前标签</div>
          {item.tags.length === 0 ? (
            <div className="tag-empty-hint">暂无标签，可在下方输入或点击已有标签添加</div>
          ) : (
            <div className="tag-chip-wrap">
              {item.tags.map((t) => (
                <span
                  key={t}
                  className={`tag-chip removable tag-c-${tagColorIndex(t)}`}
                >
                  #{t}
                  <button
                    type="button"
                    className="tag-chip-remove"
                    disabled={busy}
                    title={`移除标签 ${t}`}
                    onClick={() => void toggleTag(t)}
                  >
                    <X size={10} />
                  </button>
                </span>
              ))}
            </div>
          )}
        </div>

        <div className="tag-editor-input-row">
          <input
            ref={inputRef}
            className="text-input"
            value={draft}
            disabled={busy}
            maxLength={48}
            placeholder="输入新标签，回车添加（支持空格/逗号分隔）"
            onChange={(e) => setDraft(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter') {
                e.preventDefault();
                void addFromInput();
              }
            }}
          />
          <button
            type="button"
            className="btn-primary"
            disabled={busy || !draft.trim()}
            onClick={() => void addFromInput()}
          >
            <Plus size={12} /> 添加
          </button>
        </div>

        {allTags.length > 0 && (
          <div className="tag-editor-section">
            <div className="tag-editor-label">已有标签（点击快速切换）</div>
            <div className="tag-catalog-list">
              {allTags.map((t) => {
                const selected = hasTag(t);
                return (
                  <div
                    key={t}
                    className={`catalog-chip tag-c-${tagColorIndex(t)}${
                      selected ? ' selected' : ''
                    }`}
                  >
                    <button
                      type="button"
                      className="catalog-chip-toggle"
                      disabled={busy}
                      onClick={() => void toggleTag(t)}
                      title={selected ? `从该会话移除 #${t}` : `为该会话添加 #${t}`}
                    >
                      #{t}
                    </button>
                    <button
                      type="button"
                      className="catalog-chip-del"
                      disabled={busy}
                      title={`从全局标签库彻底删除 #${t}`}
                      onClick={(e) => {
                        e.stopPropagation();
                        void handleRemoveGlobal(t);
                      }}
                    >
                      <Trash2 size={10} />
                    </button>
                  </div>
                );
              })}
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
