import type { Tab } from "../types";

interface TabNavProps {
  tab: Tab;
  onTabChange: (tab: Tab) => void;
}

const TABS: readonly { id: Tab; label: string }[] = [
  { id: "workspaces", label: "工作区" },
  { id: "files", label: "文件" },
  { id: "organize", label: "整理" },
  { id: "versions", label: "版本" },
  { id: "git", label: "Git" },
  { id: "maintain", label: "维护" },
  { id: "settings", label: "设置" },
];

export default function TabNav({ tab, onTabChange }: TabNavProps) {
  return (
    <nav className="tabs">
      {TABS.map(({ id, label }) => (
        <button
          key={id}
          className={tab === id ? "tab active" : "tab"}
          onClick={() => onTabChange(id)}
        >
          {label}
        </button>
      ))}
    </nav>
  );
}