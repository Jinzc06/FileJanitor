import type { Workspace } from "../types";

interface WorkspacePanelProps {
  workspaces: Workspace[];
  activeId: string;
  dataDir: string;
  busy: string | null;
  onSetActive: (id: string) => void;
  onAdd: () => void;
  onRemove: (id: string) => void;
  onUndoOrganize: () => void;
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
}: WorkspacePanelProps) {
  return (
    <section className="panel">
      <div className="row">
        <button onClick={onAdd}>添加本机文件夹</button>
        <button onClick={onUndoOrganize} disabled={!activeId || !!busy}>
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
    </section>
  );
}