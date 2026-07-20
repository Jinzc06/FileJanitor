import type { SnapshotMeta } from "../types";

interface VersionsPanelProps {
  snapshots: SnapshotMeta[];
  onRefresh: () => void;
  onCreateFromSelected: () => void;
  onRestore: (id: string) => void;
}

export default function VersionsPanel({
  snapshots,
  onRefresh,
  onCreateFromSelected,
  onRestore,
}: VersionsPanelProps) {
  return (
    <section className="panel">
      <div className="row">
        <button onClick={onRefresh}>刷新快照</button>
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
            <button onClick={() => onRestore(s.id)}>回滚</button>
          </li>
        ))}
        {snapshots.length === 0 && (
          <li className="empty">暂无快照。Git 路径默认走 Git 通道。</li>
        )}
      </ul>
    </section>
  );
}