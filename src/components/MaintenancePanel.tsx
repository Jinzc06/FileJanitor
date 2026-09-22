import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { confirm } from "@tauri-apps/plugin-dialog";
import type {
  ReviewItem,
  StaleFileEntry,
  UndoEntry,
  WorkspaceStats,
} from "../types";
import { formatSize } from "../types";

interface MaintenancePanelProps {
  activeId: string;
  activeName: string | null;
  busy: string | null;
  onNotify: (msg: string) => void;
  onRefreshFiles: () => void;
}

export default function MaintenancePanel({
  activeId,
  activeName,
  busy,
  onNotify,
  onRefreshFiles,
}: MaintenancePanelProps) {
  const [stats, setStats] = useState<WorkspaceStats | null>(null);
  const [emptyDirs, setEmptyDirs] = useState<string[]>([]);
  const [emptySel, setEmptySel] = useState<Set<string>>(new Set());
  const [staleDays, setStaleDays] = useState("180");
  const [staleFiles, setStaleFiles] = useState<StaleFileEntry[]>([]);
  const [staleSel, setStaleSel] = useState<Set<string>>(new Set());
  const [reviewItems, setReviewItems] = useState<ReviewItem[]>([]);
  // Local busy flag: the panel's operations don't go through the global
  // `run()` in App, so without this the buttons stay clickable while a
  // long scan is in flight and fire duplicate invokes.
  const [localBusy, setLocalBusy] = useState(false);

  const enabled = !!activeId;
  const blocked = !!busy || localBusy;

  async function run(_label: string, fn: () => Promise<void>) {
    setLocalBusy(true);
    try {
      await fn();
    } catch (e) {
      onNotify(String(e));
    } finally {
      setLocalBusy(false);
    }
  }

  // ── Stats ────────────────────────────────────────────────────

  async function loadStats() {
    if (!activeId) return;
    await run("统计中…", async () => {
      const s = await invoke<WorkspaceStats>("workspace_stats", {
        workspaceId: activeId,
      });
      setStats(s);
      onNotify(`统计完成：${s.total_files} 个文件，${formatSize(s.total_size)}`);
    });
  }

  // ── Empty dirs ───────────────────────────────────────────────

  async function scanEmptyDirs() {
    if (!activeId) return;
    await run("扫描空文件夹…", async () => {
      const dirs = await invoke<string[]>("find_empty_dirs", {
        workspaceId: activeId,
      });
      setEmptyDirs(dirs);
      setEmptySel(new Set());
      onNotify(`找到 ${dirs.length} 个空文件夹`);
    });
  }

  function toggleEmpty(dir: string) {
    setEmptySel((prev) => {
      const next = new Set(prev);
      if (next.has(dir)) next.delete(dir);
      else next.add(dir);
      return next;
    });
  }

  async function deleteSelectedEmptyDirs() {
    if (!activeId || emptySel.size === 0) return;
    const ok = await confirm(
      `把选中的 ${emptySel.size} 个空文件夹移入工作区内部暂存区（.filejanitor/trash）？\n\n可随时在「工作区」页撤销。`,
      { title: "删除空文件夹", kind: "warning" },
    );
    if (!ok) return;
    await run("清理空文件夹…", async () => {
      const entry = await invoke<UndoEntry>("delete_empty_dirs", {
        workspaceId: activeId,
        dirs: [...emptySel],
      });
      const skipped = emptySel.size - entry.moves.length;
      onNotify(
        `已清理 ${entry.moves.length} 个空文件夹（可撤销）` +
          (skipped > 0 ? `，${skipped} 个已不再为空、自动跳过` : ""),
      );
      await scanEmptyDirs();
    });
  }

  async function purgeTrash() {
    if (!activeId) return;
    const ok = await confirm(
      "永久删除工作区内部暂存区（.filejanitor/trash）里的所有内容？\n\n其中是被清理的空文件夹，删除后无法恢复（也不能撤销）。",
      { title: "清空暂存区", kind: "warning" },
    );
    if (!ok) return;
    await run("清空暂存区…", async () => {
      const n = await invoke<number>("purge_internal_trash", {
        workspaceId: activeId,
      });
      onNotify(`已永久清空暂存区 ${n} 项`);
    });
  }

  // ── Stale files ──────────────────────────────────────────────

  async function scanStale() {
    if (!activeId) return;
    const days = parseInt(staleDays, 10);
    if (!days || days <= 0) {
      onNotify("天数需为正整数");
      return;
    }
    await run(`扫描超过 ${days} 天未修改的文件…`, async () => {
      const files = await invoke<StaleFileEntry[]>("find_stale_files", {
        workspaceId: activeId,
        days,
      });
      setStaleFiles(files);
      setStaleSel(new Set());
      onNotify(`找到 ${files.length} 个过期文件`);
    });
  }

  function toggleStale(path: string) {
    setStaleSel((prev) => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });
  }

  async function trashSelectedStale() {
    if (!activeId || staleSel.size === 0) return;
    const ok = await confirm(
      `把选中的 ${staleSel.size} 个过期文件移到系统废纸篓？\n\n可从废纸篓恢复，但不再进入 FileJanitor 撤销记录。`,
      { title: "移到废纸篓", kind: "warning" },
    );
    if (!ok) return;
    await run("移入废纸篓…", async () => {
      const n = await invoke<number>("trash_files", {
        workspaceId: activeId,
        paths: [...staleSel],
      });
      onNotify(`已移入废纸篓 ${n} 个文件`);
      await scanStale();
      onRefreshFiles();
    });
  }

  // ── Review area ──────────────────────────────────────────────

  async function loadReview() {
    if (!activeId) return;
    await run("读取复核区…", async () => {
      const items = await invoke<ReviewItem[]>("list_review_items", {
        workspaceId: activeId,
      });
      setReviewItems(items);
      onNotify(`复核区 ${items.length} 个文件`);
    });
  }

  async function restoreReviewItem(path: string) {
    if (!activeId) return;
    const ok = await confirm("把该文件恢复到原始位置？\n\n原位置被占用时会自动加后缀，不会覆盖。", {
      title: "恢复文件",
    });
    if (!ok) return;
    await run("恢复中…", async () => {
      await invoke("restore_review_item", { workspaceId: activeId, path });
      onNotify("已恢复（可在工作区页撤销）");
      await loadReview();
      onRefreshFiles();
    });
  }

  async function trashReviewItem(path: string) {
    if (!activeId) return;
    const ok = await confirm("把该文件移到系统废纸篓？", {
      title: "删除复核区文件",
      kind: "warning",
    });
    if (!ok) return;
    await run("移入废纸篓…", async () => {
      await invoke("delete_review_item", { workspaceId: activeId, path });
      onNotify("已移入系统废纸篓");
      await loadReview();
      onRefreshFiles();
    });
  }

  return (
    <section className="panel">
      <h2>维护 · {activeName ?? "未选择工作区"}</h2>

      {/* Stats */}
      <div className="setting-group">
        <div className="row">
          <h3>工作区统计</h3>
          <button className="small" onClick={loadStats} disabled={!enabled || blocked}>
            刷新统计
          </button>
        </div>
        {stats ? (
          <>
            <div className="stat-cards">
              <div className="stat-card">
                <strong>{stats.total_files}</strong>
                <span>文件</span>
              </div>
              <div className="stat-card">
                <strong>{stats.total_dirs}</strong>
                <span>文件夹</span>
              </div>
              <div className="stat-card">
                <strong>{formatSize(stats.total_size)}</strong>
                <span>总大小</span>
              </div>
              <div className="stat-card">
                <strong>{stats.git_files}</strong>
                <span>Git 通道</span>
              </div>
            </div>
            {stats.by_category.length > 0 && (
              <div className="table-wrap">
                <table>
                  <thead>
                    <tr>
                      <th>分类</th>
                      <th>文件数</th>
                      <th>大小</th>
                    </tr>
                  </thead>
                  <tbody>
                    {stats.by_category.map((c) => (
                      <tr key={c.category}>
                        <td>{c.category}</td>
                        <td>{c.files}</td>
                        <td>{formatSize(c.size)}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
            {stats.top_dirs.length > 0 && (
              <p className="meta">
                最大目录：{" "}
                {stats.top_dirs
                  .slice(0, 5)
                  .map((d) => `${d.name} (${formatSize(d.size)})`)
                  .join(" · ")}
              </p>
            )}
          </>
        ) : (
          <p className="empty">点「刷新统计」查看分类与大小分布。</p>
        )}
      </div>

      {/* Empty dirs */}
      <div className="setting-group">
        <div className="row">
          <h3>空文件夹</h3>
          <button className="small" onClick={scanEmptyDirs} disabled={!enabled || blocked}>
            扫描
          </button>
          <button
            className="small danger"
            onClick={deleteSelectedEmptyDirs}
            disabled={emptySel.size === 0 || blocked}
          >
            清理所选（{emptySel.size}）
          </button>
          <button
            className="small danger"
            onClick={purgeTrash}
            disabled={!enabled || blocked}
            title="永久删除 .filejanitor/trash 中的内容"
          >
            清空暂存区
          </button>
        </div>
        {emptyDirs.length > 0 && (
          <div className="table-wrap">
            <table>
              <thead>
                <tr>
                  <th></th>
                  <th>路径</th>
                </tr>
              </thead>
              <tbody>
                {emptyDirs.map((d) => (
                  <tr key={d}>
                    <td>
                      <input
                        type="checkbox"
                        checked={emptySel.has(d)}
                        onChange={() => toggleEmpty(d)}
                      />
                    </td>
                    <td>{d}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
        {emptyDirs.length === 0 && (
          <p className="empty">未扫描或没有空文件夹。</p>
        )}
      </div>

      {/* Stale files */}
      <div className="setting-group">
        <div className="row">
          <h3>过期文件</h3>
          <input
            className="num-input"
            value={staleDays}
            onChange={(e) => setStaleDays(e.target.value)}
            title="多少天未修改"
          />
          <span className="meta">天未修改</span>
          <button className="small" onClick={scanStale} disabled={!enabled || blocked}>
            扫描
          </button>
          <button
            className="small danger"
            onClick={trashSelectedStale}
            disabled={staleSel.size === 0 || blocked}
          >
            移到废纸篓（{staleSel.size}）
          </button>
        </div>
        {staleFiles.length > 0 && (
          <div className="table-wrap">
            <table>
              <thead>
                <tr>
                  <th></th>
                  <th>文件</th>
                  <th>大小</th>
                  <th>未修改</th>
                </tr>
              </thead>
              <tbody>
                {staleFiles.map((f) => (
                  <tr key={f.path}>
                    <td>
                      <input
                        type="checkbox"
                        checked={staleSel.has(f.path)}
                        onChange={() => toggleStale(f.path)}
                      />
                    </td>
                    <td>{f.relative_path}</td>
                    <td>{formatSize(f.size)}</td>
                    <td>{f.days_old} 天</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
        {staleFiles.length === 0 && (
          <p className="empty">未扫描或没有符合条件的文件。</p>
        )}
      </div>

      {/* Review area */}
      <div className="setting-group">
        <div className="row">
          <h3>复核区（_DuplicatesReview）</h3>
          <button className="small" onClick={loadReview} disabled={!enabled || blocked}>
            刷新
          </button>
        </div>
        {reviewItems.length > 0 ? (
          <div className="table-wrap">
            <table>
              <thead>
                <tr>
                  <th>文件</th>
                  <th>大小</th>
                  <th>原始位置</th>
                  <th></th>
                </tr>
              </thead>
              <tbody>
                {reviewItems.map((item) => (
                  <tr key={item.path}>
                    <td>{item.name}</td>
                    <td>{formatSize(item.size)}</td>
                    <td className="muted-cell">
                      {item.original_path ? (
                        <code>{item.original_path}</code>
                      ) : (
                        <em className="muted">未知</em>
                      )}
                    </td>
                    <td>
                      <div className="row inline">
                        <button
                          className="small"
                          disabled={!item.original_path}
                          title={item.original_path ? "恢复到原始位置" : "没有原始位置记录"}
                          onClick={() => restoreReviewItem(item.path)}
                        >
                          恢复
                        </button>
                        <button
                          className="small danger"
                          onClick={() => trashReviewItem(item.path)}
                        >
                          删除
                        </button>
                      </div>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        ) : (
          <p className="empty">复核区为空。查重后移到复核区的文件会出现在这里。</p>
        )}
      </div>
    </section>
  );
}
