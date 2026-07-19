mod config;
mod git_bridge;
mod indexer;
mod rules;
mod snapshot;

use chrono::Utc;
use config::{
    ensure_inside_workspace, is_forbidden_path, load_config, load_undo, save_config, save_undo,
    AppResult, UndoEntry, Workspace,
};
use rules::{default_course_rules, OrganizePlan, OrganizeRule};
use serde::Serialize;
use std::path::PathBuf;
use uuid::Uuid;

#[derive(Serialize)]
struct AppInfo {
    name: String,
    version: String,
    data_dir: String,
    ai_enabled: bool,
}

#[tauri::command]
fn get_app_info() -> AppResult<AppInfo> {
    let cfg = load_config()?;
    Ok(AppInfo {
        name: "FileJanitor".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        data_dir: config::data_dir()?.to_string_lossy().to_string(),
        ai_enabled: cfg.ai_enabled,
    })
}

#[tauri::command]
fn list_workspaces() -> AppResult<Vec<Workspace>> {
    Ok(load_config()?.workspaces)
}

#[tauri::command]
fn add_workspace(path: String, name: Option<String>) -> AppResult<Workspace> {
    let p = PathBuf::from(&path);
    if !p.is_dir() {
        return Err(config::AppError::Message("Path is not a directory".into()));
    }
    if is_forbidden_path(&p) {
        return Err(config::AppError::Message(
            "Refusing to add protected/system path".into(),
        ));
    }
    let mut cfg = load_config()?;
    if cfg.workspaces.iter().any(|w| w.path == path) {
        return Err(config::AppError::Message("Workspace already exists".into()));
    }
    let ws = Workspace {
        id: Uuid::new_v4().to_string(),
        name: name
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                p.file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "Workspace".into())
            }),
        path,
        created_at: Utc::now().to_rfc3339(),
    };
    cfg.workspaces.push(ws.clone());
    save_config(&cfg)?;
    Ok(ws)
}

#[tauri::command]
fn remove_workspace(id: String) -> AppResult<()> {
    let mut cfg = load_config()?;
    let before = cfg.workspaces.len();
    cfg.workspaces.retain(|w| w.id != id);
    if cfg.workspaces.len() == before {
        return Err(config::AppError::Message("Workspace not found".into()));
    }
    save_config(&cfg)?;
    Ok(())
}

#[tauri::command]
fn list_files(
    workspace_id: String,
    query: Option<String>,
    max: Option<usize>,
) -> AppResult<Vec<indexer::FileEntry>> {
    let cfg = load_config()?;
    let ws = cfg
        .workspaces
        .iter()
        .find(|w| w.id == workspace_id)
        .ok_or_else(|| config::AppError::Message("Workspace not found".into()))?;
    indexer::list_files(ws, query.as_deref(), max.unwrap_or(2000))
}

#[tauri::command]
fn find_duplicates(workspace_id: String) -> AppResult<Vec<Vec<String>>> {
    let cfg = load_config()?;
    let ws = cfg
        .workspaces
        .iter()
        .find(|w| w.id == workspace_id)
        .ok_or_else(|| config::AppError::Message("Workspace not found".into()))?;
    let files = indexer::list_files(ws, None, 5000)?;
    Ok(indexer::find_duplicates(&files))
}

#[tauri::command]
fn get_default_rules() -> Vec<OrganizeRule> {
    default_course_rules()
}

#[tauri::command]
fn preview_organize(
    workspace_id: String,
    rules: Option<Vec<OrganizeRule>>,
) -> AppResult<OrganizePlan> {
    let cfg = load_config()?;
    let ws = cfg
        .workspaces
        .iter()
        .find(|w| w.id == workspace_id)
        .ok_or_else(|| config::AppError::Message("Workspace not found".into()))?;
    let rules = rules.unwrap_or_else(default_course_rules);
    rules::preview_organize(PathBuf::from(&ws.path).as_path(), &rules)
}

#[tauri::command]
fn apply_organize(workspace_id: String, plan: OrganizePlan) -> AppResult<UndoEntry> {
    let cfg = load_config()?;
    let ws = cfg
        .workspaces
        .iter()
        .find(|w| w.id == workspace_id)
        .ok_or_else(|| config::AppError::Message("Workspace not found".into()))?;

    for item in &plan.items {
        ensure_inside_workspace(PathBuf::from(&item.from).as_path(), &cfg.workspaces)?;
        ensure_inside_workspace(PathBuf::from(&item.to).as_path(), &cfg.workspaces)?;
    }

    if cfg.auto_snapshot_before_organize {
        let paths: Vec<String> = plan.items.iter().map(|i| i.from.clone()).collect();
        let _ = snapshot::create_snapshot(&paths, "before-organize");
    }

    let moves = rules::apply_organize(&plan)?;
    let entry = UndoEntry {
        id: Uuid::new_v4().to_string(),
        kind: "organize".into(),
        created_at: Utc::now().to_rfc3339(),
        moves,
    };
    let mut log = load_undo()?;
    log.entries.push(entry.clone());
    if log.entries.len() > 50 {
        let skip = log.entries.len() - 50;
        log.entries = log.entries.split_off(skip);
    }
    save_undo(&log)?;
    let _ = ws;
    Ok(entry)
}

#[tauri::command]
fn undo_last_organize() -> AppResult<String> {
    let mut log = load_undo()?;
    let entry = log
        .entries
        .pop()
        .ok_or_else(|| config::AppError::Message("Nothing to undo".into()))?;
    rules::undo_moves(&entry.moves)?;
    save_undo(&log)?;
    Ok(entry.id)
}

#[tauri::command]
fn create_snapshot(paths: Vec<String>, label: Option<String>) -> AppResult<snapshot::SnapshotMeta> {
    let cfg = load_config()?;
    for p in &paths {
        ensure_inside_workspace(PathBuf::from(p).as_path(), &cfg.workspaces)?;
    }
    snapshot::create_snapshot(&paths, label.as_deref().unwrap_or(""))
}

#[tauri::command]
fn list_snapshots() -> AppResult<Vec<snapshot::SnapshotMeta>> {
    snapshot::list_snapshots()
}

#[tauri::command]
fn restore_snapshot(id: String) -> AppResult<usize> {
    snapshot::restore_snapshot(&id)
}

#[tauri::command]
fn git_status(path: String) -> AppResult<git_bridge::GitStatus> {
    git_bridge::git_status(PathBuf::from(path).as_path())
}

#[tauri::command]
fn git_commit(path: String, message: String) -> AppResult<String> {
    git_bridge::git_commit(PathBuf::from(path).as_path(), &message)
}

#[tauri::command]
fn set_ai_enabled(enabled: bool) -> AppResult<()> {
    let mut cfg = load_config()?;
    cfg.ai_enabled = enabled;
    save_config(&cfg)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            get_app_info,
            list_workspaces,
            add_workspace,
            remove_workspace,
            list_files,
            find_duplicates,
            get_default_rules,
            preview_organize,
            apply_organize,
            undo_last_organize,
            create_snapshot,
            list_snapshots,
            restore_snapshot,
            git_status,
            git_commit,
            set_ai_enabled,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
