mod ai;
mod categories;
mod config;
mod fs_watch;
mod git_bridge;
mod indexer;
mod learn;
mod maintain;
mod rules;
mod snapshot;

use chrono::Utc;
use config::{
    canonicalize_excludes, ensure_inside_workspace, is_forbidden_path, load_config, load_undo,
    save_config, save_undo, AppResult, UndoEntry, Workspace,
};
use rules::{default_course_rules, OrganizePlan, OrganizeRule};
use serde::Serialize;
use std::path::PathBuf;
use uuid::Uuid;

use ai::AiProviderConfig;

/// Resolve a workspace by id — shared by every per-workspace command.
fn resolve_workspace<'a>(cfg: &'a config::AppConfig, id: &str) -> AppResult<&'a Workspace> {
    cfg.workspaces
        .iter()
        .find(|w| w.id == id)
        .ok_or_else(|| config::AppError::Message("Workspace not found".into()))
}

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
        if config::privacy_excluded_path(&cfg.privacy_excludes, &p) {
            return Err(config::AppError::Message(
                "该文件在隐私排除列表中：内容已隐藏，可在设置页移除排除项".into(),
            ));
        }
        if !p.is_file() {
            return Err(config::AppError::Message("Not a file".into()));
        }
        let meta = std::fs::metadata(&p)?;
        let limit = max_bytes.unwrap_or(64 * 1024).min(1024 * 1024) as usize;
        let mut buf = Vec::with_capacity(limit.min(meta.len() as usize + 1));
        let f = std::fs::File::open(&p)?;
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
/// 安全校验：拒绝任何包含禁止路径（`/`、家目录等）的工作区，防止恶意
/// 配置绕过 is_forbidden_path 防线。
#[tauri::command]
fn import_config_from(path: String) -> AppResult<String> {
    let src = PathBuf::from(&path);
    if !src.is_file() {
        return Err(config::AppError::Message("Config file not found".into()));
    }
    let raw = std::fs::read_to_string(&src)?;
    let parsed: config::AppConfig = serde_json::from_str(&raw)
        .map_err(|e| config::AppError::Message(format!("Invalid config JSON: {e}")))?;

    for ws in &parsed.workspaces {
        let ws_path = PathBuf::from(&ws.path);
        if config::is_forbidden_path(&ws_path) {
            return Err(config::AppError::Message(format!(
                "Refusing to import config: workspace path is protected: {}",
                ws.path
            )));
        }
        if ws.id.trim().is_empty() || ws.name.trim().is_empty() {
            return Err(config::AppError::Message(
                "Refusing to import config: workspace has empty id or name".into(),
            ));
        }
    }

    // Serialized read-modify-write: an import racing another config command
    // must not clobber it.
    let _guard = config::CONFIG_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let cfg_path = config::config_path()?;
    // Back up the current config before overwriting.
    if cfg_path.exists() {
        let stamp = Utc::now().format("%Y%m%d-%H%M%S");
        let bak = cfg_path.with_file_name(format!("config.json.bak-{stamp}"));
        std::fs::copy(&cfg_path, &bak)?;
    }
    config::save_config(&parsed)?;
    fs_watch::sync();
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
    // Resolve symlinks once at registration so scans, containment checks and
    // privacy patterns all see one consistent spelling of the root (dialogs
    // hand back resolved paths like `/private/tmp` on macOS).
    let p = p.canonicalize().unwrap_or(p);
    if is_forbidden_path(&p) {
        return Err(config::AppError::Message(
            "Refusing to add protected/system path".into(),
        ));
    }
    let path_str = p.to_string_lossy().to_string();
    let ws = {
        let _guard = config::CONFIG_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut cfg = load_config()?;
        if cfg.workspaces.iter().any(|w| w.path == path_str) {
            return Err(config::AppError::Message("Workspace already exists".into()));
        }
        let ws = Workspace {
            id: Uuid::new_v4().to_string(),
            name: name.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| {
                p.file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "Workspace".into())
            }),
            path: path_str,
            created_at: Utc::now().to_rfc3339(),
        };
        cfg.workspaces.push(ws.clone());
        save_config(&cfg)?;
        ws
    };
    fs_watch::sync();
    Ok(ws)
}

#[tauri::command]
fn remove_workspace(id: String) -> AppResult<()> {
    let _guard = config::CONFIG_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut cfg = load_config()?;
    let before = cfg.workspaces.len();
    cfg.workspaces.retain(|w| w.id != id);
    if cfg.workspaces.len() == before {
        return Err(config::AppError::Message("Workspace not found".into()));
    }
    save_config(&cfg)?;
    drop(_guard);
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
        let ws = resolve_workspace(&cfg, &workspace_id)?;
        indexer::list_files(
            ws,
            query.as_deref(),
            max.unwrap_or(2000),
            offset.unwrap_or(0),
            &cfg.privacy_excludes,
        )
    })
    .await
    .map_err(|e| config::AppError::Message(format!("list_files task failed: {e}")))?
}

#[tauri::command]
async fn find_duplicates(workspace_id: String) -> AppResult<Vec<indexer::DuplicateGroup>> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let ws = resolve_workspace(&cfg, &workspace_id)?;
        // No file cap: silently truncating the scan would hide duplicates.
        let files = indexer::list_files(ws, None, usize::MAX, 0, &cfg.privacy_excludes)?;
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
        let ws = resolve_workspace(&cfg, &workspace_id)?;
        maintain::preview_batch_rename(ws, &paths, &spec)
    })
    .await
    .map_err(|e| config::AppError::Message(format!("preview_batch_rename task failed: {e}")))?
}

/// 全文搜索：在文本文件内容里查找关键词（跳过二进制与超大文件）。
#[tauri::command]
async fn search_files(workspace_id: String, query: String) -> AppResult<Vec<indexer::SearchMatch>> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let ws = resolve_workspace(&cfg, &workspace_id)?;
        indexer::search_content(ws, &query, 200, &cfg.privacy_excludes)
    })
    .await
    .map_err(|e| config::AppError::Message(format!("search_files task failed: {e}")))?
}

/// 手动移动预览：把勾选文件移动到工作区内指定文件夹，生成与整理同格式的
/// 计划，确认后走同一套 预览 → 执行 → 撤销 管线。
#[tauri::command]
async fn preview_move_files(
    workspace_id: String,
    paths: Vec<String>,
    target_dir: String,
) -> AppResult<rules::OrganizePlan> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let ws = resolve_workspace(&cfg, &workspace_id)?;
        maintain::preview_move_files(ws, &paths, &target_dir)
    })
    .await
    .map_err(|e| config::AppError::Message(format!("preview_move_files task failed: {e}")))?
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
    let _guard = config::CONFIG_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut cfg = load_config()?;
    cfg.organize_rules = rules;
    save_config(&cfg)?;
    get_organize_rules()
}

/// Learn an organizing style from an example folder (local statistics only:
/// extension majorities + filename-token votes). Read-only — nothing in the
/// example folder is modified; the learned rules are loaded into the editor
/// and only take effect when the user saves them.
#[tauri::command]
async fn learn_rules_from_example(path: String) -> AppResult<learn::LearnedRules> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let p = PathBuf::from(&path);
        if !p.is_dir() {
            return Err(config::AppError::Message("Path is not a directory".into()));
        }
        if is_forbidden_path(&p) {
            return Err(config::AppError::Message(
                "Refusing to scan protected/system path".into(),
            ));
        }
        learn::learn_rules(&p, &cfg.privacy_excludes)
    })
    .await
    .map_err(|e| config::AppError::Message(format!("learn_rules task failed: {e}")))?
}

#[tauri::command]
async fn preview_organize(
    workspace_id: String,
    rules: Option<Vec<OrganizeRule>>,
) -> AppResult<OrganizePlan> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let ws = resolve_workspace(&cfg, &workspace_id)?;
        // Explicit rules win; otherwise use saved custom rules, then defaults.
        let rules = match rules {
            Some(r) => r,
            None => cfg
                .organize_rules
                .clone()
                .unwrap_or_else(default_course_rules),
        };
        rules::preview_organize_with_depth(
            PathBuf::from(&ws.path).as_path(),
            &rules,
            3,
            &cfg.privacy_excludes,
        )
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
        let ws = resolve_workspace(&cfg, &workspace_id)?;
        let provider = ai::create_provider(&cfg.ai_provider);
        let rules = cfg
            .organize_rules
            .clone()
            .unwrap_or_else(default_course_rules);
        rules::preview_ai_organize(
            PathBuf::from(&ws.path).as_path(),
            &rules,
            3,
            &cfg.privacy_excludes,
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
        let ws = resolve_workspace(&cfg, &workspace_id)?;
        let ws_root = PathBuf::from(&ws.path);

        for item in &plan.items {
            // Both ends must stay inside THIS workspace, not merely inside
            // any registered one: the plan travels through the frontend, so
            // the workspace it was previewed for is the only trustworthy scope.
            config::ensure_inside_root(PathBuf::from(&item.from).as_path(), &ws_root)?;
            config::ensure_inside_root(PathBuf::from(&item.to).as_path(), &ws_root)?;
            // The preview filtered privacy exclusions; re-check at execution
            // so a stale or forged plan can never move excluded files.
            if config::privacy_excluded_path(
                &cfg.privacy_excludes,
                PathBuf::from(&item.from).as_path(),
            ) || config::privacy_excluded_path(
                &cfg.privacy_excludes,
                PathBuf::from(&item.to).as_path(),
            ) {
                return Err(config::AppError::Message(
                    "计划包含隐私排除范围内的路径，已拒绝执行".into(),
                ));
            }
        }

        if cfg.auto_snapshot_before_organize {
            let paths: Vec<String> = plan.items.iter().map(|i| i.from.clone()).collect();
            // Best effort by design: snapshots skip git files and may find
            // nothing to store; failing the whole organize because of that
            // would break git-heavy workspaces. Log for diagnosability.
            if let Err(e) = snapshot::create_snapshot(&paths, "before-organize") {
                eprintln!("[filejanitor] auto snapshot before organize failed: {e}");
            }
        }

        let moves = rules::apply_organize(&plan)?;
        let entry = UndoEntry {
            id: Uuid::new_v4().to_string(),
            kind: "organize".into(),
            workspace_id: Some(ws.id.clone()),
            workspace_name: Some(ws.name.clone()),
            workspace_path: Some(ws.path.clone()),
            created_at: Utc::now().to_rfc3339(),
            moves,
        };
        config::push_undo_entry(entry.clone())?;
        Ok(entry)
    })
    .await
    .map_err(|e| config::AppError::Message(format!("apply_organize task failed: {e}")))?
}

/// Undo the most recent recorded operation for `workspace_id` (or the most
/// recent one overall when no workspace is given). Paths are re-validated
/// against registered workspaces before anything is moved.
#[tauri::command]
async fn undo_last_organize(workspace_id: Option<String>) -> AppResult<UndoEntry> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        // Hold the undo lock across load→remove→move→save so a concurrent
        // undo of another entry can never interleave file moves with ours.
        let _lock = config::UNDO_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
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
    })
    .await
    .map_err(|e| config::AppError::Message(format!("undo_last_organize task failed: {e}")))?
}

/// Full undo history, newest first. Entries survive workspace removal so
/// operations can still be rolled back afterwards.
#[tauri::command]
fn list_undo_history() -> AppResult<Vec<UndoEntry>> {
    let mut log = load_undo()?;
    log.entries.reverse();
    Ok(log.entries)
}

/// Undo one specific history entry by id.
///
/// Validation strategy:
/// - workspace still registered (matched by id OR by same path, so a removed-
///   then-readded workspace still works) → the normal workspace containment
///   check against the live config;
/// - workspace removed → fall back to the workspace root recorded in the
///   entry itself, containing every move within it;
/// - entries recorded before the root was tracked (no `workspace_path`) can
///   only be undone while their workspace is registered.
#[tauri::command]
async fn undo_entry(id: String) -> AppResult<UndoEntry> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let _lock = config::UNDO_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut log = load_undo()?;
        let idx = log
            .entries
            .iter()
            .position(|e| e.id == id)
            .ok_or_else(|| config::AppError::Message("Undo entry not found".into()))?;
        let entry = log.entries.remove(idx);

        let still_registered = cfg.workspaces.iter().any(|w| {
            Some(&w.id) == entry.workspace_id.as_ref()
                || entry.workspace_path.as_ref().is_some_and(|p| *p == w.path)
        });

        if still_registered {
            for m in &entry.moves {
                ensure_inside_workspace(PathBuf::from(&m.to).as_path(), &cfg.workspaces)?;
                ensure_inside_workspace(PathBuf::from(&m.from).as_path(), &cfg.workspaces)?;
            }
        } else if let Some(root) = &entry.workspace_path {
            let root = PathBuf::from(root);
            for m in &entry.moves {
                config::ensure_inside_root(PathBuf::from(&m.to).as_path(), &root)?;
                config::ensure_inside_root(PathBuf::from(&m.from).as_path(), &root)?;
            }
        } else {
            return Err(config::AppError::Message(
                "该记录来自旧版本，未保存工作区路径；重新添加该工作区后即可撤销".into(),
            ));
        }

        rules::undo_moves(&entry.moves)?;
        save_undo(&log)?;
        Ok(entry)
    })
    .await
    .map_err(|e| config::AppError::Message(format!("undo_entry task failed: {e}")))?
}

#[tauri::command]
async fn create_snapshot(
    paths: Vec<String>,
    label: Option<String>,
) -> AppResult<snapshot::SnapshotMeta> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        // Defensive: excluded files are never copied into the snapshot store.
        let paths: Vec<String> = paths
            .into_iter()
            .filter(|p| {
                let pb = PathBuf::from(p);
                pb.is_file() && !config::privacy_excluded_path(&cfg.privacy_excludes, &pb)
            })
            .collect();
        if paths.is_empty() {
            return Err(config::AppError::Message(
                "没有可快照的文件（均在隐私排除范围内或不存在）".into(),
            ));
        }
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
        // Git operations are scoped to registered workspaces — without this
        // check any local repository could be committed to from the UI.
        ensure_inside_workspace(PathBuf::from(&path).as_path(), &cfg.workspaces)?;
        let mut status = git_bridge::git_status(PathBuf::from(&path).as_path())?;
        if cfg.ai_enabled {
            let provider = ai::create_provider(&cfg.ai_provider);
            if !status.changed_files.is_empty() {
                let suggestion =
                    provider.suggest_commit_message(&status.branch, &status.changed_files);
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
async fn git_commit(
    path: String,
    message: String,
    files: Option<Vec<String>>,
) -> AppResult<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        ensure_inside_workspace(PathBuf::from(&path).as_path(), &cfg.workspaces)?;
        git_bridge::git_commit(PathBuf::from(path).as_path(), &message, files.as_deref())
    })
    .await
    .map_err(|e| config::AppError::Message(format!("git_commit task failed: {e}")))?
}

#[tauri::command]
fn set_ai_enabled(enabled: bool) -> AppResult<()> {
    let _guard = config::CONFIG_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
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
    let _guard = config::CONFIG_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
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
                    eprintln!("[filejanitor] keychain unavailable ({e}); keeping key in config");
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
    let _guard = config::CONFIG_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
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
    let _guard = config::CONFIG_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut cfg = load_config()?;
    cfg.auto_snapshot_before_organize = enabled;
    save_config(&cfg)
}

// ── Privacy exclusions ──────────────────────────────────────────
//
// Entries are absolute paths (a directory excludes its whole subtree) or
// wildcard patterns matched against file/dir names (`*.pem`, `*密码*`).
// Excluded entries are invisible everywhere: not listed, not read, not
// hashed, not snapshotted, and never sent to an AI provider — not even
// their names.

/// Normalize a candidate list: trim, drop empties and oversized entries,
/// dedupe order-preserving, and cap the total.
fn normalize_excludes(list: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for e in list {
        let e = e.trim().trim_end_matches('/').to_string();
        if e.is_empty() || e.chars().count() > 512 {
            continue;
        }
        if !out.contains(&e) {
            out.push(e);
        }
    }
    out.truncate(1000);
    out
}

#[tauri::command]
fn get_privacy_excludes() -> AppResult<Vec<String>> {
    Ok(load_config()?.privacy_excludes)
}

#[tauri::command]
fn set_privacy_excludes(excludes: Vec<String>) -> AppResult<Vec<String>> {
    let _guard = config::CONFIG_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut cfg = load_config()?;
    cfg.privacy_excludes = canonicalize_excludes(&normalize_excludes(excludes));
    save_config(&cfg)?;
    Ok(cfg.privacy_excludes)
}

#[tauri::command]
fn add_privacy_exclude(entries: Vec<String>) -> AppResult<Vec<String>> {
    let _guard = config::CONFIG_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut cfg = load_config()?;
    let mut next = cfg.privacy_excludes.clone();
    next.extend(entries);
    cfg.privacy_excludes = canonicalize_excludes(&normalize_excludes(next));
    save_config(&cfg)?;
    Ok(cfg.privacy_excludes)
}

#[tauri::command]
fn get_auto_snapshot() -> AppResult<bool> {
    Ok(load_config()?.auto_snapshot_before_organize)
}

#[tauri::command]
async fn git_diff(path: String, file: Option<String>) -> AppResult<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        ensure_inside_workspace(PathBuf::from(&path).as_path(), &cfg.workspaces)?;
        git_bridge::git_diff(PathBuf::from(path).as_path(), file.as_deref())
    })
    .await
    .map_err(|e| config::AppError::Message(format!("git_diff task failed: {e}")))?
}

#[tauri::command]
async fn find_large_files(
    workspace_id: String,
    top_n: Option<usize>,
) -> AppResult<Vec<indexer::LargeFileEntry>> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let ws = resolve_workspace(&cfg, &workspace_id)?;
        indexer::find_large_files(ws, top_n.unwrap_or(20), &cfg.privacy_excludes)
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
        let ws = resolve_workspace(&cfg, &workspace_id)?;
        let moves = indexer::move_to_review(&ws.path, &duplicate_group)?;
        let moved = moves.len();

        // Record in the undo log so "撤销上次操作" can restore them.
        if !moves.is_empty() {
            let entry = UndoEntry {
                id: Uuid::new_v4().to_string(),
                kind: "review".into(),
                workspace_id: Some(ws.id.clone()),
                workspace_name: Some(ws.name.clone()),
                workspace_path: Some(ws.path.clone()),
                created_at: Utc::now().to_rfc3339(),
                moves,
            };
            config::push_undo_entry(entry)?;
        }
        Ok(format!(
            "已移动 {moved} 个文件到复核区（_DuplicatesReview）"
        ))
    })
    .await
    .map_err(|e| config::AppError::Message(format!("move_duplicates task failed: {e}")))?
}

// ── Maintenance & cleanup ───────────────────────────────────────

#[tauri::command]
async fn find_empty_dirs(workspace_id: String) -> AppResult<Vec<String>> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let ws = resolve_workspace(&cfg, &workspace_id)?;
        maintain::find_empty_dirs(ws, &cfg.privacy_excludes)
    })
    .await
    .map_err(|e| config::AppError::Message(format!("find_empty_dirs task failed: {e}")))?
}

/// 删除空文件夹：移入工作区 `.filejanitor/trash/` 暂存（可撤销）。
#[tauri::command]
async fn delete_empty_dirs(workspace_id: String, dirs: Vec<String>) -> AppResult<UndoEntry> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let ws = resolve_workspace(&cfg, &workspace_id)?;
        let moves = maintain::delete_empty_dirs(ws, &dirs)?;
        if moves.is_empty() {
            return Err(config::AppError::Message(
                "没有目录被清理（所选目录可能已不再为空）".into(),
            ));
        }
        let entry = UndoEntry {
            id: Uuid::new_v4().to_string(),
            kind: "cleanup".into(),
            workspace_id: Some(ws.id.clone()),
            workspace_name: Some(ws.name.clone()),
            workspace_path: Some(ws.path.clone()),
            created_at: Utc::now().to_rfc3339(),
            moves,
        };
        config::push_undo_entry(entry.clone())?;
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
        let ws = resolve_workspace(&cfg, &workspace_id)?;
        maintain::find_stale_files(ws, days, &cfg.privacy_excludes)
    })
    .await
    .map_err(|e| config::AppError::Message(format!("find_stale_files task failed: {e}")))?
}

#[tauri::command]
async fn workspace_stats(workspace_id: String) -> AppResult<maintain::WorkspaceStats> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let ws = resolve_workspace(&cfg, &workspace_id)?;
        maintain::workspace_stats(ws, &cfg.privacy_excludes)
    })
    .await
    .map_err(|e| config::AppError::Message(format!("workspace_stats task failed: {e}")))?
}

/// 移到系统废纸篓（macOS 废纸篓/回收站，可从中恢复）。
#[tauri::command]
async fn trash_files(workspace_id: String, paths: Vec<String>) -> AppResult<usize> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let ws = resolve_workspace(&cfg, &workspace_id)?;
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
        let ws = resolve_workspace(&cfg, &workspace_id)?;
        maintain::purge_internal_trash(ws)
    })
    .await
    .map_err(|e| config::AppError::Message(format!("purge_internal_trash task failed: {e}")))?
}

#[tauri::command]
async fn list_review_items(workspace_id: String) -> AppResult<Vec<indexer::ReviewItem>> {
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_config()?;
        let ws = resolve_workspace(&cfg, &workspace_id)?;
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
        let ws = resolve_workspace(&cfg, &workspace_id)?;
        let m = indexer::restore_review_item(ws, &path)?;
        let entry = UndoEntry {
            id: Uuid::new_v4().to_string(),
            kind: "restore".into(),
            workspace_id: Some(ws.id.clone()),
            workspace_name: Some(ws.name.clone()),
            workspace_path: Some(ws.path.clone()),
            created_at: Utc::now().to_rfc3339(),
            moves: vec![m],
        };
        config::push_undo_entry(entry.clone())?;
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
        let ws = resolve_workspace(&cfg, &workspace_id)?;
        indexer::delete_review_item(ws, &path)
    })
    .await
    .map_err(|e| config::AppError::Message(format!("delete_review_item task failed: {e}")))?
}

/// 批量 AI 分类（含缓存）。返回与输入一一对应的 (path, category) 列表。
/// 仅接受已注册工作区内的路径。
#[tauri::command]
async fn ai_classify_batch(paths: Vec<String>) -> AppResult<Vec<(String, Option<String>)>> {
    tauri::async_runtime::spawn_blocking(move || {
        const MAX: usize = 200;
        let cfg = load_config()?;
        let provider = ai::create_provider(&cfg.ai_provider);
        let mut out = Vec::with_capacity(paths.len().min(MAX));
        for chunk in paths.chunks(MAX) {
            let mut triples = Vec::new();
            let mut excluded = Vec::new();
            for p in chunk {
                // 路径边界校验：拒绝工作区外的文件（含符号链接逃逸）。
                let path = PathBuf::from(p);
                ensure_inside_workspace(&path, &cfg.workspaces)?;
                // 隐私排除的文件连文件名都不能发给提供者。
                if config::privacy_excluded_path(&cfg.privacy_excludes, &path) {
                    excluded.push(p.clone());
                    continue;
                }
                let name = path
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                let ext = path
                    .extension()
                    .map(|e| e.to_string_lossy().to_string())
                    .unwrap_or_default();
                let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                triples.push((name, ext, size));
            }
            let cats = ai::classify_with_cache(provider.as_ref(), &triples);
            let mut ci = 0;
            for p in chunk {
                if excluded.contains(p) {
                    out.push((p.clone(), None));
                } else {
                    out.push((p.clone(), cats.get(ci).cloned().flatten()));
                    ci += 1;
                }
            }
        }
        Ok(out)
    })
    .await
    .map_err(|e| config::AppError::Message(format!("ai_classify_batch task failed: {e}")))?
}

/// 验证 AI 提供者可用（端点可达 + Key 有效），返回确认信息。
/// 传入 `config` 时用它测试（当前表单值，不落盘）；否则用已保存的配置。
#[tauri::command]
async fn ai_test_connection(config: Option<AiProviderConfig>) -> AppResult<String> {
    tauri::async_runtime::spawn_blocking(move || {
        // An empty api_key with key_stored resolves from the keychain inside
        // create_provider, exactly like the saved-config path.
        let provider = match config {
            Some(cfg) => ai::create_provider(&cfg),
            None => {
                let cfg = load_config()?;
                ai::create_provider(&cfg.ai_provider)
            }
        };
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
            search_files,
            preview_move_files,
            get_organize_rules,
            set_organize_rules,
            learn_rules_from_example,
            preview_organize,
            preview_ai_organize,
            apply_organize,
            undo_last_organize,
            list_undo_history,
            undo_entry,
            create_snapshot,
            list_snapshots,
            restore_snapshot,
            delete_snapshot,
            git_status,
            git_commit,
            git_diff,
            set_ai_enabled,
            get_ai_config,
            set_ai_config,
            clear_llm_key,
            set_auto_snapshot,
            get_auto_snapshot,
            get_privacy_excludes,
            set_privacy_excludes,
            add_privacy_exclude,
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
        let dir = DIR
            .get_or_init(|| {
                let tmp = tempfile::tempdir().expect("tempdir");
                let p = tmp.path().to_path_buf();
                // Leak the TempDir so the directory outlives this call.
                Box::leak(Box::new(tmp));
                p
            })
            .clone();
        // Re-assert the env var on EVERY call: other modules' tests (ai cache,
        // snapshot) also set FILEJANITOR_DATA_DIR to their own temp dirs while
        // holding the shared lock, so the value must be restored before use.
        std::env::set_var("FILEJANITOR_DATA_DIR", &dir);
        dir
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

    #[test]
    fn test_import_config_rejects_forbidden_workspace_paths() {
        let _g = lock_data();
        // 恶意配置把 `/` 注册为工作区 → 必须拒绝，不能绕过 is_forbidden_path。
        let dir = isolated();
        let evil = dir.join("evil.json");
        let payload = serde_json::json!({
            "workspaces": [{
                "id": "evil",
                "name": "root",
                "path": "/",
                "created_at": ""
            }],
            "auto_snapshot_before_organize": true,
            "ai_enabled": false
        });
        fs::write(&evil, serde_json::to_string_pretty(&payload).unwrap()).unwrap();
        let result = import_config_from(evil.to_string_lossy().to_string());
        assert!(result.is_err(), "config registering / must be rejected");
        assert!(result.unwrap_err().to_string().contains("protected"));

        // 家目录同样拒绝
        let home = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(|h| h.to_string_lossy().to_string())
            .unwrap_or_default();
        let payload2 = serde_json::json!({
            "workspaces": [{
                "id": "evil2",
                "name": "home",
                "path": home,
                "created_at": ""
            }],
            "auto_snapshot_before_organize": true,
            "ai_enabled": false
        });
        let evil2 = dir.join("evil2.json");
        fs::write(&evil2, serde_json::to_string_pretty(&payload2).unwrap()).unwrap();
        let result2 = import_config_from(evil2.to_string_lossy().to_string());
        assert!(result2.is_err(), "config registering HOME must be rejected");

        // 配置必须未被恶意路径污染（无论其他测试是否写入过工作区）
        let home = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(|h| h.to_string_lossy().to_string())
            .unwrap_or_default();
        let cfg = config::load_config().unwrap();
        assert!(
            cfg.workspaces
                .iter()
                .all(|w| w.path != "/" && w.path != home),
            "rejected import must not register protected paths"
        );
    }

    #[test]
    fn test_import_config_rejects_empty_ids() {
        let _g = lock_data();
        let dir = isolated();
        let bad = dir.join("bad-id.json");
        let payload = serde_json::json!({
            "workspaces": [{
                "id": "",
                "name": "x",
                "path": "/tmp",
                "created_at": ""
            }],
            "auto_snapshot_before_organize": true,
            "ai_enabled": false
        });
        fs::write(&bad, serde_json::to_string_pretty(&payload).unwrap()).unwrap();
        let result = import_config_from(bad.to_string_lossy().to_string());
        assert!(result.is_err(), "workspace with empty id must be rejected");
    }

    #[test]
    fn test_privacy_excludes_end_to_end() {
        // 隐私排除闭环：添加（含归一化）→ 列表隐藏 → 整理跳过 →
        // 内容搜索不读 → AI 分类不外发 → 快照/预览拒绝 → 清空后恢复可见。
        let _g = lock_data();
        let _dir = isolated();
        let wsdir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(wsdir.path().join("private")).unwrap();
        std::fs::write(wsdir.path().join("a.pdf"), b"pdf").unwrap();
        std::fs::write(wsdir.path().join("private/secret.pdf"), b"TOKEN").unwrap();
        std::fs::write(wsdir.path().join("bank.pem"), b"TOKEN").unwrap();

        let private_dir = wsdir.path().join("private").to_string_lossy().to_string();
        let secret = wsdir
            .path()
            .join("private/secret.pdf")
            .to_string_lossy()
            .to_string();

        tauri::async_runtime::block_on(async {
            let ws = add_workspace(wsdir.path().to_string_lossy().to_string(), None)
                .expect("add_workspace");

            // 空白/重复/尾斜杠都会被归一化掉；绝对路径条目同时被解析为
            // 规范路径（macOS 临时目录的 /var → /private/var 符号链接）
            let canonical_private = std::fs::canonicalize(&private_dir)
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_else(|_| private_dir.clone());
            let list = add_privacy_exclude(vec![
                format!("{private_dir}/"),
                "  *.pem ".to_string(),
                "*.pem".to_string(),
                String::new(),
            ])
            .expect("add_privacy_exclude");
            assert_eq!(list, vec![canonical_private.clone(), "*.pem".to_string()]);
            assert_eq!(get_privacy_excludes().unwrap(), list);

            // 文件列表不可见
            let files = list_files(ws.id.clone(), None, Some(100), Some(0))
                .await
                .expect("list_files");
            let visible: Vec<&str> = files
                .iter()
                .filter(|f| !f.is_dir)
                .map(|f| f.name.as_str())
                .collect();
            assert_eq!(visible, vec!["a.pdf"]);

            // 整理预览不触碰
            let plan = preview_organize(ws.id.clone(), None)
                .await
                .expect("preview");
            assert_eq!(plan.items.len(), 1);
            assert!(plan.items[0].from.ends_with("a.pdf"));

            // 内容搜索不读（TOKEN 只存在于被排除文件里）
            let hits = search_files(ws.id.clone(), "TOKEN".into())
                .await
                .expect("search_files");
            assert!(hits.is_empty(), "excluded files must never be read");

            // AI 分类：不报错、不外发（返回 None）
            let res = ai_classify_batch(vec![secret.clone()])
                .await
                .expect("ai_classify_batch");
            assert_eq!(res.len(), 1);
            assert!(
                res[0].1.is_none(),
                "excluded file must not reach the provider"
            );

            // 快照与内容预览都拒绝被排除文件
            assert!(create_snapshot(vec![secret.clone()], Some("no".into()))
                .await
                .is_err());
            assert!(read_file_preview(secret.clone(), None).await.is_err());

            // 清空排除后一切恢复可见
            set_privacy_excludes(vec![]).expect("clear");
            let files = list_files(ws.id.clone(), None, Some(100), Some(0))
                .await
                .expect("list_files again");
            let visible: Vec<&str> = files
                .iter()
                .filter(|f| !f.is_dir)
                .map(|f| f.name.as_str())
                .collect();
            assert_eq!(visible.len(), 3, "a.pdf + secret.pdf + bank.pem");
        });
    }

    #[test]
    fn test_apply_organize_rejects_cross_workspace_plan() {
        // Forged plan: from in workspace A, to in workspace B. Both ends are
        // inside *some* registered workspace — the old check accepted that;
        // the plan must be scoped to the workspace it names instead.
        let _g = lock_data();
        let _dir = isolated();
        let wsdir = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        std::fs::write(wsdir.path().join("a.txt"), b"1").unwrap();
        std::fs::write(other.path().join("b.txt"), b"2").unwrap();

        tauri::async_runtime::block_on(async {
            let ws = add_workspace(wsdir.path().to_string_lossy().to_string(), None)
                .expect("add_workspace");
            let _ws2 = add_workspace(other.path().to_string_lossy().to_string(), None)
                .expect("add_workspace 2");

            let plan = rules::OrganizePlan {
                items: vec![rules::OrganizePlanItem {
                    from: wsdir.path().join("a.txt").to_string_lossy().to_string(),
                    to: other.path().join("a.txt").to_string_lossy().to_string(),
                    reason: String::new(),
                    in_git: false,
                }],
                note: None,
            };
            let result = apply_organize(ws.id.clone(), plan).await;
            assert!(result.is_err(), "cross-workspace plan must be refused");
            assert!(wsdir.path().join("a.txt").exists(), "file must stay put");
            assert!(
                !other.path().join("a.txt").exists(),
                "nothing may land in the other workspace"
            );
        });
    }

    #[test]
    fn test_apply_organize_rejects_privacy_excluded_paths() {
        let _g = lock_data();
        let _dir = isolated();
        let wsdir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(wsdir.path().join("private")).unwrap();
        std::fs::write(wsdir.path().join("private/secret.pdf"), b"top").unwrap();

        tauri::async_runtime::block_on(async {
            let ws = add_workspace(wsdir.path().to_string_lossy().to_string(), None)
                .expect("add_workspace");
            let private_dir = wsdir.path().join("private").to_string_lossy().to_string();
            add_privacy_exclude(vec![private_dir]).expect("exclude");

            // Forged plan touching the excluded subtree must be refused.
            let plan = rules::OrganizePlan {
                items: vec![rules::OrganizePlanItem {
                    from: wsdir
                        .path()
                        .join("private/secret.pdf")
                        .to_string_lossy()
                        .to_string(),
                    to: wsdir
                        .path()
                        .join("Docs/secret.pdf")
                        .to_string_lossy()
                        .to_string(),
                    reason: String::new(),
                    in_git: false,
                }],
                note: None,
            };
            let result = apply_organize(ws.id.clone(), plan).await;
            assert!(
                result.is_err(),
                "plan moving excluded files must be refused"
            );
            assert!(
                wsdir.path().join("private/secret.pdf").exists(),
                "excluded file must stay put"
            );
        });
    }

    #[test]
    fn test_full_workflow_smoke() {
        // 端到端冒烟：注册工作区 → 列文件 → 查重 → 批量重命名 → 应用 →
        // 撤销 → 统计 → 空文件夹清理 → 撤销 → 清空暂存 → 快照 → 恢复 → 删除。
        let _g = lock_data();
        let dir = isolated();
        let wsdir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(wsdir.path().join("sub")).unwrap();
        std::fs::write(wsdir.path().join("a.pdf"), b"pdf").unwrap();
        std::fs::write(wsdir.path().join("b.pdf"), b"pdf").unwrap(); // 与 a.pdf 重复
        std::fs::write(wsdir.path().join("c.txt"), b"hello").unwrap();
        std::fs::create_dir_all(wsdir.path().join("empty")).unwrap();

        tauri::async_runtime::block_on(async {
            // 注册工作区（同步命令）
            let ws = add_workspace(wsdir.path().to_string_lossy().to_string(), None)
                .expect("add_workspace");

            // 列文件（含目录条目）
            let files = list_files(ws.id.clone(), None, Some(100), Some(0))
                .await
                .expect("list_files");
            let real_files = files.iter().filter(|f| !f.is_dir).count();
            assert_eq!(real_files, 3, "a.pdf b.pdf c.txt");

            // 查重
            let dups = find_duplicates(ws.id.clone())
                .await
                .expect("find_duplicates");
            assert_eq!(dups.len(), 1);
            assert_eq!(dups[0].paths.len(), 2);
            assert_eq!(dups[0].wasted, 3, "dup copies of 3-byte pdf");

            // 批量重命名：c.txt → d.txt
            let spec = crate::maintain::RenameSpec {
                find: "c".into(),
                replace: "d".into(),
                prefix: String::new(),
                suffix: String::new(),
                numbering: false,
                start: 0,
            };
            let plan = preview_batch_rename(
                ws.id.clone(),
                vec![wsdir.path().join("c.txt").to_string_lossy().to_string()],
                spec,
            )
            .await
            .expect("preview_batch_rename");
            assert_eq!(plan.items.len(), 1);
            let entry = apply_organize(ws.id.clone(), plan)
                .await
                .expect("apply_organize");
            assert_eq!(entry.moves.len(), 1);
            assert!(wsdir.path().join("d.txt").exists());
            assert!(!wsdir.path().join("c.txt").exists());

            // 撤销重命名（blocking 命令）
            let _ = undo_last_organize(Some(ws.id.clone())).await.expect("undo");
            assert!(wsdir.path().join("c.txt").exists());

            // 工作区统计
            let stats = workspace_stats(ws.id.clone())
                .await
                .expect("workspace_stats");
            assert_eq!(stats.total_files, 3);

            // 空文件夹：清理 + 撤销（sub/ 也是空的，只处理 empty/）
            let empties = find_empty_dirs(ws.id.clone())
                .await
                .expect("find_empty_dirs");
            let target: Vec<String> = empties
                .iter()
                .filter(|p| p.ends_with("empty"))
                .cloned()
                .collect();
            assert_eq!(target.len(), 1, "exactly the empty/ dir");
            let cleanup = delete_empty_dirs(ws.id.clone(), target)
                .await
                .expect("delete_empty_dirs");
            assert_eq!(cleanup.moves.len(), 1);
            assert!(!wsdir.path().join("empty").exists());
            let _ = undo_last_organize(Some(ws.id.clone()))
                .await
                .expect("undo cleanup");
            assert!(wsdir.path().join("empty").exists(), "undo restores dir");
            let _ = purge_internal_trash(ws.id.clone()).await.expect("purge");

            // 快照：创建 → 恢复 → 删除
            let snap = create_snapshot(
                vec![wsdir.path().join("c.txt").to_string_lossy().to_string()],
                Some("smoke".into()),
            )
            .await
            .expect("create_snapshot");
            let restored = restore_snapshot(snap.id.clone())
                .await
                .expect("restore_snapshot");
            assert_eq!(restored, 1);
            delete_snapshot(snap.id.clone())
                .await
                .expect("delete_snapshot");
            let _ = dir;
        });
    }

    #[test]
    fn test_undo_entry_works_after_workspace_removal() {
        // 核心回归：移除工作区后，整理记录必须仍可撤销。
        let _g = lock_data();
        let _dir = isolated();
        let wsdir = tempfile::tempdir().unwrap();
        std::fs::write(wsdir.path().join("c.txt"), b"hello").unwrap();

        tauri::async_runtime::block_on(async {
            let ws = add_workspace(wsdir.path().to_string_lossy().to_string(), None)
                .expect("add_workspace");

            let spec = crate::maintain::RenameSpec {
                prefix: "renamed-".into(),
                ..Default::default()
            };
            let plan = preview_batch_rename(
                ws.id.clone(),
                vec![wsdir.path().join("c.txt").to_string_lossy().to_string()],
                spec,
            )
            .await
            .expect("preview_batch_rename");
            let entry = apply_organize(ws.id.clone(), plan)
                .await
                .expect("apply_organize");
            assert!(wsdir.path().join("renamed-c.txt").exists());
            assert!(entry.workspace_path.is_some(), "entry records ws path");

            // 移除工作区：记录必须保留且可撤销
            remove_workspace(ws.id.clone()).expect("remove_workspace");
            let history = list_undo_history().expect("history");
            assert!(
                history.iter().any(|e| e.id == entry.id),
                "entry survives workspace removal"
            );

            undo_entry(entry.id.clone()).await.expect("undo_entry");
            assert!(wsdir.path().join("c.txt").exists(), "undo restored file");
            assert!(!wsdir.path().join("renamed-c.txt").exists());
            assert!(
                list_undo_history()
                    .unwrap()
                    .iter()
                    .all(|e| e.id != entry.id),
                "entry consumed after undo"
            );
        });
    }

    #[test]
    fn test_undo_entry_rejects_paths_escaping_recorded_root() {
        // 移除工作区后，undo 记录的边界是记录时的根目录；
        // 任何指向根目录之外的 move 都必须被拒绝。
        let _g = lock_data();
        let _dir = isolated();
        let wsdir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let victim = outside.path().join("victim.txt");
        std::fs::write(&victim, b"precious").unwrap();

        tauri::async_runtime::block_on(async {
            let mut log = load_undo().unwrap();
            log.entries.push(UndoEntry {
                id: "evil".into(),
                kind: "organize".into(),
                workspace_id: None,
                workspace_name: Some("gone".into()),
                workspace_path: Some(wsdir.path().to_string_lossy().to_string()),
                created_at: Utc::now().to_rfc3339(),
                moves: vec![config::MoveRecord {
                    from: wsdir.path().join("a.txt").to_string_lossy().to_string(),
                    to: victim.to_string_lossy().to_string(), // 逃逸出记录的根目录
                }],
            });
            save_undo(&log).unwrap();

            let result = undo_entry("evil".into()).await;
            assert!(result.is_err(), "escaping move must be rejected");
            assert_eq!(
                std::fs::read(&victim).unwrap(),
                b"precious",
                "victim untouched"
            );
        });
    }

    #[test]
    fn test_undo_entry_legacy_entry_needs_registered_workspace() {
        // 旧版本记录没有 workspace_path：工作区已移除时给出明确提示。
        let _g = lock_data();
        let _dir = isolated();
        let wsdir = tempfile::tempdir().unwrap();

        tauri::async_runtime::block_on(async {
            let mut log = load_undo().unwrap();
            log.entries.push(UndoEntry {
                id: "legacy".into(),
                kind: "organize".into(),
                workspace_id: Some("removed-ws".into()),
                workspace_name: None,
                workspace_path: None,
                created_at: Utc::now().to_rfc3339(),
                moves: vec![],
            });
            save_undo(&log).unwrap();

            let result = undo_entry("legacy".into()).await;
            assert!(result.is_err());
            assert!(
                result.unwrap_err().to_string().contains("重新添加"),
                "should explain how to regain undo: {}",
                wsdir.path().display()
            );
        });
    }
}
