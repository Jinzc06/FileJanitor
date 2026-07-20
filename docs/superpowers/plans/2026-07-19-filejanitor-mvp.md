# FileJanitor MVP Implementation Plan

> **For agentic workers:** Implement task-by-task. Steps use checkbox syntax.

**Goal:** Ship a local-first Tauri desktop MVP: workspaces, browse/search, rule organize (preview+apply+undo), snapshots, Git assist. No cloud.

**Architecture:** React/TS UI ↔ Tauri IPC ↔ Rust core; data under `~/.filejanitor/`.

**Tech Stack:** Tauri 2, React, TypeScript, Rust, conda env `FileJanitor` (Python for future AI plugin).

---

### Task 1: Project skeleton & config
- [x] Scaffold Tauri 2 + React-TS
- [x] Conda env `FileJanitor`
- [x] Design doc

### Task 2: Core P0 commands
- [x] Workspace add/list/remove
- [x] Index / list files
- [x] Rule organize preview + apply + undo
- [x] Snapshot create / list / restore
- [x] Git status + suggested commit message + commit

### Task 3: UI shell
- [x] Tabs: Workspaces / Files / Organize / Versions / Git
- [x] Wire invoke APIs

### Task 4: Verify & commit v0.1
- [x] `cargo check` / frontend build
- [x] Initial git commit (aa88e72)

---

## v0.2 Enhancements

### Task 5: AI module
- [x] `ai.rs` with `AiProvider` trait + `HeuristicProvider` + `LlmProvider`
- [x] LLM provider supports OpenAI-compatible API
- [x] AI-enhanced commit message (suggest_commit_message)
- [x] AI file classification (classify_file)
- [x] Settings UI for AI config (provider selection, LLM params)

### Task 6: Core fixes & new features
- [x] Recursive organize (WalkDir-based, max_depth=3)
- [x] Large file analysis (TOP-N with suggestions)
- [x] Git diff view in Git panel
- [x] Duplicate "move to review folder" action

### Task 7: Frontend refactor
- [x] Split App.tsx → 8 components (Header, TabNav, WorkspacePanel, FilePanel, OrganizePanel, VersionsPanel, GitPanel, SettingsPanel, StatusBar)
- [x] Shared types in `src/types.ts`

### Task 8: Backend tests
- [x] `rules.rs` tests: preview, apply, undo, recursive depth, already-sorted
- [x] `snapshot.rs` tests: create, list, restore, empty paths
- [x] `config.rs` tests: forbidden paths
- [x] 12 tests passing
