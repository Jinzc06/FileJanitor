import type { FileEntry, LargeFileEntry } from "../types";
import { formatSize } from "../types";

interface FilePanelProps {
  files: FileEntry[];
  query: string;
  activeName: string | null;
  selectedFiles: Set<string>;
  duplicates: string[][];
  largeFiles: LargeFileEntry[];
  busy: string | null;
  hasMore: boolean;
  onQueryChange: (q: string) => void;
  onRefresh: () => void;
  onLoadMore: () => void;
  onToggleSelect: (path: string) => void;
  onSnapshotSelected: () => void;
  onClassifySelected: () => void;
  onScanDuplicates: () => void;
  onScanLargeFiles: () => void;
  onMoveToReview: (group: string[]) => void;
}

export default function FilePanel({
  files,
  query,
  activeName,
  selectedFiles,
  duplicates,
  largeFiles,
  busy,
  hasMore,
  onQueryChange,
  onRefresh,
  onLoadMore,
  onToggleSelect,
  onSnapshotSelected,
  onClassifySelected,
  onScanDuplicates,
  onScanLargeFiles,
  onMoveToReview,
}: FilePanelProps) {
  return (
    <section className="panel">
      <div className="row">
        <input
          placeholder="搜索文件名…"
          value={query}
          onChange={(e) => onQueryChange(e.target.value)}
        />
        <button onClick={onRefresh} disabled={!!busy}>
          刷新
        </button>
        <button onClick={onSnapshotSelected} disabled={!!busy}>
          快照所选
        </button>
        <button onClick={onClassifySelected} disabled={!!busy}>
          AI 分类
        </button>
        <button onClick={onScanDuplicates} disabled={!!busy}>
          查重
        </button>
        <button onClick={onScanLargeFiles} disabled={!!busy}>
          大文件
        </button>
      </div>
      {!activeName && <p className="empty">先选择一个工作区</p>}
      <div className="table-wrap">
        <table>
          <thead>
            <tr>
              <th></th>
              <th>相对路径</th>
              <th>大小</th>
              <th>通道</th>
            </tr>
          </thead>
          <tbody>
            {files.map((f) => (
              <tr key={f.path}>
                <td>
                  {!f.is_dir && (
                    <input
                      type="checkbox"
                      checked={selectedFiles.has(f.path)}
                      onChange={() => onToggleSelect(f.path)}
                    />
                  )}
                </td>
                <td>
                  {f.is_dir ? "📁 " : ""}
                  {f.relative_path}
                </td>
                <td>{f.is_dir ? "—" : formatSize(f.size)}</td>
                <td>{f.in_git ? "Git" : "Snapshot"}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      <div className="row inline count-row">
        <span className="meta">
          已显示 {files.length} 项
          {hasMore ? "（还有更多）" : ""}
        </span>
        {hasMore && (
          <button className="small" onClick={onLoadMore} disabled={!!busy}>
            {busy ? "加载中…" : "加载更多"}
          </button>
        )}
      </div>

      {duplicates.length > 0 && (
        <div className="dupes">
          <h3>重复组（{duplicates.length}）</h3>
          {duplicates.slice(0, 10).map((g, i) => (
            <div key={i} className="dupe-group">
              <pre>{g.join("\n")}</pre>
              <button className="small" onClick={() => onMoveToReview(g)}>
                移到复核区
              </button>
            </div>
          ))}
        </div>
      )}

      {largeFiles.length > 0 && (
        <div className="large-files">
          <h3>大文件 TOP-{largeFiles.length}</h3>
          <div className="table-wrap">
            <table>
              <thead>
                <tr>
                  <th>文件</th>
                  <th>大小</th>
                  <th>建议</th>
                </tr>
              </thead>
              <tbody>
                {largeFiles.map((f) => (
                  <tr key={f.path}>
                    <td>{f.relative_path}</td>
                    <td>{formatSize(f.size)}</td>
                    <td>
                      {f.suggestion && (
                        <em className={f.size_mb > 100 ? "warn" : "muted"}>
                          {f.suggestion}
                        </em>
                      )}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </div>
      )}
    </section>
  );
}
