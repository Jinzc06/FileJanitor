interface HeaderProps {
  aiEnabled: boolean;
  onToggleAi: (next: boolean) => void;
}

export default function Header({ aiEnabled, onToggleAi }: HeaderProps) {
  return (
    <header className="top">
      <div>
        <h1>FileJanitor</h1>
        <p className="sub">本地文件整理 · 混合版本管理 · AI 可选</p>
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