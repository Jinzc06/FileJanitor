export type Workspace = {
  id: string;
  name: string;
  path: string;
  created_at: string;
};

export type FileEntry = {
  path: string;
  relative_path: string;
  name: string;
  extension: string;
  size: number;
  modified_ms: number;
  is_dir: boolean;
  in_git: boolean;
};

export type OrganizePlanItem = {
  from: string;
  to: string;
  reason: string;
  /** 源文件位于 Git 工作树内，移动会改变仓库工作树 */
  in_git?: boolean;
};

export type OrganizePlan = { items: OrganizePlanItem[]; note?: string | null };

export type OrganizeRule = {
  extension: string | null;
  name_contains: string | null;
  target_dir: string;
};

export type RulesInfo = { custom: boolean; rules: OrganizeRule[] };

/** 从示例文件夹学习到的整理风格（本地统计，未保存前不生效） */
export type LearnedRules = {
  rules: OrganizeRule[];
  files_scanned: number;
  files_with_target: number;
  report: string;
};

export type SnapshotMeta = {
  id: string;
  label: string;
  created_at: string;
  files: { original_path: string; size: number }[];
};

export type GitStatus = {
  root: string;
  branch: string;
  porcelain: string;
  changed_files: string[];
  suggested_message: string;
};

export type AiProviderConfig =
  | { type: "off" }
  | { type: "heuristic" }
  | { type: "llm"; endpoint: string; api_key: string; model: string; key_stored?: boolean };

export type UndoEntry = {
  id: string;
  kind: string;
  workspace_id: string | null;
  /** 记录时的工作区名称（移除工作区后仍可显示） */
  workspace_name?: string | null;
  /** 记录时的工作区根路径（移除工作区后的撤销边界） */
  workspace_path?: string | null;
  created_at: string;
  moves: { from: string; to: string }[];
};

export type LargeFileEntry = {
  path: string;
  relative_path: string;
  name: string;
  size: number;
  size_mb: number;
  suggestion: string;
};

export type DuplicateGroup = {
  paths: string[];
  bytes: number;
  wasted: number;
};

export type SearchMatch = {
  path: string;
  relative_path: string;
  line_number: number;
  line: string;
};

export type SearchMode = "name" | "content";

export type RenameSpec = {
  find: string;
  replace: string;
  prefix: string;
  suffix: string;
  numbering: boolean;
  start: number;
};

export type CategoryStat = { category: string; files: number; size: number };
export type DirStat = { name: string; files: number; size: number };
export type WorkspaceStats = {
  total_files: number;
  total_dirs: number;
  total_size: number;
  git_files: number;
  by_category: CategoryStat[];
  top_dirs: DirStat[];
};

export type StaleFileEntry = {
  path: string;
  relative_path: string;
  name: string;
  size: number;
  modified_ms: number;
  days_old: number;
};

export type ReviewItem = {
  path: string;
  name: string;
  size: number;
  modified_ms: number;
  original_path: string | null;
};

export type FilePreview = {
  content: string;
  truncated: boolean;
  isBinary: boolean;
  size: number;
};

export type Tab =
  | "workspaces"
  | "files"
  | "organize"
  | "versions"
  | "git"
  | "maintain"
  | "settings";
export type AppInfo = { name: string; version: string; data_dir: string; ai_enabled: boolean };

export function formatSize(n: number) {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  if (n < 1024 * 1024 * 1024) return `${(n / 1024 / 1024).toFixed(1)} MB`;
  return `${(n / 1024 / 1024 / 1024).toFixed(2)} GB`;
}