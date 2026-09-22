import type { GitStatus } from "../types";

interface GitPanelProps {
  gitPath: string;
  gitStatus: GitStatus | null;
  commitMsg: string;
  commitFiles: Set<string>;
  diffContent: string;
  busy: string | null;
  onGitPathChange: (p: string) => void;
  onLoadStatus: () => void;
  onLoadDiff: (file: string) => void;
  onCommitMsgChange: (msg: string) => void;
  onCommit: () => void;
  onToggleCommitFile: (path: string) => void;
  onToggleAllCommitFiles: () => void;
}

export default function GitPanel({
  gitPath,
  gitStatus: st,
  commitMsg,
  commitFiles,
  diffContent,
  busy,
  onGitPathChange,
  onLoadStatus,
  onLoadDiff,
  onCommitMsgChange,
  onCommit,
  onToggleCommitFile,
  onToggleAllCommitFiles,
}: GitPanelProps) {
  return (
    <section className="panel">
      <div className="row">
        <input
          className="grow"
          placeholder="Git 仓库路径（默认当前工作区）"
          value={gitPath}
          onChange={(e) => onGitPathChange(e.target.value)}
        />
        <button onClick={onLoadStatus} disabled={!!busy}>
          读取状态
        </button>
      </div>

      {st && (
        <>
          <p className="meta">
            {st.root} · branch <code>{st.branch}</code>
          </p>

          {st.changed_files.length > 0 && (
            <div className="file-chips">
              <button
                className="chip"
                onClick={onToggleAllCommitFiles}
                title="全选 / 全不选"
              >
                {commitFiles.size === st.changed_files.length ? "全不选" : "全选"}
              </button>
              {st.changed_files.map((f) => (
                <span key={f} className="chip-wrap">
                  <input
                    type="checkbox"
                    checked={commitFiles.has(f)}
                    onChange={() => onToggleCommitFile(f)}
                    title="勾选后加入本次提交"
                  />
                  <button className="chip" onClick={() => onLoadDiff(f)}>
                    {f}
                  </button>
                </span>
              ))}
            </div>
          )}

          <pre className="code">{st.porcelain || "（无变更）"}</pre>

          {diffContent && (
            <pre className="code diff-view">{diffContent}</pre>
          )}

          <label className="block">
            提交信息（Commit message）
            <textarea
              value={commitMsg}
              onChange={(e) => onCommitMsgChange(e.target.value)}
              rows={3}
            />
          </label>
          <button onClick={onCommit} disabled={!!busy}>
            提交勾选文件（{commitFiles.size}）
          </button>
        </>
      )}
    </section>
  );
}
