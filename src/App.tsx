import { useCallback, useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import "./App.css";

type Workspace = {
  id: string;
  name: string;
  path: string;
  created_at: string;
};

type FileEntry = {
  path: string;
  relative_path: string;
  name: string;
  extension: string;
  size: number;
  modified_ms: number;
  is_dir: boolean;
  in_git: boolean;
};

type OrganizePlanItem = {
  from: string;
  to: string;
  reason: string;
};

type OrganizePlan = { items: OrganizePlanItem[] };

type SnapshotMeta = {
  id: string;
  label: string;
  created_at: string;
  files: { original_path: string; size: number }[];
};

type GitStatus = {
  root: string;
  branch: string;
  porcelain: string;
  changed_files: string[];
  suggested_message: string;
};

type Tab = "workspaces" | "files" | "organize" | "versions" | "git";

function formatSize(n: number) {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / 1024 / 1024).toFixed(1)} MB`;
}

function App() {
  const [tab, setTab] = useState<Tab>("workspaces");
  const [workspaces, setWorkspaces] = useState<Workspace[]>([]);
  const [activeId, setActiveId] = useState<string>("");
  const [files, setFiles] = useState<FileEntry[]>([]);
  const [query, setQuery] = useState("");
  const [plan, setPlan] = useState<OrganizePlan | null>(null);
  const [snapshots, setSnapshots] = useState<SnapshotMeta[]>([]);
  const [selectedFiles, setSelectedFiles] = useState<Set<string>>(new Set());
  const [gitPath, setGitPath] = useState("");
  const [gitStatus, setGitStatus] = useState<GitStatus | null>(null);
  const [commitMsg, setCommitMsg] = useState("");
  const [aiEnabled, setAiEnabled] = useState(false);
  const [status, setStatus] = useState("Ready");
  const [duplicates, setDuplicates] = useState<string[][]>([]);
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

  useEffect(() => {
    (async () => {
      try {
        const info = await invoke<{
          data_dir: string;
          ai_enabled: boolean;
        }>("get_app_info");
        setDataDir(info.data_dir);
        setAiEnabled(info.ai_enabled);
        await refreshWorkspaces();
        await refreshSnapshots();
      } catch (e) {
        setStatus(String(e));
      }
    })();
  }, []);

  useEffect(() => {
    if (tab === "files" || tab === "versions") {
      refreshFiles().catch((e) => setStatus(String(e)));
    }
  }, [tab, refreshFiles]);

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
    try {
      await invoke("remove_workspace", { id });
      setStatus("Workspace removed");
      await refreshWorkspaces();
    } catch (e) {
      setStatus(String(e));
    }
  }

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

  function toggleSelect(path: string) {
    setSelectedFiles((prev) => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });
  }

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
    try {
      const n = await invoke<number>("restore_snapshot", { id });
      setStatus(`Restored ${n} files`);
      await refreshFiles();
    } catch (e) {
      setStatus(String(e));
    }
  }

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
      setStatus(`Git: ${st.branch} · ${st.changed_files.length} changes`);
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
      await loadGit();
    } catch (e) {
      setStatus(String(e));
    }
  }

  async function toggleAi(next: boolean) {
    try {
      await invoke("set_ai_enabled", { enabled: next });
      setAiEnabled(next);
      setStatus(next ? "AI plugin enabled (stub)" : "AI plugin disabled");
    } catch (e) {
      setStatus(String(e));
    }
  }

  return (
    <div className="app">
      <header className="top">
        <div>
          <h1>FileJanitor</h1>
          <p className="sub">本地文件整理 · 混合版本管理 · AI 可选</p>
        </div>
        <label className="ai-toggle">
          <input
            type="checkbox"
            checked={aiEnabled}
            onChange={(e) => toggleAi(e.target.checked)}
          />
          AI 整理（可选）
        </label>
      </header>

      <nav className="tabs">
        {(
          [
            ["workspaces", "工作区"],
            ["files", "文件"],
            ["organize", "整理"],
            ["versions", "版本"],
            ["git", "Git"],
          ] as const
        ).map(([id, label]) => (
          <button
            key={id}
            className={tab === id ? "tab active" : "tab"}
            onClick={() => setTab(id)}
          >
            {label}
          </button>
        ))}
      </nav>

      <main className="main">
        {tab === "workspaces" && (
          <section className="panel">
            <div className="row">
              <button onClick={addWorkspace}>添加本机文件夹</button>
              <button onClick={undoOrganize}>撤销上次整理</button>
            </div>
            <ul className="list">
              {workspaces.map((w) => (
                <li
                  key={w.id}
                  className={w.id === activeId ? "item active" : "item"}
                >
                  <button className="linkish" onClick={() => setActiveId(w.id)}>
                    <strong>{w.name}</strong>
                    <span>{w.path}</span>
                  </button>
                  <button className="danger" onClick={() => removeWorkspace(w.id)}>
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
        )}

        {tab === "files" && (
          <section className="panel">
            <div className="row">
              <input
                placeholder="搜索文件名…"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
              />
              <button onClick={() => refreshFiles()}>刷新</button>
              <button onClick={makeSnapshot}>快照所选</button>
              <button onClick={scanDuplicates}>查重</button>
            </div>
            {!active && <p className="empty">先选择一个工作区</p>}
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
                            onChange={() => toggleSelect(f.path)}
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
            {duplicates.length > 0 && (
              <div className="dupes">
                <h3>重复组（{duplicates.length}）</h3>
                {duplicates.slice(0, 5).map((g, i) => (
                  <pre key={i}>{g.join("\n")}</pre>
                ))}
              </div>
            )}
          </section>
        )}

        {tab === "organize" && (
          <section className="panel">
            <div className="row">
              <button onClick={previewOrganize} disabled={!activeId}>
                预览默认规则整理
              </button>
              <button onClick={applyOrganize} disabled={!plan?.items.length}>
                确认执行
              </button>
            </div>
            {aiEnabled && (
              <p className="hint">
                AI 已开启：当前版本仍使用规则引擎；后续接入分类/命名建议插件。
              </p>
            )}
            {!plan && <p className="empty">点击预览，查看将要移动的文件。</p>}
            {plan && (
              <ul className="list">
                {plan.items.map((it) => (
                  <li key={it.from} className="item col">
                    <code>{it.from}</code>
                    <span>→ {it.to}</span>
                    <em>{it.reason}</em>
                  </li>
                ))}
                {plan.items.length === 0 && (
                  <li className="empty">工作区根目录没有匹配规则的文件。</li>
                )}
              </ul>
            )}
          </section>
        )}

        {tab === "versions" && (
          <section className="panel">
            <div className="row">
              <button onClick={refreshSnapshots}>刷新快照</button>
              <button onClick={makeSnapshot}>从文件页所选创建</button>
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
                  <button onClick={() => restoreSnap(s.id)}>回滚</button>
                </li>
              ))}
              {snapshots.length === 0 && (
                <li className="empty">暂无快照。Git 路径默认走 Git 通道。</li>
              )}
            </ul>
          </section>
        )}

        {tab === "git" && (
          <section className="panel">
            <div className="row">
              <input
                className="grow"
                placeholder="Git 仓库路径（默认当前工作区）"
                value={gitPath}
                onChange={(e) => setGitPath(e.target.value)}
              />
              <button onClick={loadGit}>读取状态</button>
            </div>
            {gitStatus && (
              <>
                <p className="meta">
                  {gitStatus.root} · branch <code>{gitStatus.branch}</code>
                </p>
                <pre className="code">{gitStatus.porcelain || "(clean)"}</pre>
                <label className="block">
                  Commit message
                  <textarea
                    value={commitMsg}
                    onChange={(e) => setCommitMsg(e.target.value)}
                    rows={3}
                  />
                </label>
                <button onClick={doCommit}>本地 Commit</button>
              </>
            )}
          </section>
        )}
      </main>

      <footer className="status">{status}</footer>
    </div>
  );
}

export default App;
