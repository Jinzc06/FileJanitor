import { useCallback, useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { confirm, open } from "@tauri-apps/plugin-dialog";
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
} from "./types";

import Header from "./components/Header";
import TabNav from "./components/TabNav";
import WorkspacePanel from "./components/WorkspacePanel";
import FilePanel from "./components/FilePanel";
import OrganizePanel from "./components/OrganizePanel";
import VersionsPanel from "./components/VersionsPanel";
import GitPanel from "./components/GitPanel";
import SettingsPanel from "./components/SettingsPanel";
import StatusBar from "./components/StatusBar";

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
  const [diffContent, setDiffContent] = useState("");
  const [aiEnabled, setAiEnabled] = useState(false);
  const [autoSnapshot, setAutoSnapshot] = useState(true);
  const [status, setStatus] = useState("Ready");
  const [duplicates, setDuplicates] = useState<string[][]>([]);
  const [largeFiles, setLargeFiles] = useState<LargeFileEntry[]>([]);
  const [dataDir, setDataDir] = useState("");

  const active = useMemo(
    () => workspaces.find((w) => w.id === activeId) ?? null,
    [workspaces, activeId],
  );

  const refreshWorkspaces = useCallback(async () => {
    const list = await invoke<Workspace[]>("list_workspaces");
    setWorkspaces(list);
    if (!activeId && list.length > 0) setActiveId(list[0].id);
    if (activeId && !list.some((w) => w.id === activeId)) {
      setActiveId(list[0]?.id ?? "");
    }
  }, [activeId]);

  const refreshFiles = useCallback(async () => {
    if (!activeId) {
      setFiles([]);
      return;
    }
    const list = await invoke<FileEntry[]>("list_files", {
      workspaceId: activeId,
      query: query || null,
      max: 2000,
    });
    setFiles(list);
  }, [activeId, query]);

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

  // Refresh files when tab changes to files/versions
  useEffect(() => {
    if (tab === "files" || tab === "versions") {
      refreshFiles().catch((e) => setStatus(String(e)));
    }
  }, [tab, refreshFiles]);

  // ── Workspace actions ──────────────────────────────────────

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
      setActiveId(ws.id);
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
    try {
      const p = await invoke<OrganizePlan>("preview_organize", {
        workspaceId: activeId,
        rules: null,
      });
      setPlan(p);
      setStatus(`Preview: ${p.items.length} moves`);
      setTab("organize");
    } catch (e) {
      setStatus(String(e));
    }
  }

  async function applyOrganize() {
    if (!activeId || !plan) return;
    const ok = await confirm(
      `确认执行 ${plan.items.length} 项整理移动？\n\n整理前自动快照已开启时，会先保存快照以便恢复。`,
      { title: "执行整理", kind: "warning" },
    );
    if (!ok) return;
    try {
      await invoke("apply_organize", { workspaceId: activeId, plan });
      setStatus("Organize applied (undo available)");
      setPlan(null);
      await refreshFiles();
    } catch (e) {
      setStatus(String(e));
    }
  }

  async function undoOrganize() {
    try {
      await invoke("undo_last_organize");
      setStatus("Undo successful");
      await refreshFiles();
    } catch (e) {
      setStatus(String(e));
    }
  }

  // ── Files ───────────────────────────────────────────────────

  async function scanDuplicates() {
    if (!activeId) return;
    try {
      const groups = await invoke<string[][]>("find_duplicates", {
        workspaceId: activeId,
      });
      setDuplicates(groups);
      setStatus(`Found ${groups.length} duplicate groups`);
    } catch (e) {
      setStatus(String(e));
    }
  }

  async function scanLargeFiles() {
    if (!activeId) return;
    try {
      const entries = await invoke<LargeFileEntry[]>("find_large_files", {
        workspaceId: activeId,
        topN: 20,
      });
      setLargeFiles(entries);
      setStatus(`Found ${entries.length} large files`);
    } catch (e) {
      setStatus(String(e));
    }
  }

  async function moveToReview(group: string[]) {
    if (!activeId) return;
    const ok = await confirm(
      `把组内 ${group.length} 个重复文件中的 ${group.length - 1} 个移动到 _DuplicatesReview/ 文件夹？\n\n只移动文件，不会删除。`,
      { title: "移到复核区", kind: "warning" },
    );
    if (!ok) return;
    try {
      const msg = await invoke<string>("move_duplicates_to_review", {
        workspaceId: activeId,
        duplicateGroup: group,
      });
      setStatus(msg);
      await refreshFiles();
      // Re-scan duplicates after moving
      await scanDuplicates();
    } catch (e) {
      setStatus(String(e));
    }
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
    try {
      const snap = await invoke<SnapshotMeta>("create_snapshot", {
        paths,
        label: `manual-${new Date().toISOString().slice(0, 19)}`,
      });
      setStatus(`Snapshot created: ${snap.label}`);
      setSelectedFiles(new Set());
      await refreshSnapshots();
      setTab("versions");
    } catch (e) {
      setStatus(String(e));
    }
  }

  async function restoreSnap(id: string) {
    const snap = snapshots.find((s) => s.id === id);
    const label = snap?.label ?? id;
    const ok = await confirm(
      `回滚快照「${label}」？\n\n将用快照内容覆盖 ${snap?.files.length ?? 0} 个文件的当前内容（原文件会备份为 .bak-before-restore）。`,
      { title: "回滚快照", kind: "warning" },
    );
    if (!ok) return;
    try {
      const n = await invoke<number>("restore_snapshot", { id });
      setStatus(`Restored ${n} files`);
      await refreshFiles();
    } catch (e) {
      setStatus(String(e));
    }
  }

  async function deleteSnap(id: string) {
    const snap = snapshots.find((s) => s.id === id);
    const label = snap?.label ?? id;
    const ok = await confirm(
      `删除快照「${label}」？\n\n已保存的版本文件将一并删除，无法恢复。`,
      { title: "删除快照", kind: "warning" },
    );
    if (!ok) return;
    try {
      await invoke("delete_snapshot", { id });
      setStatus("Snapshot deleted");
      await refreshSnapshots();
    } catch (e) {
      setStatus(String(e));
    }
  }

  // ── Git ─────────────────────────────────────────────────────

  async function loadGit() {
    const path = gitPath || active?.path;
    if (!path) {
      setStatus("Set a path inside a Git repo");
      return;
    }
    try {
      const st = await invoke<GitStatus>("git_status", { path });
      setGitStatus(st);
      setCommitMsg(st.suggested_message);
      setDiffContent("");
      setStatus(`Git: ${st.branch} · ${st.changed_files.length} changes`);
    } catch (e) {
      setStatus(String(e));
    }
  }

  async function loadDiff(file: string) {
    const path = gitPath || active?.path;
    if (!path) return;
    try {
      const diff = await invoke<string>("git_diff", { path, file });
      setDiffContent(diff);
    } catch (e) {
      setStatus(String(e));
    }
  }

  async function doCommit() {
    if (!gitStatus) return;
    try {
      const hash = await invoke<string>("git_commit", {
        path: gitStatus.root,
        message: commitMsg,
      });
      setStatus(`Committed ${hash}`);
      setDiffContent("");
      await loadGit();
    } catch (e) {
      setStatus(String(e));
    }
  }

  // ── AI ──────────────────────────────────────────────────────

  async function classifySelected() {
    const file = files.find(
      (f) => !f.is_dir && selectedFiles.has(f.path),
    );
    if (!file) {
      setStatus("先勾选一个文件，再点 AI 分类");
      return;
    }
    try {
      const cat = await invoke<string | null>("ai_classify_file", {
        name: file.name,
        extension: file.extension,
        size: file.size,
      });
      setStatus(
        cat
          ? `AI 分类建议：${file.relative_path} → ${cat}`
          : `AI 未识别：${file.relative_path}`,
      );
    } catch (e) {
      setStatus(String(e));
    }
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
            onSetActive={setActiveId}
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
            onQueryChange={setQuery}
            onRefresh={refreshFiles}
            onToggleSelect={toggleSelect}
            onSnapshotSelected={makeSnapshot}
            onClassifySelected={classifySelected}
            onScanDuplicates={scanDuplicates}
            onScanLargeFiles={scanLargeFiles}
            onMoveToReview={moveToReview}
          />
        )}

        {tab === "organize" && (
          <OrganizePanel
            plan={plan}
            aiEnabled={aiEnabled}
            activeName={active?.name ?? null}
            onPreview={previewOrganize}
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
            diffContent={diffContent}
            onGitPathChange={setGitPath}
            onLoadStatus={loadGit}
            onLoadDiff={loadDiff}
            onCommitMsgChange={setCommitMsg}
            onCommit={doCommit}
          />
        )}

        {tab === "settings" && (
          <SettingsPanel
            aiEnabled={aiEnabled}
            autoSnapshot={autoSnapshot}
            dataDir={dataDir}
            onAiEnabledChange={toggleAi}
            onAutoSnapshotChange={toggleAutoSnapshot}
          />
        )}
      </main>

      <StatusBar status={status} />
    </div>
  );
}

export default App;