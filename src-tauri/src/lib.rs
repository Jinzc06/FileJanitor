mod ai;
mod categories;
mod config;
mod fs_watch;
mod git_bridge;
mod indexer;
mod maintain;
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

use ai::AiProviderConfig;

#[derive(Serialize)]
struct AppInfo {
    name: String,
    version: String,
    data_dir: String,
    ai_enabled: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FilePreview {
    content: String,
    truncated: bool,
    is_binary: bool,
    size: u64,
}

/// 读取文本文件前若干字节用于预览。二进制文件（含 NUL 字节）只返回标记。
#[tauri::command]
async fn read_file_preview(path: String, max_bytes: Option<u64>) -> AppResult<FilePreview> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let p = PathBuf::from(&path);
        ensure_inside_workspace(&p, &cfg.workspaces)?;
        if !p.is_file() {
            return Err(config::AppError::Message("Not a file".into()));
        }
        let meta = std::fs::metadata(&p)?;
        let limit = max_bytes.unwrap_or(64 * 1024).min(1024 * 1024) as usize;
        let mut buf = Vec::with_capacity(limit.min(meta.len() as usize + 1));
        let mut f = std::fs::File::open(&p)?;
        use std::io::Read;
        f.take(limit as u64).read_to_end(&mut buf)?;
        let is_binary = buf.contains(&0) || std::str::from_utf8(&buf).is_err();
        let content = if is_binary {
            String::new()
        } else {
            String::from_utf8_lossy(&buf).to_string()
        };
        Ok(FilePreview {
            content,
            truncated: (meta.len() as usize) > limit,
            is_binary,
            size: meta.len(),
        })
    })
    .await
    .map_err(|e| config::AppError::Message(format!("read_file_preview task failed: {e}")))?
}

/// 把当前配置导出为 JSON 文件（复制到用户指定位置）。
#[tauri::command]
fn export_config_to(path: String) -> AppResult<String> {
    let src = config::config_path()?;
    if !src.exists() {
        return Err(config::AppError::Message("No config file yet".into()));
    }
    let dest = PathBuf::from(&path);
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::copy(&src, &dest)?;
    Ok(dest.to_string_lossy().to_string())
}

/// 从 JSON 文件导入配置：先备份当前配置，再覆盖。导入后前端需重新加载。
#[tauri::command]
fn import_config_from(path: String) -> AppResult<String> {
    let src = PathBuf::from(&path);
    if !src.is_file() {
        return Err(config::AppError::Message("Config file not found".into()));
    }
    let raw = std::fs::read_to_string(&src)?;
    let parsed: config::AppConfig =
        serde_json::from_str(&raw).map_err(|e| config::AppError::Message(format!("Invalid config JSON: {e}")))?;

    let cfg_path = config::config_path()?;
    // Back up the current config before overwriting.
    if cfg_path.exists() {
        let stamp = Utc::now().format("%Y%m%d-%H%M%S");
        let bak = cfg_path.with_file_name(format!("config.json.bak-{stamp}"));
        std::fs::copy(&cfg_path, &bak)?;
    }
    config::save_config(&parsed)?;
    Ok(format!(
        "Imported {} workspaces; previous config backed up",
        parsed.workspaces.len()
    ))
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
    fs_watch::sync();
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
    fs_watch::sync();
    Ok(())
}

#[tauri::command]
async fn list_files(
    workspace_id: String,
    query: Option<String>,
    max: Option<usize>,
    offset: Option<usize>,
) -> AppResult<Vec<indexer::FileEntry>> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let ws = cfg
            .workspaces
            .iter()
            .find(|w| w.id == workspace_id)
            .ok_or_else(|| config::AppError::Message("Workspace not found".into()))?;
        indexer::list_files(ws, query.as_deref(), max.unwrap_or(2000), offset.unwrap_or(0))
    })
    .await
    .map_err(|e| config::AppError::Message(format!("list_files task failed: {e}")))?
}

#[tauri::command]
async fn find_duplicates(workspace_id: String) -> AppResult<Vec<indexer::DuplicateGroup>> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let ws = cfg
            .workspaces
            .iter()
            .find(|w| w.id == workspace_id)
            .ok_or_else(|| config::AppError::Message("Workspace not found".into()))?;
        let files = indexer::list_files(ws, None, 5000, 0)?;
        Ok(indexer::find_duplicates(&files))
    })
    .await
    .map_err(|e| config::AppError::Message(format!("find_duplicates task failed: {e}")))?
}

/// 批量重命名预览：生成与整理同格式的计划，确认后走同一套
/// 预览 → 执行 → 撤销 管线。
#[tauri::command]
async fn preview_batch_rename(
    workspace_id: String,
    paths: Vec<String>,
    spec: maintain::RenameSpec,
) -> AppResult<rules::OrganizePlan> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let ws = cfg
            .workspaces
            .iter()
            .find(|w| w.id == workspace_id)
            .ok_or_else(|| config::AppError::Message("Workspace not found".into()))?;
        maintain::preview_batch_rename(ws, &paths, &spec)
    })
    .await
    .map_err(|e| config::AppError::Message(format!("preview_batch_rename task failed: {e}")))?
}

#[tauri::command]
fn get_default_rules() -> Vec<OrganizeRule> {
    default_course_rules()
}

#[derive(Serialize)]
struct RulesInfo {
    /// true when a custom rule set is saved (false = built-in defaults)
    custom: bool,
    rules: Vec<OrganizeRule>,
}

#[tauri::command]
fn get_organize_rules() -> AppResult<RulesInfo> {
    let cfg = load_config()?;
    Ok(match cfg.organize_rules {
        Some(rules) => RulesInfo {
            custom: true,
            rules,
        },
        None => RulesInfo {
            custom: false,
            rules: default_course_rules(),
        },
    })
}

/// Persist custom rules (`Some`) or fall back to built-in defaults (`None`).
#[tauri::command]
fn set_organize_rules(rules: Option<Vec<OrganizeRule>>) -> AppResult<RulesInfo> {
    let mut cfg = load_config()?;
    cfg.organize_rules = rules;
    save_config(&cfg)?;
    get_organize_rules()
}

#[tauri::command]
async fn preview_organize(
    workspace_id: String,
    rules: Option<Vec<OrganizeRule>>,
) -> AppResult<OrganizePlan> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let ws = cfg
            .workspaces
            .iter()
            .find(|w| w.id == workspace_id)
            .ok_or_else(|| config::AppError::Message("Workspace not found".into()))?;
        // Explicit rules win; otherwise use saved custom rules, then defaults.
        let rules = match rules {
            Some(r) => r,
            None => cfg.organize_rules.clone().unwrap_or_else(default_course_rules),
        };
        rules::preview_organize(PathBuf::from(&ws.path).as_path(), &rules)
    })
    .await
    .map_err(|e| config::AppError::Message(format!("preview_organize task failed: {e}")))?
}

/// AI 智能整理：规则匹配 + AI 批量分类（含磁盘缓存），生成完整整理方案。
/// 分类只对规则未覆盖的文件进行，单次最多 `AI_ORGANIZE_MAX_FILES` 个。
#[tauri::command]
async fn preview_ai_organize(workspace_id: String) -> AppResult<OrganizePlan> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let ws = cfg
            .workspaces
            .iter()
            .find(|w| w.id == workspace_id)
            .ok_or_else(|| config::AppError::Message("Workspace not found".into()))?;
        let provider = ai::create_provider(&cfg.ai_provider);
        let rules = cfg.organize_rules.clone().unwrap_or_else(default_course_rules);
        rules::preview_ai_organize(
            PathBuf::from(&ws.path).as_path(),
            &rules,
            3,
            &|files| ai::classify_with_cache(provider.as_ref(), files),
        )
    })
    .await
    .map_err(|e| config::AppError::Message(format!("preview_ai_organize task failed: {e}")))?
}

#[tauri::command]
async fn apply_organize(workspace_id: String, plan: OrganizePlan) -> AppResult<UndoEntry> {
    tauri::async_runtime::spawn_blocking(move || {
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
            workspace_id: Some(ws.id.clone()),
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
        Ok(entry)
    })
    .await
    .map_err(|e| config::AppError::Message(format!("apply_organize task failed: {e}")))?
}

/// Undo the most recent recorded operation for `workspace_id` (or the most
/// recent one overall when no workspace is given). Paths are re-validated
/// against registered workspaces before anything is moved.
#[tauri::command]
fn undo_last_organize(workspace_id: Option<String>) -> AppResult<UndoEntry> {
    let cfg = load_config()?;
    let mut log = load_undo()?;
    let idx = log
        .entries
        .iter()
        .rposition(|e| match &workspace_id {
            Some(id) => e.workspace_id.as_deref() == Some(id.as_str()),
            None => true,
        })
        .ok_or_else(|| config::AppError::Message("没有可撤销的操作".into()))?;
    let entry = log.entries.remove(idx);

    for m in &entry.moves {
        ensure_inside_workspace(PathBuf::from(&m.to).as_path(), &cfg.workspaces)?;
        ensure_inside_workspace(PathBuf::from(&m.from).as_path(), &cfg.workspaces)?;
    }
    rules::undo_moves(&entry.moves)?;
    save_undo(&log)?;
    Ok(entry)
}

#[tauri::command]
async fn create_snapshot(paths: Vec<String>, label: Option<String>) -> AppResult<snapshot::SnapshotMeta> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        for p in &paths {
            ensure_inside_workspace(PathBuf::from(p).as_path(), &cfg.workspaces)?;
        }
        snapshot::create_snapshot(&paths, label.as_deref().unwrap_or(""))
    })
    .await
    .map_err(|e| config::AppError::Message(format!("create_snapshot task failed: {e}")))?
}

#[tauri::command]
fn list_snapshots() -> AppResult<Vec<snapshot::SnapshotMeta>> {
    snapshot::list_snapshots()
}

#[tauri::command]
async fn restore_snapshot(id: String) -> AppResult<usize> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        snapshot::restore_snapshot(&id, &cfg.workspaces)
    })
    .await
    .map_err(|e| config::AppError::Message(format!("restore_snapshot task failed: {e}")))?
}

#[tauri::command]
async fn delete_snapshot(id: String) -> AppResult<()> {
    tauri::async_runtime::spawn_blocking(move || snapshot::delete_snapshot(&id))
        .await
        .map_err(|e| config::AppError::Message(format!("delete_snapshot task failed: {e}")))?
}

#[tauri::command]
async fn git_status(path: String) -> AppResult<git_bridge::GitStatus> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let mut status = git_bridge::git_status(PathBuf::from(&path).as_path())?;
        if cfg.ai_enabled {
            let provider = ai::create_provider(&cfg.ai_provider);
            if !status.changed_files.is_empty() {
                let suggestion = provider.suggest_commit_message(&status.branch, &status.changed_files);
                if !suggestion.trim().is_empty() {
                    status.suggested_message = suggestion;
                }
            }
        }
        Ok(status)
    })
    .await
    .map_err(|e| config::AppError::Message(format!("git_status task failed: {e}")))?
}

#[tauri::command]
fn git_commit(path: String, message: String, files: Option<Vec<String>>) -> AppResult<String> {
    git_bridge::git_commit(PathBuf::from(path).as_path(), &message, files.as_deref())
}

#[tauri::command]
fn set_ai_enabled(enabled: bool) -> AppResult<()> {
    let mut cfg = load_config()?;
    cfg.ai_enabled = enabled;
    save_config(&cfg)
}

#[tauri::command]
fn get_ai_config() -> AppResult<AiProviderConfig> {
    Ok(load_config()?.ai_provider)
}

#[tauri::command]
fn set_ai_config(config: AiProviderConfig) -> AppResult<AiProviderConfig> {
    let mut cfg = load_config()?;
    let mut config = config;
    if let AiProviderConfig::Llm {
        api_key,
        key_stored,
        ..
    } = &mut config
    {
        if !api_key.is_empty() {
            // Store the key in the OS keychain; fall back to config.json
            // when the keychain is unavailable (headless CI, etc).
            match config::keychain_set("llm_api_key", api_key) {
                Ok(()) => {
                    *key_stored = true;
                    api_key.clear();
                }
                Err(e) => {
                    *key_stored = false;
                    eprintln!(
                        "[filejanitor] keychain unavailable ({e}); keeping key in config"
                    );
                }
            }
        } else if config::keychain_get("llm_api_key").is_some() {
            // Empty key but a keychain entry exists — keep using it even if
            // the client omitted the flag.
            *key_stored = true;
        }
    }
    cfg.ai_provider = config.clone();
    save_config(&cfg)?;
    Ok(config)
}

#[tauri::command]
fn clear_llm_key() -> AppResult<()> {
    let mut cfg = load_config()?;
    if let AiProviderConfig::Llm {
        api_key,
        key_stored,
        ..
    } = &mut cfg.ai_provider
    {
        let _ = config::keychain_delete("llm_api_key");
        *key_stored = false;
        api_key.clear();
    }
    save_config(&cfg)
}

#[tauri::command]
fn set_auto_snapshot(enabled: bool) -> AppResult<()> {
    let mut cfg = load_config()?;
    cfg.auto_snapshot_before_organize = enabled;
    save_config(&cfg)
}

#[tauri::command]
fn get_auto_snapshot() -> AppResult<bool> {
    Ok(load_config()?.auto_snapshot_before_organize)
}

#[tauri::command]
async fn git_ai_message(path: String) -> AppResult<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let provider = ai::create_provider(&cfg.ai_provider);
        let status = git_bridge::git_status(PathBuf::from(&path).as_path())?;
        Ok(provider.suggest_commit_message(&status.branch, &status.changed_files))
    })
    .await
    .map_err(|e| config::AppError::Message(format!("git_ai_message task failed: {e}")))?
}

#[tauri::command]
fn git_diff(path: String, file: Option<String>) -> AppResult<String> {
    git_bridge::git_diff(PathBuf::from(&path).as_path(), file.as_deref())
}

#[tauri::command]
async fn find_large_files(
    workspace_id: String,
    top_n: Option<usize>,
) -> AppResult<Vec<indexer::LargeFileEntry>> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let ws = cfg
            .workspaces
            .iter()
            .find(|w| w.id == workspace_id)
            .ok_or_else(|| config::AppError::Message("Workspace not found".into()))?;
        indexer::find_large_files(ws, top_n.unwrap_or(20))
    })
    .await
    .map_err(|e| config::AppError::Message(format!("find_large_files task failed: {e}")))?
}

#[tauri::command]
async fn move_duplicates_to_review(
    workspace_id: String,
    duplicate_group: Vec<String>,
) -> AppResult<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let ws = cfg
            .workspaces
            .iter()
            .find(|w| w.id == workspace_id)
            .ok_or_else(|| config::AppError::Message("Workspace not found".into()))?;
        let moves = indexer::move_to_review(&ws.path, &duplicate_group)?;
        let moved = moves.len();

        // Record in the undo log so "撤销上次操作" can restore them.
        if !moves.is_empty() {
            let entry = UndoEntry {
                id: Uuid::new_v4().to_string(),
                kind: "review".into(),
                workspace_id: Some(ws.id.clone()),
                created_at: Utc::now().to_rfc3339(),
                moves,
            };
            let mut log = load_undo()?;
            log.entries.push(entry);
            if log.entries.len() > 50 {
                let skip = log.entries.len() - 50;
                log.entries = log.entries.split_off(skip);
            }
            save_undo(&log)?;
        }
        Ok(format!("Moved {moved} files to _DuplicatesReview"))
    })
    .await
    .map_err(|e| config::AppError::Message(format!("move_duplicates task failed: {e}")))?
}

// ── Maintenance & cleanup ───────────────────────────────────────

#[tauri::command]
async fn find_empty_dirs(workspace_id: String) -> AppResult<Vec<String>> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let ws = cfg
            .workspaces
            .iter()
            .find(|w| w.id == workspace_id)
            .ok_or_else(|| config::AppError::Message("Workspace not found".into()))?;
        maintain::find_empty_dirs(ws)
    })
    .await
    .map_err(|e| config::AppError::Message(format!("find_empty_dirs task failed: {e}")))?
}

/// 删除空文件夹：移入工作区 `.filejanitor/trash/` 暂存（可撤销）。
#[tauri::command]
async fn delete_empty_dirs(
    workspace_id: String,
    dirs: Vec<String>,
) -> AppResult<UndoEntry> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let ws = cfg
            .workspaces
            .iter()
            .find(|w| w.id == workspace_id)
            .ok_or_else(|| config::AppError::Message("Workspace not found".into()))?;
        let moves = maintain::delete_empty_dirs(ws, &dirs)?;
        if moves.is_empty() {
            return Err(config::AppError::Message("No directories were removed".into()));
        }
        let entry = UndoEntry {
            id: Uuid::new_v4().to_string(),
            kind: "cleanup".into(),
            workspace_id: Some(ws.id.clone()),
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
        Ok(entry)
    })
    .await
    .map_err(|e| config::AppError::Message(format!("delete_empty_dirs task failed: {e}")))?
}

#[tauri::command]
async fn find_stale_files(
    workspace_id: String,
    days: u64,
) -> AppResult<Vec<maintain::StaleFileEntry>> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let ws = cfg
            .workspaces
            .iter()
            .find(|w| w.id == workspace_id)
            .ok_or_else(|| config::AppError::Message("Workspace not found".into()))?;
        maintain::find_stale_files(ws, days)
    })
    .await
    .map_err(|e| config::AppError::Message(format!("find_stale_files task failed: {e}")))?
}

#[tauri::command]
async fn workspace_stats(workspace_id: String) -> AppResult<maintain::WorkspaceStats> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let ws = cfg
            .workspaces
            .iter()
            .find(|w| w.id == workspace_id)
            .ok_or_else(|| config::AppError::Message("Workspace not found".into()))?;
        maintain::workspace_stats(ws)
    })
    .await
    .map_err(|e| config::AppError::Message(format!("workspace_stats task failed: {e}")))?
}

/// 移到系统废纸篓（macOS 废纸篓/回收站，可从中恢复）。
#[tauri::command]
async fn trash_files(workspace_id: String, paths: Vec<String>) -> AppResult<usize> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let ws = cfg
            .workspaces
            .iter()
            .find(|w| w.id == workspace_id)
            .ok_or_else(|| config::AppError::Message("Workspace not found".into()))?;
        maintain::trash_paths(ws, &paths)
    })
    .await
    .map_err(|e| config::AppError::Message(format!("trash_files task failed: {e}")))?
}

/// 永久清空工作区内部暂存区（空文件夹清理暂存处）。不可撤销。
#[tauri::command]
async fn purge_internal_trash(workspace_id: String) -> AppResult<usize> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let ws = cfg
            .workspaces
            .iter()
            .find(|w| w.id == workspace_id)
            .ok_or_else(|| config::AppError::Message("Workspace not found".into()))?;
        maintain::purge_internal_trash(ws)
    })
    .await
    .map_err(|e| config::AppError::Message(format!("purge_internal_trash task failed: {e}")))?
}

#[tauri::command]
async fn list_review_items(workspace_id: String) -> AppResult<Vec<indexer::ReviewItem>> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let ws = cfg
            .workspaces
            .iter()
            .find(|w| w.id == workspace_id)
            .ok_or_else(|| config::AppError::Message("Workspace not found".into()))?;
        indexer::list_review_items(ws)
    })
    .await
    .map_err(|e| config::AppError::Message(format!("list_review_items task failed: {e}")))?
}

/// 复核区文件恢复到原位置（原位置被占用时加 -restored-N 后缀）。
#[tauri::command]
async fn restore_review_item(workspace_id: String, path: String) -> AppResult<UndoEntry> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let ws = cfg
            .workspaces
            .iter()
            .find(|w| w.id == workspace_id)
            .ok_or_else(|| config::AppError::Message("Workspace not found".into()))?;
        let m = indexer::restore_review_item(ws, &path)?;
        let entry = UndoEntry {
            id: Uuid::new_v4().to_string(),
            kind: "restore".into(),
            workspace_id: Some(ws.id.clone()),
            created_at: Utc::now().to_rfc3339(),
            moves: vec![m],
        };
        let mut log = load_undo()?;
        log.entries.push(entry.clone());
        if log.entries.len() > 50 {
            let skip = log.entries.len() - 50;
            log.entries = log.entries.split_off(skip);
        }
        save_undo(&log)?;
        Ok(entry)
    })
    .await
    .map_err(|e| config::AppError::Message(format!("restore_review_item task failed: {e}")))?
}

/// 复核区文件移入系统废纸篓，并从 manifest 移除记录。
#[tauri::command]
async fn delete_review_item(workspace_id: String, path: String) -> AppResult<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let ws = cfg
            .workspaces
            .iter()
            .find(|w| w.id == workspace_id)
            .ok_or_else(|| config::AppError::Message("Workspace not found".into()))?;
        indexer::delete_review_item(ws, &path)
    })
    .await
    .map_err(|e| config::AppError::Message(format!("delete_review_item task failed: {e}")))?
}

#[tauri::command]
async fn ai_classify_file(name: String, extension: String, size: u64) -> AppResult<Option<String>> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let provider = ai::create_provider(&cfg.ai_provider);
        Ok(ai::classify_with_cache(provider.as_ref(), &[(name, extension, size)])
            .into_iter()
            .next()
            .flatten())
    })
    .await
    .map_err(|e| config::AppError::Message(format!("ai_classify_file task failed: {e}")))?
}

/// 批量 AI 分类（含缓存）。返回与输入一一对应的 (path, category) 列表。
#[tauri::command]
async fn ai_classify_batch(
    paths: Vec<String>,
) -> AppResult<Vec<(String, Option<String>)>> {
    tauri::async_runtime::spawn_blocking(move || {
        const MAX: usize = 200;
        let cfg = load_config()?;
        let provider = ai::create_provider(&cfg.ai_provider);
        let mut out = Vec::with_capacity(paths.len().min(MAX));
        for chunk in paths.chunks(MAX) {
            let triples: Vec<(String, String, u64)> = chunk
                .iter()
                .map(|p| {
                    let path = PathBuf::from(p);
                    let name = path
                        .file_name()
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let ext = path
                        .extension()
                        .map(|e| e.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                    (name, ext, size)
                })
                .collect();
            let cats = ai::classify_with_cache(provider.as_ref(), &triples);
            for (p, cat) in chunk.iter().zip(cats) {
                out.push((p.clone(), cat));
            }
        }
        Ok(out)
    })
    .await
    .map_err(|e| config::AppError::Message(format!("ai_classify_batch task failed: {e}")))?
}

/// 验证当前 AI 提供者可用（端点可达 + Key 有效），返回确认信息。
#[tauri::command]
async fn ai_test_connection() -> AppResult<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let provider = ai::create_provider(&cfg.ai_provider);
        provider
            .test_connection()
            .map_err(|e| config::AppError::Message(e))
    })
    .await
    .map_err(|e| config::AppError::Message(format!("ai_test_connection task failed: {e}")))?
}

#[tauri::command]
fn ai_provider_name() -> AppResult<String> {
    let cfg = load_config()?;
    let provider = ai::create_provider(&cfg.ai_provider);
    Ok(provider.name().to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            fs_watch::init(app.handle().clone());
            Ok(())
        })
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            get_app_info,
            read_file_preview,
            export_config_to,
            import_config_from,
            list_workspaces,
            add_workspace,
            remove_workspace,
            list_files,
            find_duplicates,
            preview_batch_rename,
            get_default_rules,
            get_organize_rules,
            set_organize_rules,
            preview_organize,
            preview_ai_organize,
            apply_organize,
            undo_last_organize,
            create_snapshot,
            list_snapshots,
            restore_snapshot,
            delete_snapshot,
            git_status,
            git_commit,
            git_diff,
            git_ai_message,
            set_ai_enabled,
            get_ai_config,
            set_ai_config,
            clear_llm_key,
            set_auto_snapshot,
            get_auto_snapshot,
            find_large_files,
            move_duplicates_to_review,
            find_empty_dirs,
            delete_empty_dirs,
            find_stale_files,
            workspace_stats,
            trash_files,
            purge_internal_trash,
            list_review_items,
            restore_review_item,
            delete_review_item,
            ai_classify_file,
            ai_classify_batch,
            ai_test_connection,
            ai_provider_name,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// Isolated data dir for config-related tests.
    fn isolated() -> std::path::PathBuf {
        static DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
        DIR.get_or_init(|| {
            let tmp = tempfile::tempdir().expect("tempdir");
            let p = tmp.path().to_path_buf();
            std::env::set_var("FILEJANITOR_DATA_DIR", &p);
            Box::leak(Box::new(tmp));
            p
        })
        .clone()
    }

    /// Hold the crate-wide data-dir lock for the whole test.
    fn lock_data() -> std::sync::MutexGuard<'static, ()> {
        config::TEST_DATA_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner())
    }

    fn ws_in(dir: &std::path::Path) -> Workspace {
        Workspace {
            id: "ws-1".into(),
            name: "ws".into(),
            path: dir.to_string_lossy().to_string(),
            created_at: String::new(),
        }
    }

    #[test]
    fn test_export_import_config_roundtrip() {
        let _g = lock_data();
        let dir = isolated();
        let wsdir = tempfile::tempdir().unwrap();
        let mut cfg = config::AppConfig {
            auto_snapshot_before_organize: true,
            ai_enabled: false,
            ..Default::default()
        };
        cfg.workspaces.push(ws_in(wsdir.path()));
        config::save_config(&cfg).unwrap();

        let export = dir.join("exported-config.json");
        let out = export_config_to(export.to_string_lossy().to_string()).unwrap();
        assert_eq!(out, export.to_string_lossy().to_string());

        // Mutate the live config, then import the export back
        cfg.workspaces.clear();
        config::save_config(&cfg).unwrap();
        let msg = import_config_from(export.to_string_lossy().to_string()).unwrap();
        assert!(msg.contains("Imported 1 workspaces"));

        let reloaded = config::load_config().unwrap();
        assert_eq!(reloaded.workspaces.len(), 1);
        // Backup of the mutated config must exist
        let backups = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains("config.json.bak-"))
            .count();
        assert!(backups >= 1, "import must back up the previous config");
    }

    #[test]
    fn test_import_config_rejects_garbage() {
        let _g = lock_data();
        let dir = isolated();
        let bad = dir.join("bad.json");
        fs::write(&bad, "{ not json ]").unwrap();
        let result = import_config_from(bad.to_string_lossy().to_string());
        assert!(result.is_err(), "garbage JSON must be rejected");
    }

    #[test]
    fn test_import_config_rejects_non_file() {
        let result = import_config_from("/nonexistent/definitely-missing.json".into());
        assert!(result.is_err());
    }
}
