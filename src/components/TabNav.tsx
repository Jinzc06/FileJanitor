import type { ReactNode } from "react";
import type { Tab } from "../types";

interface TabNavProps {
  tab: Tab;
  onTabChange: (tab: Tab) => void;
}

const ICONS: Record<Tab, ReactNode> = {
  workspaces: (
    <>
      <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />
    </>
  ),
  files: (
    <>
      <path d="M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9z" />
      <path d="M14 3v6h6" />
      <path d="M9 14h6M9 17h4" />
    </>
  ),
  organize: (
    <>
      <path d="M12 3v8m0 0 3.5-3.5M12 11 8.5 7.5" />
      <path d="M4 15v3a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-3" />
    </>
  ),
  versions: (
    <>
      <circle cx="12" cy="12" r="9" />
      <path d="M12 7v5l3.5 2" />
    </>
  ),
  git: (
    <>
      <circle cx="6" cy="6" r="2.5" />
      <circle cx="6" cy="18" r="2.5" />
      <circle cx="18" cy="8" r="2.5" />
      <path d="M6 8.5v7M18 10.5c0 4.5-5.5 3.5-9.5 4" />
    </>
  ),
  maintain: (
    <path d="M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.77-3.77a6 6 0 0 1-7.94 7.94l-6.91 6.91a2.12 2.12 0 0 1-3-3l6.91-6.91a6 6 0 0 1 7.94-7.94l-3.76 3.76z" />
  ),
  settings: (
    <>
      <path d="M4 7h16M4 12h16M4 17h16" />
      <circle cx="9" cy="7" r="2" fill="currentColor" stroke="none" />
      <circle cx="15" cy="12" r="2" fill="currentColor" stroke="none" />
      <circle cx="8" cy="17" r="2" fill="currentColor" stroke="none" />
    </>
  ),
};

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
          <svg
            width="15"
            height="15"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.8"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            {ICONS[id]}
          </svg>
          {label}
        </button>
      ))}
    </nav>
  );
}
