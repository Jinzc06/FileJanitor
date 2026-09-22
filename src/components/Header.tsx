interface HeaderProps {
  aiEnabled: boolean;
  onToggleAi: (next: boolean) => void;
}

export default function Header({ aiEnabled, onToggleAi }: HeaderProps) {
  return (
    <header className="top">
      <div className="brand">
        <div className="brand-mark" aria-hidden="true">
          <svg
            width="24"
            height="24"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            strokeLinejoin="round"
          >
            <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />
            <path d="m9.5 13.5 2 2 3.5-3.5" />
          </svg>
        </div>
        <div>
          <h1>FileJanitor</h1>
          <p className="sub">本地文件整理 · 混合版本管理 · AI 可选</p>
        </div>
      </div>
      <label className="ai-toggle">
        <input
          type="checkbox"
          checked={aiEnabled}
          onChange={(e) => onToggleAi(e.target.checked)}
        />
        AI 整理（可选）
      </label>
    </header>
  );
}
