import { useEffect, useMemo, useRef, useState } from "react";
import type {
  DuplicateGroup,
  FileEntry,
  FilePreview,
  LargeFileEntry,
  RenameSpec,
  SearchMatch,
  SearchMode,
} from "../types";
import { formatSize } from "../types";

interface FilePanelProps {
  files: FileEntry[];
  query: string;
  activeName: string | null;
  selectedFiles: Set<string>;
  duplicates: DuplicateGroup[];
  largeFiles: LargeFileEntry[];
  busy: string | null;
  hasMore: boolean;
  preview: FilePreview | null;
  previewPath: string | null;
  searchFocusTick: number;
  searchMode: SearchMode;
  contentResults: SearchMatch[];
  onQueryChange: (q: string) => void;
  onSearchModeChange: (m: SearchMode) => void;
  onRefresh: () => void;
  onLoadMore: () => void;
  onToggleSelect: (path: string) => void;
  onSnapshotSelected: () => void;
  onClassifySelected: () => void;
  onScanDuplicates: () => void;
  onScanLargeFiles: () => void;
  onMoveToReview: (group: string[]) => void;
  onMoveSelected: () => void;
  onPreviewFile: (path: string) => void;
  onClosePreview: () => void;
  onRevealFile: (path: string) => void;
  onOpenFile: (path: string) => void;
  onTrashSelected: () => void;
  onPreviewRename: (paths: string[], spec: RenameSpec) => void;
  onAddPrivacy: () => void;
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
  searchFocusTick,
  searchMode,
  contentResults,
  onQueryChange,
  onSearchModeChange,
  onRefresh,
  onLoadMore,
  onToggleSelect,
  onSnapshotSelected,
  onClassifySelected,
  onScanDuplicates,
  onScanLargeFiles,
  onMoveToReview,
  onMoveSelected,
  onPreviewFile,
  onClosePreview,
  onRevealFile,
  onOpenFile,
  onTrashSelected,
  onPreviewRename,
  onAddPrivacy,
}: FilePanelProps) {
  const [sortKey, setSortKey] = useState<SortKey>("name");
  const [sortDir, setSortDir] = useState<SortDir>("asc");
  const [showRename, setShowRename] = useState(false);
  // Which member of each duplicate group to keep (rest go to review).
  const [keep, setKeep] = useState<Record<number, string>>({});
  const [renameSpec, setRenameSpec] = useState<RenameSpec>({
    find: "",
    replace: "",
    prefix: "",
    suffix: "",
    numbering: false,
    start: 1,
  });
  const searchRef = useRef<HTMLInputElement>(null);

  // New duplicate scan → reset keep choices
  useEffect(() => {
    setKeep({});
  }, [duplicates]);

  // ⌘/Ctrl+F focus
  useEffect(() => {
    if (searchFocusTick > 0) searchRef.current?.focus();
  }, [searchFocusTick]);

  function toggleSort(key: SortKey) {
    if (sortKey === key) {
      setSortDir((d) => (d === "asc" ? "desc" : "asc"));
    } else {
      setSortKey(key);
      setSortDir("asc");
    }
  }

  // Memoized: this component re-renders on any of its ~30 props, and the
  // sort copies + re-orders the whole (possibly multi-page) list each time.
  const sorted = useMemo(
    () =>
      [...files].sort((a, b) => {
        let cmp = 0;
        if (sortKey === "name") cmp = a.relative_path.localeCompare(b.relative_path);
        else if (sortKey === "size") cmp = (a.is_dir ? -1 : a.size) - (b.is_dir ? -1 : b.size);
        else cmp = a.modified_ms - b.modified_ms;
        return sortDir === "asc" ? cmp : -cmp;
      }),
    [files, sortKey, sortDir],
  );

  const selectedCount = selectedFiles.size;
  const arrow = (key: SortKey) => (sortKey === key ? (sortDir === "asc" ? " ↑" : " ↓") : "");

  return (
    <section className="panel">
      <div className="row toolbar">
        <input
          ref={searchRef}
          placeholder={
            searchMode === "name" ? "搜索文件名…（⌘F）" : "搜索文件内容…（⌘F）"
          }
          value={query}
          onChange={(e) => onQueryChange(e.target.value)}
        />
        <div className="search-mode" role="group" aria-label="搜索模式">
          <button
            className={searchMode === "name" ? "seg active" : "seg"}
            onClick={() => onSearchModeChange("name")}
          >
            文件名
          </button>
          <button
            className={searchMode === "content" ? "seg active" : "seg"}
            onClick={() => onSearchModeChange("content")}
          >
            内容
          </button>
        </div>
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
        <button onClick={() => setShowRename((v) => !v)} title="批量重命名所选文件">
          {showRename ? "收起重命名" : "批量重命名"}
        </button>
        <button
          onClick={onMoveSelected}
          disabled={selectedCount === 0 || !!busy}
          title="把勾选文件移动到工作区内的某个文件夹"
        >
          移动到…（{selectedCount}）
        </button>
        <button
          className="secondary"
          onClick={onAddPrivacy}
          disabled={selectedCount === 0 || !!busy}
          title="把勾选文件加入隐私排除：不再显示、不读取、不整理、不外发给 AI"
        >
          🔒 设为隐私（{selectedCount}）
        </button>
        <button
          className="danger"
          onClick={onTrashSelected}
          disabled={selectedCount === 0 || !!busy}
        >
          移到废纸篓（{selectedCount}）
        </button>
      </div>

      {showRename && (
        <div className="rename-bar">
          <input
            placeholder="查找"
            value={renameSpec.find}
            onChange={(e) => setRenameSpec({ ...renameSpec, find: e.target.value })}
          />
          <input
            placeholder="替换为"
            value={renameSpec.replace}
            onChange={(e) => setRenameSpec({ ...renameSpec, replace: e.target.value })}
          />
          <input
            placeholder="前缀"
            value={renameSpec.prefix}
            onChange={(e) => setRenameSpec({ ...renameSpec, prefix: e.target.value })}
          />
          <input
            placeholder="后缀（扩展名前）"
            value={renameSpec.suffix}
            onChange={(e) => setRenameSpec({ ...renameSpec, suffix: e.target.value })}
          />
          <label className="inline-label">
            <input
              type="checkbox"
              checked={renameSpec.numbering}
              onChange={(e) => setRenameSpec({ ...renameSpec, numbering: e.target.checked })}
            />
            编号 -001
          </label>
          <button
            className="small"
            disabled={!activeName || !!busy}
            onClick={() => onPreviewRename([...selectedFiles], renameSpec)}
          >
            预览重命名（{selectedCount}）
          </button>
          <button className="small" onClick={() => setShowRename(false)}>
            收起
          </button>
        </div>
      )}
      {!activeName && <p className="empty">先选择一个工作区</p>}
      {searchMode === "content" ? (
        <div className="content-results">
          {!query.trim() ? (
            <p className="empty">输入关键词，搜索工作区内文本文件的内容（自动跳过二进制与超大文件）。</p>
          ) : contentResults.length === 0 ? (
            <p className="empty">{busy ? "搜索中…" : "没有匹配的内容。"}</p>
          ) : (
            <ul className="list">
              {contentResults.map((m, i) => (
                <li key={`${m.path}:${m.line_number}:${i}`} className="item col">
                  <div className="row inline match-head">
                    <code>
                      {m.relative_path}:{m.line_number}
                    </code>
                    <button className="tiny" onClick={() => onPreviewFile(m.path)}>
                      预览
                    </button>
                    <button className="tiny" onClick={() => onOpenFile(m.path)}>
                      打开
                    </button>
                  </div>
                  <span className="match-line">{m.line}</span>
                </li>
              ))}
            </ul>
          )}
        </div>
      ) : (
        <>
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
              <tr
                key={f.path}
                className={
                  (f.path === previewPath ? "row-active" : "") +
                  (f.is_dir ? "" : " row-openable")
                }
                title={f.is_dir ? undefined : "双击以默认应用打开"}
                onDoubleClick={f.is_dir ? undefined : () => onOpenFile(f.path)}
              >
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
        </>
      )}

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
          <h3>
            重复组（{duplicates.length}）
            <span className="meta">
              {" "}
              共可释放 {formatSize(duplicates.reduce((s, g) => s + g.wasted, 0))}
            </span>
          </h3>
          {duplicates.map((g, i) => {
            const keepPath = keep[i] ?? g.paths[0];
            return (
              <div key={i} className="dupe-group">
                <div className="dupe-paths">
                  {g.paths.map((p) => (
                    <label
                      key={p}
                      className={
                        p === keepPath ? "dupe-path keep" : "dupe-path"
                      }
                    >
                      <input
                        type="radio"
                        name={`keep-${i}`}
                        checked={p === keepPath}
                        onChange={() =>
                          setKeep((prev) => ({ ...prev, [i]: p }))
                        }
                      />
                      <code>{p}</code>
                      {p === keepPath && <em className="keep-badge">保留</em>}
                    </label>
                  ))}
                </div>
                <div className="row inline">
                  <em className="muted">
                    {g.paths.length} 份 × {formatSize(g.bytes)}，可释放{" "}
                    {formatSize(g.wasted)}
                  </em>
                  <button
                    className="small"
                    onClick={() =>
                      onMoveToReview([
                        keepPath,
                        ...g.paths.filter((p) => p !== keepPath),
                      ])
                    }
                  >
                    保留所选，其余移到复核区
                  </button>
                </div>
              </div>
            );
          })}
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
