// ── Workspace file-system watcher ───────────────────────────────
//
// Watches every registered workspace root recursively and emits a
// debounced `fs-changed` Tauri event to the frontend, which refreshes its
// file list. The watch set is reconciled with the config whenever a
// workspace is added or removed.

use notify::{RecursiveMode, Watcher};
use std::path::Path;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tauri::{AppHandle, Emitter};

const DEBOUNCE: Duration = Duration::from_millis(600);

pub(crate) struct WatchHandle {
    watcher: notify::RecommendedWatcher,
    /// Paths currently watched (notify has no built-in introspection).
    watched: Vec<std::path::PathBuf>,
}

static WATCH_HANDLE: OnceLock<Mutex<Option<WatchHandle>>> = OnceLock::new();

fn handle() -> &'static Mutex<Option<WatchHandle>> {
    WATCH_HANDLE.get_or_init(|| Mutex::new(None))
}

/// Called once at app startup: creates the watcher, watches the currently
/// registered workspaces, and spawns the debounce/emit loop.
pub fn init(app: AppHandle) {
    let (tx, rx) = std::sync::mpsc::channel::<notify::Event>();
    let mut watcher =
        match notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            if let Ok(ev) = res {
                let _ = tx.send(ev);
            }
        }) {
            Ok(w) => w,
            Err(e) => {
                eprintln!("[filejanitor] watcher init failed: {e}");
                return;
            }
        };

    let watched: Vec<std::path::PathBuf> = match crate::config::load_config() {
        Ok(cfg) => {
            for ws in &cfg.workspaces {
                let _ = watcher.watch(Path::new(&ws.path), RecursiveMode::Recursive);
            }
            cfg.workspaces
                .iter()
                .map(|w| std::path::PathBuf::from(&w.path))
                .collect()
        }
        Err(_) => Vec::new(),
    };

    let mut guard = handle().lock().unwrap_or_else(|p| p.into_inner());
    *guard = Some(WatchHandle { watcher, watched });
    drop(guard);

    std::thread::spawn(move || debounce_loop(rx, app));
}

fn cfg_workspace_paths() -> Vec<std::path::PathBuf> {
    crate::config::load_config()
        .map(|cfg| {
            cfg.workspaces
                .iter()
                .map(|w| std::path::PathBuf::from(&w.path))
                .collect()
        })
        .unwrap_or_default()
}

/// Re-read the config and reconcile the watched path set (add new
/// workspaces, drop removed ones). Call after workspace add/remove.
pub fn sync() {
    let wanted = cfg_workspace_paths();
    let mut guard = handle().lock().unwrap_or_else(|p| p.into_inner());
    let Some(h) = guard.as_mut() else { return };

    // Drop watches that no longer correspond to a workspace.
    for path in h.watched.drain(..).collect::<Vec<_>>() {
        if !wanted.contains(&path) {
            let _ = h.watcher.unwatch(&path);
        }
    }
    // Add missing watches.
    for path in wanted {
        if !h.watched.contains(&path) {
            let _ = h.watcher.watch(&path, RecursiveMode::Recursive);
            h.watched.push(path);
        }
    }
}

/// Is this event path inside one of our own bookkeeping dirs? Churn there
/// (undo staging, review manifest writes, trash moves) is the app reacting
/// to its own operations — refreshing on it would just echo ourselves.
fn is_bookkeeping(paths: &[std::path::PathBuf]) -> bool {
    paths.iter().all(|p| {
        p.components()
            .any(|c| c.as_os_str() == ".filejanitor" || c.as_os_str() == "_DuplicatesReview")
    })
}

/// Consume watcher events; when the stream goes quiet for DEBOUNCE, emit a
/// single `fs-changed` event so the frontend refreshes once per burst.
/// Events purely inside our own bookkeeping dirs never count as pending.
fn debounce_loop(rx: Receiver<notify::Event>, app: AppHandle) {
    let mut pending = false;
    loop {
        match rx.recv_timeout(DEBOUNCE) {
            Ok(ev) => {
                if !is_bookkeeping(&ev.paths) {
                    pending = true;
                }
            }
            Err(RecvTimeoutError::Timeout) if pending => {
                pending = false;
                let _ = app.emit("fs-changed", ());
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}
