import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { confirm, open } from "@tauri-apps/plugin-dialog";
import { openPath, revealItemInDir } from "@tauri-apps/plugin-opener";
import { listen } from "@tauri-apps/api/event";
import "./App.css";

import type {
  Workspace,
  FileEntry,
  OrganizePlan,
  SnapshotMeta,
  GitStatus,
  Tab,
  AppInfo,
  LargeFileEntry,
  UndoEntry,
  FilePreview,
  DuplicateGroup,
  RenameSpec,
} from "./types";
import { formatSize } from "./types";

import Header from "./components/Header";
import TabNav from "./components/TabNav";
import WorkspacePanel from "./components/WorkspacePanel";
import FilePanel from "./components/FilePanel";
import OrganizePanel from "./components/OrganizePanel";
import VersionsPanel from "./components/VersionsPanel";
import GitPanel from "./components/GitPanel";
import MaintenancePanel from "./components/MaintenancePanel";
import SettingsPanel from "./components/SettingsPanel";
import StatusBar from "./components/StatusBar";

const PAGE_SIZE = 500;

function App() {
  const [tab, setTab] = useState<Tab>("workspaces");
  const [workspaces, setWorkspaces] = useState<Workspace[]>([]);
  const [activeId, setActiveId] = useState("");
  const [files, setFiles] = useState<FileEntry[]>([]);
  const [query, setQuery] = useState("");
  const [plan, setPlan] = useState<OrganizePlan | null>(null);
  const [snapshots, setSnapshots] = useState<SnapshotMeta[]>([]);
  const [selectedFiles, setSelectedFiles] = useState<Set<string>>(new Set());
  const [gitPath, setGitPath] = useState("");
  const [gitStatus, setGitStatus] = useState<GitStatus | null>(null);
  const [commitMsg, setCommitMsg] = useState("");
  const [commitFiles, setCommitFiles] = useState<Set<string>>(new Set());
  const [diffContent, setDiffContent] = useState("");
  const [aiEnabled, setAiEnabled] = useState(false);
  const [autoSnapshot, setAutoSnapshot] = useState(true);
  const [status, setStatus] = useState("Ready");
  const [busy, setBusy] = useState<string | null>(null);
  const [duplicates, setDuplicates] = useState<DuplicateGroup[]>([]);
  const [largeFiles, setLargeFiles] = useState<LargeFileEntry[]>([]);
  const [searchFocusTick, setSearchFocusTick] = useState(0);
  const [hasMore, setHasMore] = useState(false);
  const [dataDir, setDataDir] = useState("");
  const [preview, setPreview] = useState<FilePreview | null>(null);
  const [previewPath, setPreviewPath] = useState<string | null>(null);
  const fileOffsetRef = useRef(0);

  const active = useMemo(
    () => workspaces.find((w) => w.id === activeId) ?? null,
    [workspaces, activeId],
  );

  /** Run an async op with a busy indicator; errors land in the status bar. */
  async function run(label: string, fn: () => Promise<void>) {
    setBusy(label);
    try {
      await fn();
    } catch (e) {
      setStatus(String(e));
    } finally {
      setBusy(null);
    }
  }

  const refreshWorkspaces = useCallback(async () => {
    const list = await invoke<Workspace[]>("list_workspaces");
    setWorkspaces(list);
    if (!activeId && list.length > 0) setActiveId(list[0].id);
    if (activeId && !list.some((w) => w.id === activeId)) {
      selectWorkspace(list[0]?.id ?? "");
    }
  }, [activeId]);

  const refreshFiles = useCallback(
    async (append = false) => {
      if (!activeId) {
        setFiles([]);
        setHasMore(false);
        fileOffsetRef.current = 0;
        return;
      }
      const offset = append ? fileOffsetRef.current : 0;
      const list = await invoke<FileEntry[]>("list_files", {
        workspaceId: activeId,
        query: query || null,
        max: PAGE_SIZE,
        offset,
      });
      setFiles((prev) => (append ? [...prev, ...list] : list));
      fileOffsetRef.current = offset + list.length;
      setHasMore(list.length === PAGE_SIZE);
    },
    [activeId, query],
  );

  const refreshSnapshots = useCallback(async () => {
    const list = await invoke<SnapshotMeta[]>("list_snapshots");
    setSnapshots(list);
  }, []);

  // Init
  useEffect(() => {
    (async () => {
      try {
        const info = await invoke<AppInfo>("get_app_info");
        setDataDir(info.data_dir);
        setAiEnabled(info.ai_enabled);
        const as = await invoke<boolean>("get_auto_snapshot");
        setAutoSnapshot(as);
        await refreshWorkspaces();
        await refreshSnapshots();
      } catch (e) {
        setStatus(String(e));
      }
    })();
  }, []);

  // Refresh files when tab changes to files/versions. Search input is
  // debounced so typing doesn't trigger a full backend walk per keystroke.
  const searchTimerRef = useRef<number | null>(null);
  useEffect(() => {
    if (tab !== "files" && tab !== "versions") return;
    if (searchTimerRef.current) window.clearTimeout(searchTimerRef.current);
    searchTimerRef.current = window.setTimeout(() => {
      refreshFiles().catch((e) => setStatus(String(e)));
    }, query ? 300 : 0);
    return () => {
      if (searchTimerRef.current) window.clearTimeout(searchTimerRef.current);
    };
  }, [tab, query, refreshFiles]);

  // Auto-refresh when the backend watcher reports filesystem changes.
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let timer: number | null = null;
    (async () => {
      try {
        unlisten = await listen("fs-changed", () => {
          if (tab !== "files" && tab !== "versions") return;
          if (timer) window.clearTimeout(timer);
          timer = window.setTimeout(() => {
            refreshFiles().catch((e) => setStatus(String(e)));
          }, 300);
        });
      } catch (e) {
        setStatus(String(e));
      }
    })();
    return () => {
      unlisten?.();
      if (timer) window.clearTimeout(timer);
    };
  }, [tab, refreshFiles]);

  // Keyboard shortcuts: ⌘/Ctrl+F focus search, ⌘/Ctrl+R refresh, ⌘/Ctrl+Enter apply plan.
  useEffect(() => {
    function onKey(e: KeyboardEvent) {
      const mod = e.metaKey || e.ctrlKey;
      if (!mod) return;
      const k = e.key.toLowerCase();
      if (k === "f") {
        e.preventDefault();
        setTab("files");
        setSearchFocusTick((t) => t + 1);
      } else if (k === "r") {
        e.preventDefault();
        if (tab === "files" || tab === "versions") {
          refreshFiles().catch((err) => setStatus(String(err)));
        }
      } else if (k === "enter" && tab === "organize" && (plan?.items.length ?? 0) > 0) {
        e.preventDefault();
        applyOrganize();
      }
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [tab, plan, refreshFiles]);

  // ── Workspace actions ──────────────────────────────────────

  /** Switch workspace and clear per-workspace UI state. */
  function selectWorkspace(id: string) {
    setActiveId(id);
    setSelectedFiles(new Set());
    setPreview(null);
    setPreviewPath(null);
    setDuplicates([]);
    setLargeFiles([]);
    setPlan(null);
  }

  async function addWorkspace() {
    const selected = await open({ directory: true, multiple: false });
    if (!selected || Array.isArray(selected)) return;
    try {
      const ws = await invoke<Workspace>("add_workspace", {
        path: selected,
        name: null,
      });
      setStatus(`Added workspace: ${ws.name}`);
      await refreshWorkspaces();
      selectWorkspace(ws.id);
    } catch (e) {
      setStatus(String(e));
    }
  }

  async function removeWorkspace(id: string) {
    const name = workspaces.find((w) => w.id === id)?.name ?? id;
    const ok = await confirm(
      `确定移除工作区「${name}」？\n\n只是从 FileJanitor 移除，不会删除本机文件。`,
      { title: "移除工作区", kind: "warning" },
    );
    if (!ok) return;
    try {
      await invoke("remove_workspace", { id });
      setStatus("Workspace removed");
      await refreshWorkspaces();
    } catch (e) {
      setStatus(String(e));
    }
  }

  // ── Organize ────────────────────────────────────────────────

  async function previewOrganize() {
    if (!activeId) return;
    await run("正在预览整理…", async () => {
      const p = await invoke<OrganizePlan>("preview_organize", {
        workspaceId: activeId,
        rules: null,
      });
      setPlan(p);
      setStatus(`Preview: ${p.items.length} moves`);
      setTab("organize");
    });
  }

  async function previewAiOrganize() {
    if (!activeId) return;
    await run("AI 智能整理中…", async () => {
      const p = await invoke<OrganizePlan>("preview_ai_organize", {
        workspaceId: activeId,
      });
      setPlan(p);
      setStatus(`AI 整理预览: ${p.items.length} moves`);
      setTab("organize");
    });
  }

  async function applyOrganize() {
    if (!activeId || !plan) return;
    const ok = await confirm(
      `确认执行 ${plan.items.length} 项整理移动？\n\n整理前自动快照已开启时，会先保存快照以便恢复。`,
      { title: "执行整理", kind: "warning" },
    );
    if (!ok) return;
    await run("正在执行整理…", async () => {
      await invoke("apply_organize", { workspaceId: activeId, plan });
      setStatus("Organize applied (undo available)");
      setPlan(null);
      await refreshFiles();
    });
  }

  async function undoOrganize() {
    if (!activeId) return;
    const ok = await confirm("撤销当前工作区最近一次整理或复核移动？", {
      title: "撤销操作",
      kind: "warning",
    });
    if (!ok) return;
    await run("正在撤销…", async () => {
      const entry = await invoke<UndoEntry>("undo_last_organize", {
        workspaceId: activeId,
      });
      setStatus(
        `已撤销 ${entry.kind === "review" ? "复核移动" : "整理"}（${entry.moves.length} 项）`,
      );
      await refreshFiles();
    });
  }

  // ── Files ───────────────────────────────────────────────────

  async function loadPreview(path: string) {
    await run("读取预览…", async () => {
      const p = await invoke<FilePreview>("read_file_preview", { path });
      setPreview(p);
      setPreviewPath(path);
      setStatus(p.isBinary ? "二进制文件，无法预览" : `预览：${path}`);
    });
  }

  function closePreview() {
    setPreview(null);
    setPreviewPath(null);
  }

  async function revealFile(path: string) {
    try {
      await revealItemInDir(path);
    } catch (e) {
      setStatus(String(e));
    }
  }

  async function openFile(path: string) {
    try {
      await openPath(path);
    } catch (e) {
      setStatus(String(e));
    }
  }

  async function trashSelected() {
    if (!activeId) return;
    const paths = [...selectedFiles];
    if (paths.length === 0) {
      setStatus("先勾选要删除的文件");
      return;
    }
    const ok = await confirm(
      `把选中的 ${paths.length} 个文件移到系统废纸篓？\n\n可从废纸篓恢复，但不再进入 FileJanitor 撤销记录。`,
      { title: "移到废纸篓", kind: "warning" },
    );
    if (!ok) return;
    await run("移入废纸篓…", async () => {
      const n = await invoke<number>("trash_files", {
        workspaceId: activeId,
        paths,
      });
      setStatus(`已移入废纸篓 ${n} 个文件`);
      setSelectedFiles(new Set());
      setPreview(null);
      await refreshFiles();
    });
  }

  async function scanDuplicates() {
    if (!activeId) return;
    await run("查重中…", async () => {
      const groups = await invoke<DuplicateGroup[]>("find_duplicates", {
        workspaceId: activeId,
      });
      setDuplicates(groups);
      const total = groups.reduce((s, g) => s + g.wasted, 0);
      setStatus(`Found ${groups.length} duplicate groups (可释放 ${formatSize(total)})`);
    });
  }

  async function previewRename(paths: string[], spec: RenameSpec) {
    if (!activeId) return;
    if (paths.length === 0) {
      setStatus("先勾选要重命名的文件");
      return;
    }
    await run("批量重命名预览…", async () => {
      const p = await invoke<OrganizePlan>("preview_batch_rename", {
        workspaceId: activeId,
        paths,
        spec,
      });
      setPlan(p);
      setStatus(`重命名预览: ${p.items.length} 个文件将改名`);
      setTab("organize");
    });
  }

  async function scanLargeFiles() {
    if (!activeId) return;
    await run("扫描大文件…", async () => {
      const entries = await invoke<LargeFileEntry[]>("find_large_files", {
        workspaceId: activeId,
        topN: 20,
      });
      setLargeFiles(entries);
      setStatus(`Found ${entries.length} large files`);
    });
  }

  async function moveToReview(group: string[]) {
    if (!activeId) return;
    const ok = await confirm(
      `把组内 ${group.length} 个重复文件中的 ${group.length - 1} 个移动到 _DuplicatesReview/ 文件夹？\n\n只移动文件，不会删除；可在「工作区」页撤销。`,
      { title: "移到复核区", kind: "warning" },
    );
    if (!ok) return;
    await run("移入复核区…", async () => {
      const msg = await invoke<string>("move_duplicates_to_review", {
        workspaceId: activeId,
        duplicateGroup: group,
      });
      setStatus(msg);
      await refreshFiles();
      // Re-scan duplicates after moving
      await scanDuplicates();
    });
  }

  async function loadMoreFiles() {
    await run("加载更多…", () => refreshFiles(true));
  }

  function toggleSelect(path: string) {
    setSelectedFiles((prev) => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });
  }

  // ── Snapshots ───────────────────────────────────────────────

  async function makeSnapshot() {
    const paths = [...selectedFiles].filter((p) =>
      files.some((f) => f.path === p && !f.is_dir),
    );
    if (paths.length === 0) {
      setStatus("Select files first (non-Git files only by default)");
      return;
    }
    await run("创建快照…", async () => {
      const snap = await invoke<SnapshotMeta>("create_snapshot", {
        paths,
        label: `manual-${new Date().toISOString().slice(0, 19)}`,
      });
      setStatus(`Snapshot created: ${snap.label}`);
      setSelectedFiles(new Set());
      await refreshSnapshots();
      setTab("versions");
    });
  }

  async function restoreSnap(id: string) {
    const snap = snapshots.find((s) => s.id === id);
    const label = snap?.label ?? id;
    const ok = await confirm(
      `回滚快照「${label}」？\n\n将用快照内容覆盖 ${snap?.files.length ?? 0} 个文件的当前内容（原文件会备份为 .bak-before-restore）。`,
      { title: "回滚快照", kind: "warning" },
    );
    if (!ok) return;
    await run("回滚快照…", async () => {
      const n = await invoke<number>("restore_snapshot", { id });
      setStatus(`Restored ${n} files`);
      await refreshFiles();
    });
  }

  async function deleteSnap(id: string) {
    const snap = snapshots.find((s) => s.id === id);
    const label = snap?.label ?? id;
    const ok = await confirm(
      `删除快照「${label}」？\n\n已保存的版本文件将一并删除，无法恢复。`,
      { title: "删除快照", kind: "warning" },
    );
    if (!ok) return;
    await run("删除快照…", async () => {
      await invoke("delete_snapshot", { id });
      setStatus("Snapshot deleted");
      await refreshSnapshots();
    });
  }

  // ── Git ─────────────────────────────────────────────────────

  async function loadGit() {
    const path = gitPath || active?.path;
    if (!path) {
      setStatus("Set a path inside a Git repo");
      return;
    }
    await run("读取 Git 状态…", async () => {
      const st = await invoke<GitStatus>("git_status", { path });
      setGitStatus(st);
      setCommitMsg(st.suggested_message);
      setCommitFiles(new Set(st.changed_files));
      setDiffContent("");
      setStatus(`Git: ${st.branch} · ${st.changed_files.length} changes`);
    });
  }

  async function loadDiff(file: string) {
    const path = gitPath || active?.path;
    if (!path) return;
    await run("读取 diff…", async () => {
      const diff = await invoke<string>("git_diff", { path, file });
      setDiffContent(diff);
    });
  }

  async function doCommit() {
    if (!gitStatus) return;
    if (commitFiles.size === 0) {
      setStatus("先勾选要提交的文件（或点「全选」）");
      return;
    }
    await run("提交中…", async () => {
      const hash = await invoke<string>("git_commit", {
        path: gitStatus.root,
        message: commitMsg,
        files: [...commitFiles],
      });
      setStatus(`Committed ${hash}`);
      setDiffContent("");
      setCommitFiles(new Set());
      await loadGit();
    });
  }

  function toggleCommitFile(path: string) {
    setCommitFiles((prev) => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });
  }

  function toggleAllCommitFiles() {
    setCommitFiles((prev) =>
      prev.size === (gitStatus?.changed_files.length ?? 0)
        ? new Set<string>()
        : new Set(gitStatus?.changed_files ?? []),
    );
  }

  // ── AI ──────────────────────────────────────────────────────

  async function classifySelected() {
    const selected = files.filter(
      (f) => !f.is_dir && selectedFiles.has(f.path),
    );
    if (selected.length === 0) {
      setStatus("先勾选文件，再点 AI 分类");
      return;
    }
    await run(`AI 分类中（${selected.length} 个）…`, async () => {
      const results = await invoke<[string, string | null][]>(
        "ai_classify_batch",
        { paths: selected.map((f) => f.path) },
      );
      const byPath = new Map(results);
      const hits = selected.filter((f) => byPath.get(f.path));
      if (hits.length === 0) {
        setStatus("AI 未识别所选文件");
        return;
      }
      setStatus(
        `AI 分类完成：${hits.length}/${selected.length} 个有建议（如 ${hits[0].relative_path} → ${byPath.get(hits[0].path)}）`,
      );
    });
  }

  async function toggleAi(next: boolean) {
    try {
      await invoke("set_ai_enabled", { enabled: next });
      setAiEnabled(next);
      setStatus(next ? "AI plugin enabled" : "AI plugin disabled");
    } catch (e) {
      setStatus(String(e));
    }
  }

  async function toggleAutoSnapshot(next: boolean) {
    try {
      await invoke("set_auto_snapshot", { enabled: next });
      setAutoSnapshot(next);
      setStatus(
        next
          ? "Auto-snapshot before organize: ON"
          : "Auto-snapshot before organize: OFF",
      );
    } catch (e) {
      setStatus(String(e));
    }
  }

  // ── Render ──────────────────────────────────────────────────

  return (
    <div className="app">
      <Header aiEnabled={aiEnabled} onToggleAi={toggleAi} />
      <TabNav tab={tab} onTabChange={setTab} />

      <main className="main">
        {tab === "workspaces" && (
          <WorkspacePanel
            workspaces={workspaces}
            activeId={activeId}
            dataDir={dataDir}
            busy={busy}
            onSetActive={selectWorkspace}
            onAdd={addWorkspace}
            onRemove={removeWorkspace}
            onUndoOrganize={undoOrganize}
          />
        )}

        {tab === "files" && (
          <FilePanel
            files={files}
            query={query}
            activeName={active?.name ?? null}
            selectedFiles={selectedFiles}
            duplicates={duplicates}
            largeFiles={largeFiles}
            busy={busy}
            hasMore={hasMore}
            preview={preview}
            previewPath={previewPath}
            onQueryChange={setQuery}
            onRefresh={() => refreshFiles()}
            onLoadMore={loadMoreFiles}
            onToggleSelect={toggleSelect}
            onSnapshotSelected={makeSnapshot}
            onClassifySelected={classifySelected}
            onScanDuplicates={scanDuplicates}
            onScanLargeFiles={scanLargeFiles}
            onMoveToReview={moveToReview}
            onPreviewFile={loadPreview}
            onClosePreview={closePreview}
            onRevealFile={revealFile}
            onOpenFile={openFile}
            onTrashSelected={trashSelected}
            onPreviewRename={previewRename}
            searchFocusTick={searchFocusTick}
          />
        )}

        {tab === "organize" && (
          <OrganizePanel
            plan={plan}
            aiEnabled={aiEnabled}
            activeName={active?.name ?? null}
            busy={busy}
            onPreview={previewOrganize}
            onPreviewAi={previewAiOrganize}
            onApply={applyOrganize}
          />
        )}

        {tab === "versions" && (
          <VersionsPanel
            snapshots={snapshots}
            onRefresh={refreshSnapshots}
            onCreateFromSelected={makeSnapshot}
            onRestore={restoreSnap}
            onDelete={deleteSnap}
          />
        )}

        {tab === "git" && (
          <GitPanel
            gitPath={gitPath}
            gitStatus={gitStatus}
            commitMsg={commitMsg}
            commitFiles={commitFiles}
            diffContent={diffContent}
            busy={busy}
            onGitPathChange={setGitPath}
            onLoadStatus={loadGit}
            onLoadDiff={loadDiff}
            onCommitMsgChange={setCommitMsg}
            onCommit={doCommit}
            onToggleCommitFile={toggleCommitFile}
            onToggleAllCommitFiles={toggleAllCommitFiles}
          />
        )}

        {tab === "maintain" && (
          <MaintenancePanel
            activeId={activeId}
            activeName={active?.name ?? null}
            busy={busy}
            onNotify={setStatus}
            onRefreshFiles={() => refreshFiles()}
          />
        )}

        {tab === "settings" && (
          <SettingsPanel
            aiEnabled={aiEnabled}
            autoSnapshot={autoSnapshot}
            dataDir={dataDir}
            onAiEnabledChange={toggleAi}
            onAutoSnapshotChange={toggleAutoSnapshot}
            onNotify={setStatus}
          />
        )}
      </main>

      <StatusBar status={status} busy={busy} />
    </div>
  );
}

export default App;
