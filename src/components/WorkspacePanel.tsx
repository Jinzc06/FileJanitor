import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { confirm } from "@tauri-apps/plugin-dialog";
import type { UndoEntry, Workspace } from "../types";

interface WorkspacePanelProps {
  workspaces: Workspace[];
  activeId: string;
  dataDir: string;
  busy: string | null;
  onSetActive: (id: string) => void;
  onAdd: () => void;
  onRemove: (id: string) => void;
  onUndoOrganize: () => void;
  onRefreshFiles: () => void;
  onNotify: (msg: string) => void;
}

function kindLabel(kind: string): string {
  switch (kind) {
    case "organize":
      return "整理";
    case "review":
      return "复核移动";
    case "cleanup":
      return "空文件夹清理";
    case "restore":
      return "复核区恢复";
    default:
      return kind;
  }
}

function formatTime(iso: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
}

export default function WorkspacePanel({
  workspaces,
  activeId,
  dataDir,
  busy,
  onSetActive,
  onAdd,
  onRemove,
  onUndoOrganize,
  onRefreshFiles,
  onNotify,
}: WorkspacePanelProps) {
  const [history, setHistory] = useState<UndoEntry[]>([]);
  const [historyBusy, setHistoryBusy] = useState(false);

  const loadHistory = useCallback(async () => {
    try {
      const entries = await invoke<UndoEntry[]>("list_undo_history");
      setHistory(entries);
    } catch (e) {
      onNotify(String(e));
    }
  }, [onNotify]);

  useEffect(() => {
    loadHistory();
  }, [loadHistory, workspaces]);

  /** True when the entry's workspace is no longer registered (by id or path). */
  function isOrphaned(e: UndoEntry): boolean {
    return !workspaces.some(
      (w) => w.id === e.workspace_id || (e.workspace_path && w.path === e.workspace_path),
    );
  }

  async function undoEntry(e: UndoEntry) {
    const orphan = isOrphaned(e);
    const ok = await confirm(
      `撤销「${kindLabel(e.kind)}」（${e.moves.length} 项移动，来自工作区「${e.workspace_name ?? e.workspace_path ?? "未知"}」）？` +
        (orphan ? "\n\n该工作区已被移除，文件将移动回其原始位置。" : ""),
      { title: "撤销操作", kind: "warning" },
    );
    if (!ok) return;
    setHistoryBusy(true);
    try {
      await invoke("undo_entry", { id: e.id });
      onNotify(`已撤销${kindLabel(e.kind)}（${e.moves.length} 项）`);
      await loadHistory();
      onRefreshFiles();
    } catch (err) {
      onNotify(String(err));
    } finally {
      setHistoryBusy(false);
    }
  }

  return (
    <section className="panel">
      <div className="row">
        <button onClick={onAdd}>添加本机文件夹</button>
        <button
          className="secondary"
          onClick={onUndoOrganize}
          disabled={!activeId || !!busy}
        >
          撤销上次操作
        </button>
      </div>
      <ul className="list">
        {workspaces.map((w) => (
          <li
            key={w.id}
            className={w.id === activeId ? "item active" : "item"}
          >
            <button className="linkish" onClick={() => onSetActive(w.id)}>
              <strong>{w.name}</strong>
              <span>{w.path}</span>
            </button>
            <button className="danger" onClick={() => onRemove(w.id)}>
              移除
            </button>
          </li>
        ))}
        {workspaces.length === 0 && (
          <li className="empty">还没有工作区。添加课程/实验目录开始。</li>
        )}
      </ul>
      <p className="meta">数据目录：{dataDir || "…"}</p>

      <div className="setting-group history-group">
        <div className="row">
          <h3>操作历史</h3>
          <button
            className="small"
            onClick={loadHistory}
            disabled={historyBusy}
          >
            刷新
          </button>
        </div>
        {history.length === 0 ? (
          <p className="empty">暂无可撤销的操作。整理、复核移动、清理都会记录在这里。</p>
        ) : (
          <ul className="list">
            {history.map((e) => (
              <li key={e.id} className="item">
                <div>
                  <strong>
                    {kindLabel(e.kind)} · {e.moves.length} 项
                  </strong>
                  <span>
                    {e.workspace_name ?? e.workspace_path ?? "未知工作区"} ·{" "}
                    {formatTime(e.created_at)}
                    {isOrphaned(e) && <em className="muted">（工作区已移除）</em>}
                  </span>
                </div>
                <button
                  className="small secondary"
                  onClick={() => undoEntry(e)}
                  disabled={historyBusy}
                >
                  撤销
                </button>
              </li>
            ))}
          </ul>
        )}
      </div>
    </section>
  );
}
