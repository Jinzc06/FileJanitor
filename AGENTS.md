# Repository Guidelines

## Project Structure & Module Organization

FileJanitor is a local-first Tauri desktop app. The React/TypeScript frontend is in `src/`; shared types are in `src/types.ts`, the top-level UI is in `src/App.tsx`, and reusable views live in `src/components/`. The Rust backend is in `src-tauri/src/`, with filesystem indexing, rules, example-style learning, snapshots, Git integration, maintenance, AI, configuration, and file watching split into focused modules. Tauri packaging, capabilities, and icons are under `src-tauri/`. Product specifications and implementation plans are in `docs/superpowers/` (historical); `docs/PROJECT_MAP.md` is the up-to-date repository map maintained alongside the code. Keep generated `dist/`, `node_modules/`, and `src-tauri/target/` out of commits.

## Build, Test, and Development Commands

Run these from the repository root:

- `npm install` — install frontend and Tauri CLI dependencies.
- `npm run dev` — start the Vite frontend on port 1420.
- `npm run tauri dev` — run the full desktop application with the Rust backend.
- `npm run build` — type-check with `tsc` and create the Vite production bundle.
- `npm run tauri build` — build distributable desktop bundles.
- `cargo test --manifest-path src-tauri/Cargo.toml` — run Rust unit tests.
- `cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check` — verify Rust formatting before submitting.

## Coding Style & Naming Conventions

Use two spaces, double quotes, semicolons, and trailing commas in TypeScript, matching the existing files. Name React components and component files in PascalCase; use camelCase for functions, variables, and Tauri command payloads. Keep Rust formatted with `rustfmt`, use `snake_case` for modules/functions, and prefer small modules with typed `Result` errors. Preserve the existing preview → confirm → execute → undo pattern for filesystem mutations, and keep blocking filesystem work off the UI thread.

## Testing Guidelines

Backend tests are colocated with Rust modules in `src-tauri/src/` under `#[cfg(test)]`, and should use descriptive `test_*` names focused on behavior and edge cases. Run the full Rust suite after changes to indexing, path validation, snapshots, rules, style learning, Git, AI, or maintenance. Tests share a process-wide data directory (`FILEJANITOR_DATA_DIR`) serialized by `config::TEST_DATA_LOCK`; never assert absolute counts over the shared state — compare before/after deltas or check specific entries by hash. There is currently no JavaScript test runner or coverage threshold; use `npm run build` plus a focused `npm run tauri dev` smoke test for UI changes.

## Commit & Pull Request Guidelines

Follow the history’s Conventional Commit style: `feat: ...`, `fix: ...`, and concise imperative summaries. Keep commits focused. Pull requests should explain the user-visible behavior and safety implications, list commands/tests run, link the relevant issue or design document, and include screenshots or a short recording for UI changes. Never commit API keys, local workspace data, or generated build artifacts; AI credentials belong in the system keychain.
