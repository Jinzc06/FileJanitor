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
- [ ] Initial git commit
