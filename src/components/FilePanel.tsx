import { useState } from "react";
import type { FileEntry, LargeFileEntry, FilePreview } from "../types";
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
  preview: FilePreview | null;
  previewPath: string | null;
  onQueryChange: (q: string) => void;
  onRefresh: () => void;
  onLoadMore: () => void;
  onToggleSelect: (path: string) => void;
  onSnapshotSelected: () => void;
  onClassifySelected: () => void;
  onScanDuplicates: () => void;
  onScanLargeFiles: () => void;
  onMoveToReview: (group: string[]) => void;
  onPreviewFile: (path: string) => void;
  onClosePreview: () => void;
  onRevealFile: (path: string) => void;
  onOpenFile: (path: string) => void;
  onTrashSelected: () => void;
}

type SortKey = "name" | "size" | "modified";
type SortDir = "asc" | "desc";

function formatTime(ms: number) {
  if (!ms) return "—";
  const d = new Date(ms);
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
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
  preview,
  previewPath,
  onQueryChange,
  onRefresh,
  onLoadMore,
  onToggleSelect,
  onSnapshotSelected,
  onClassifySelected,
  onScanDuplicates,
  onScanLargeFiles,
  onMoveToReview,
  onPreviewFile,
  onClosePreview,
  onRevealFile,
  onOpenFile,
  onTrashSelected,
}: FilePanelProps) {
  const [sortKey, setSortKey] = useState<SortKey>("name");
  const [sortDir, setSortDir] = useState<SortDir>("asc");

  function toggleSort(key: SortKey) {
    if (sortKey === key) {
      setSortDir((d) => (d === "asc" ? "desc" : "asc"));
    } else {
      setSortKey(key);
      setSortDir("asc");
    }
  }

  const sorted = [...files].sort((a, b) => {
    let cmp = 0;
    if (sortKey === "name") cmp = a.relative_path.localeCompare(b.relative_path);
    else if (sortKey === "size") cmp = (a.is_dir ? -1 : a.size) - (b.is_dir ? -1 : b.size);
    else cmp = a.modified_ms - b.modified_ms;
    return sortDir === "asc" ? cmp : -cmp;
  });

  const selectedCount = selectedFiles.size;
  const arrow = (key: SortKey) => (sortKey === key ? (sortDir === "asc" ? " ↑" : " ↓") : "");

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
        <button
          className="danger"
          onClick={onTrashSelected}
          disabled={selectedCount === 0 || !!busy}
        >
          移到废纸篓（{selectedCount}）
        </button>
      </div>
      {!activeName && <p className="empty">先选择一个工作区</p>}
      <div className="table-wrap">
        <table>
          <thead>
            <tr>
              <th></th>
              <th>
                <button className="sortable" onClick={() => toggleSort("name")}>
                  相对路径{arrow("name")}
                </button>
              </th>
              <th>
                <button className="sortable" onClick={() => toggleSort("size")}>
                  大小{arrow("size")}
                </button>
              </th>
              <th>
                <button className="sortable" onClick={() => toggleSort("modified")}>
                  修改时间{arrow("modified")}
                </button>
              </th>
              <th>通道</th>
              <th></th>
            </tr>
          </thead>
          <tbody>
            {sorted.map((f) => (
              <tr key={f.path} className={f.path === previewPath ? "row-active" : ""}>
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
                <td>{f.is_dir ? "—" : formatTime(f.modified_ms)}</td>
                <td>{f.in_git ? "Git" : "Snapshot"}</td>
                <td>
                  {!f.is_dir && (
                    <div className="row inline">
                      <button className="tiny" onClick={() => onPreviewFile(f.path)}>
                        预览
                      </button>
                      <button className="tiny" onClick={() => onRevealFile(f.path)}>
                        Finder
                      </button>
                      <button className="tiny" onClick={() => onOpenFile(f.path)}>
                        打开
                      </button>
                    </div>
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      <div className="row inline count-row">
        <span className="meta">
          已显示 {files.length} 项{hasMore ? "（还有更多）" : ""}（当前页排序）
        </span>
        {hasMore && (
          <button className="small" onClick={onLoadMore} disabled={!!busy}>
            {busy ? "加载中…" : "加载更多"}
          </button>
        )}
      </div>

      {preview && (
        <div className="preview-box">
          <div className="row inline">
            <strong>{previewPath ?? ""}</strong>
            {preview.isBinary ? (
              <em className="muted">二进制文件（{formatSize(preview.size)}），无法预览</em>
            ) : (
              <em className="muted">
                {formatSize(preview.size)}
                {preview.truncated ? "（已截断，仅显示前 64KB）" : ""}
              </em>
            )}
            <button className="small" onClick={onClosePreview}>
              关闭预览
            </button>
          </div>
          {!preview.isBinary && <pre className="code preview-code">{preview.content}</pre>}
        </div>
      )}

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
