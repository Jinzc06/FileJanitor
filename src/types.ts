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
};

export type OrganizePlan = { items: OrganizePlanItem[] };

export type OrganizeRule = {
  extension: string | null;
  name_contains: string | null;
  target_dir: string;
};

export type RulesInfo = { custom: boolean; rules: OrganizeRule[] };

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

export type Tab = "workspaces" | "files" | "organize" | "versions" | "git" | "settings";
export type AppInfo = { name: string; version: string; data_dir: string; ai_enabled: boolean };

export function formatSize(n: number) {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  if (n < 1024 * 1024 * 1024) return `${(n / 1024 / 1024).toFixed(1)} MB`;
  return `${(n / 1024 / 1024 / 1024).toFixed(2)} GB`;
}