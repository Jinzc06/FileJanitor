import type { GitStatus } from "../types";

interface GitPanelProps {
  gitPath: string;
  gitStatus: GitStatus | null;
  commitMsg: string;
  diffContent: string;
  onGitPathChange: (p: string) => void;
  onLoadStatus: () => void;
  onLoadDiff: (file: string) => void;
  onCommitMsgChange: (msg: string) => void;
  onCommit: () => void;
}

export default function GitPanel({
  gitPath,
  gitStatus: st,
  commitMsg,
  diffContent,
  onGitPathChange,
  onLoadStatus,
  onLoadDiff,
  onCommitMsgChange,
  onCommit,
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
        <button onClick={onLoadStatus}>读取状态</button>
      </div>

      {st && (
        <>
          <p className="meta">
            {st.root} · branch <code>{st.branch}</code>
          </p>

          {st.changed_files.length > 0 && (
            <div className="file-chips">
              {st.changed_files.map((f) => (
                <button
                  key={f}
                  className="chip"
                  onClick={() => onLoadDiff(f)}
                >
                  {f}
                </button>
              ))}
            </div>
          )}

          <pre className="code">{st.porcelain || "(clean)"}</pre>

          {diffContent && (
            <pre className="code diff-view">{diffContent}</pre>
          )}

          <label className="block">
            Commit message
            <textarea
              value={commitMsg}
              onChange={(e) => onCommitMsgChange(e.target.value)}
              rows={3}
            />
          </label>
          <button onClick={onCommit}>本地 Commit</button>
        </>
      )}
    </section>
  );
}