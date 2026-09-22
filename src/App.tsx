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
  SearchMatch,
  SearchMode,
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
/** 自动刷新的最小间隔：fs-watch 事件风暴时避免连续全量重扫。 */
const AUTO_REFRESH_MIN_INTERVAL = 2000;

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
  const [status, setStatus] = useState("就绪");
  const [busy, setBusy] = useState<string | null>(null);
  const [duplicates, setDuplicates] = useState<DuplicateGroup[]>([]);
  const [largeFiles, setLargeFiles] = useState<LargeFileEntry[]>([]);
  const [searchFocusTick, setSearchFocusTick] = useState(0);
  const [hasMore, setHasMore] = useState(false);
  const [dataDir, setDataDir] = useState("");
  const [preview, setPreview] = useState<FilePreview | null>(null);
  const [previewPath, setPreviewPath] = useState<string | null>(null);
  const [searchMode, setSearchMode] = useState<SearchMode>("name");
  const [contentResults, setContentResults] = useState<SearchMatch[]>([]);
  const fileOffsetRef = useRef(0);
  // Monotonic request id: a slow list_files response arriving after a
  // workspace switch or query change must not overwrite the newer results.
  const filesReqIdRef = useRef(0);
  // fs-watch auto-refresh bookkeeping (refs: the listener must see the
  // latest values without re-subscribing on every render).
  const busyRef = useRef<string | null>(null);
  const lastAutoRefreshRef = useRef(0);
  const pendingAutoRefreshRef = useRef(false);

  useEffect(() => {
    busyRef.current = busy;
  }, [busy]);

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
      const reqId = ++filesReqIdRef.current;
      const offset = append ? fileOffsetRef.current : 0;
      const list = await invoke<FileEntry[]>("list_files", {
        workspaceId: activeId,
        // Content mode searches file contents, not the listing
        query: searchMode === "name" ? query || null : null,
        max: PAGE_SIZE,
        offset,
      });
      if (reqId !== filesReqIdRef.current) return; // superseded by a newer request
      setFiles((prev) => (append ? [...prev, ...list] : list));
      fileOffsetRef.current = offset + list.length;
      setHasMore(list.length === PAGE_SIZE);
    },
    [activeId, query, searchMode],
  );

  /** Refresh keeping how far the user has paged: an fs-watch auto refresh
   * that silently shrank a 3-page list back to page 1 would hide files the
   * user may be basing selections on. */
  const refreshLoadedFiles = useCallback(async () => {
    const count = fileOffsetRef.current;
    if (count <= PAGE_SIZE || !activeId) {
      return refreshFiles(false);
    }
    const reqId = ++filesReqIdRef.current;
    const list = await invoke<FileEntry[]>("list_files", {
      workspaceId: activeId,
      query: searchMode === "name" ? query || null : null,
      max: count,
      offset: 0,
    });
    if (reqId !== filesReqIdRef.current) return;
    setFiles(list);
    fileOffsetRef.current = list.length;
    setHasMore(list.length === count);
  }, [activeId, query, searchMode, refreshFiles]);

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
  // Content mode runs the grep-like content search instead of re-listing.
  const searchTimerRef = useRef<number | null>(null);
  useEffect(() => {
    if (tab !== "files" && tab !== "versions") return;
    if (searchTimerRef.current) window.clearTimeout(searchTimerRef.current);
    searchTimerRef.current = window.setTimeout(
      () => {
        if (searchMode === "content") {
          const q = query.trim();
          if (!q || !activeId) {
            setContentResults([]);
            return;
          }
          invoke<SearchMatch[]>("search_files", {
            workspaceId: activeId,
            query: q,
          })
            .then((res) => {
              setContentResults(res);
              setStatus(`内容搜索：${res.length} 处匹配`);
            })
            .catch((e) => setStatus(String(e)));
        } else {
          refreshFiles().catch((e) => setStatus(String(e)));
        }
      },
      query ? 300 : 0,
    );
    return () => {
      if (searchTimerRef.current) window.clearTimeout(searchTimerRef.current);
    };
  }, [tab, query, searchMode, activeId, refreshFiles]);

  // Auto-refresh when the backend watcher reports filesystem changes.
  // Each refresh is a full backend walk, so: never refresh while another
  // operation is in flight (queue one instead), and throttle bursts to at
  // most one auto-refresh per AUTO_REFRESH_MIN_INTERVAL.
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let timer: number | null = null;
    (async () => {
      try {
        unlisten = await listen("fs-changed", () => {
          if (tab !== "files" && tab !== "versions") return;
          if (busyRef.current) {
            pendingAutoRefreshRef.current = true;
            return;
          }
          const wait = Math.max(
            0,
            AUTO_REFRESH_MIN_INTERVAL - (Date.now() - lastAutoRefreshRef.current),
          );
          if (timer) window.clearTimeout(timer);
          timer = window.setTimeout(() => {
            lastAutoRefreshRef.current = Date.now();
            refreshLoadedFiles().catch((e) => setStatus(String(e)));
          }, 300 + wait);
        });
      } catch (e) {
        setStatus(String(e));
      }
    })();
    return () => {
      unlisten?.();
      if (timer) window.clearTimeout(timer);
    };
  }, [tab, refreshLoadedFiles]);

  // A refresh was queued while busy — run it once the app goes idle again.
  useEffect(() => {
    if (
      !busy &&
      pendingAutoRefreshRef.current &&
      (tab === "files" || tab === "versions")
    ) {
      pendingAutoRefreshRef.current = false;
      lastAutoRefreshRef.current = Date.now();
      refreshLoadedFiles().catch((e) => setStatus(String(e)));
    }
  }, [busy, tab, refreshLoadedFiles]);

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

  /** Switch workspace and clear per-workspace UI state. Search state is
   * per-workspace too: a leftover query would silently filter the new
   * workspace's listing. */
  function selectWorkspace(id: string) {
    setActiveId(id);
    setSelectedFiles(new Set());
    setPreview(null);
    setPreviewPath(null);
    setDuplicates([]);
    setLargeFiles([]);
    setContentResults([]);
    setPlan(null);
    setQuery("");
    setSearchMode("name");
  }

  async function addWorkspace() {
    try {
      const selected = await open({ directory: true, multiple: false });
      if (!selected || Array.isArray(selected)) return;
      const ws = await invoke<Workspace>("add_workspace", {
        path: selected,
        name: null,
      });
      setStatus(`已添加工作区：${ws.name}`);
      await refreshWorkspaces();
      selectWorkspace(ws.id);
    } catch (e) {
      setStatus(`添加工作区失败：${String(e)}`);
    }
  }

  async function removeWorkspace(id: string) {
    const name = workspaces.find((w) => w.id === id)?.name ?? id;
    const ok = await confirm(
      `确定移除工作区「${name}」？\n\n只是从 FileJanitor 移除，不会删除本机文件；该工作区的操作记录仍保留在下方「操作历史」中，可随时撤销。`,
      { title: "移除工作区", kind: "warning" },
    );
    if (!ok) return;
    try {
      await invoke("remove_workspace", { id });
      setStatus("工作区已移除");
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
      setStatus(`整理预览：${p.items.length} 项移动`);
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
      setStatus(`AI 整理预览：${p.items.length} 项移动`);
      setTab("organize");
    });
  }

  async function applyOrganize() {
    if (!activeId || !plan) return;
    const gitCount = plan.items.filter((i) => i.in_git).length;
    const gitWarning = gitCount
      ? `\n\n⚠️ 其中 ${gitCount} 项位于 Git 仓库内，移动会改变仓库工作树；这些文件建议改用 Git 通道管理。`
      : "";
    const ok = await confirm(
      `确认执行 ${plan.items.length} 项整理移动？${gitWarning}\n\n整理前自动快照已开启时，会先保存快照以便恢复。`,
      { title: "执行整理", kind: "warning" },
    );
    if (!ok) return;
    await run("正在执行整理…", async () => {
      await invoke("apply_organize", { workspaceId: activeId, plan });
      setStatus("整理已执行（可撤销）");
      setPlan(null);
      setSelectedFiles(new Set());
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
      const kindName =
        entry.kind === "review"
          ? "复核移动"
          : entry.kind === "cleanup"
            ? "空文件夹清理"
            : entry.kind === "restore"
              ? "复核区恢复"
              : "整理";
      setStatus(`已撤销${kindName}（${entry.moves.length} 项）`);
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
      setStatus(`找到 ${groups.length} 组重复文件（可释放 ${formatSize(total)}）`);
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
      setStatus(`找到 ${entries.length} 个大文件`);
    });
  }

  /** Move the selected files into a user-picked folder (in the workspace). */
  async function moveSelectedFiles() {
    if (!activeId || !active) return;
    const paths = [...selectedFiles].filter((p) =>
      files.some((f) => f.path === p && !f.is_dir),
    );
    if (paths.length === 0) {
      setStatus("先勾选要移动的文件");
      return;
    }
    const target = await open({
      directory: true,
      multiple: false,
      defaultPath: active.path,
      title: "选择目标文件夹（须在当前工作区内）",
    });
    if (!target || Array.isArray(target)) return;
    await run("生成移动预览…", async () => {
      const p = await invoke<OrganizePlan>("preview_move_files", {
        workspaceId: activeId,
        paths,
        targetDir: target,
      });
      setPlan(p);
      setStatus(`移动预览: ${p.items.length} 个文件`);
      setTab("organize");
    });
  }

  /** Mark the selected files as private: they become invisible to every
   * scan (listing, organize, dedupe, search, stats) and are never sent to
   * an AI provider — not even their names. Managed in 设置 → 隐私保护. */
  async function addPrivacyExclude() {
    if (!activeId) return;
    const paths = [...selectedFiles].filter((p) =>
      files.some((f) => f.path === p && !f.is_dir),
    );
    if (paths.length === 0) {
      setStatus("先勾选要标记为隐私的文件");
      return;
    }
    const ok = await confirm(
      `把选中的 ${paths.length} 个文件加入隐私排除？\n\n它们将不再出现在文件列表中，软件不会读取、整理、快照或把文件名发给 AI。可随时在「设置 → 隐私保护」移除排除项。`,
      { title: "加入隐私排除", kind: "warning" },
    );
    if (!ok) return;
    await run("加入隐私排除…", async () => {
      const list = await invoke<string[]>("add_privacy_exclude", { entries: paths });
      setStatus(`已加入隐私排除（共 ${list.length} 条）`);
      setSelectedFiles(new Set());
      setPreview(null);
      setPreviewPath(null);
      await refreshFiles();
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
      setStatus("请先勾选文件（Git 仓库内文件默认跳过）");
      return;
    }
    await run("创建快照…", async () => {
      const snap = await invoke<SnapshotMeta>("create_snapshot", {
        paths,
        label: `manual-${new Date().toISOString().slice(0, 19)}`,
      });
      setStatus(`快照已创建：${snap.label}`);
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
      setStatus(`已恢复 ${n} 个文件`);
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
      setStatus("快照已删除");
      await refreshSnapshots();
    });
  }

  // ── Git ─────────────────────────────────────────────────────

  async function loadGit() {
    const path = gitPath || active?.path;
    if (!path) {
      setStatus("请先输入 Git 仓库内的路径");
      return;
    }
    await run("读取 Git 状态…", async () => {
      const st = await invoke<GitStatus>("git_status", { path });
      setGitStatus(st);
      setCommitMsg(st.suggested_message);
      setCommitFiles(new Set(st.changed_files));
      setDiffContent("");
      setStatus(`Git：${st.branch} · ${st.changed_files.length} 处变更`);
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
      setStatus(`已提交 ${hash}`);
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
      setStatus(next ? "AI 已开启" : "AI 已关闭");
    } catch (e) {
      setStatus(String(e));
    }
  }

  async function toggleAutoSnapshot(next: boolean) {
    try {
      await invoke("set_auto_snapshot", { enabled: next });
      setAutoSnapshot(next);
      setStatus(
        next ? "整理前自动快照：已开启" : "整理前自动快照：已关闭",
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
            onRefreshFiles={() => refreshFiles()}
            onNotify={setStatus}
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
            searchFocusTick={searchFocusTick}
            searchMode={searchMode}
            contentResults={contentResults}
            onQueryChange={setQuery}
            onSearchModeChange={setSearchMode}
            onRefresh={() => refreshFiles()}
            onLoadMore={loadMoreFiles}
            onToggleSelect={toggleSelect}
            onSnapshotSelected={makeSnapshot}
            onClassifySelected={classifySelected}
            onScanDuplicates={scanDuplicates}
            onScanLargeFiles={scanLargeFiles}
            onMoveToReview={moveToReview}
            onMoveSelected={moveSelectedFiles}
            onPreviewFile={loadPreview}
            onClosePreview={closePreview}
            onRevealFile={revealFile}
            onOpenFile={openFile}
            onTrashSelected={trashSelected}
            onPreviewRename={previewRename}
            onAddPrivacy={addPrivacyExclude}
          />
        )}

        {tab === "organize" && (
          <OrganizePanel
            plan={plan}
            aiEnabled={aiEnabled}
            activeName={active?.name ?? null}
            activePath={active?.path ?? null}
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
