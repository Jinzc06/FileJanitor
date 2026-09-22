import type { SnapshotMeta } from "../types";

interface VersionsPanelProps {
  snapshots: SnapshotMeta[];
  onRefresh: () => void;
  onCreateFromSelected: () => void;
  onRestore: (id: string) => void;
  onDelete: (id: string) => void;
}

export default function VersionsPanel({
  snapshots,
  onRefresh,
  onCreateFromSelected,
  onRestore,
  onDelete,
}: VersionsPanelProps) {
  return (
    <section className="panel">
      <div className="row">
        <button className="secondary" onClick={onRefresh}>
          刷新快照
        </button>
        <button onClick={onCreateFromSelected}>从文件页所选创建</button>
      </div>
      <ul className="list">
        {snapshots.map((s) => (
          <li key={s.id} className="item">
            <div>
              <strong>{s.label}</strong>
              <span>
                {s.created_at} · {s.files.length} files
              </span>
            </div>
            <div className="row inline">
              <button onClick={() => onRestore(s.id)}>回滚</button>
              <button className="danger" onClick={() => onDelete(s.id)}>
                删除
              </button>
            </div>
          </li>
        ))}
        {snapshots.length === 0 && (
          <li className="empty">暂无快照。Git 路径默认走 Git 通道。</li>
        )}
      </ul>
    </section>
  );
}