//! 设置 › 数据 › 存储占用: IPC commands around `tai_core::storage`.

use parking_lot::Mutex;
use serde::Serialize;
use serde_json::json;
use tai_core::backup;
use tai_core::storage::{self, CleanError, Places, Usage};
use tauri::{AppHandle, Manager};

use crate::diagnostics::ipc_err;
use crate::err::coded;
use crate::legacy::Importing;
use crate::AppState;

type R<T> = Result<T, String>;

/// Nothing is measured in the middle of a change: the page that asks gets what is there afterwards.
static CHANGING: Mutex<()> = Mutex::new(());

fn usage(app: &AppHandle) -> Usage {
    let st = app.state::<AppState>();
    let root = &st.shared.data_dir;
    let cfg = st.shared.config.read().backup.clone();
    let places = Places {
        root,
        program: std::env::current_exe().ok(),
        page: app.path().app_local_data_dir().ok(),
        backups: backup::folder_of(&cfg).map_or(vec![], |f| st.backup.files_in(f)),
    };
    storage::measure(&st.shared.db, &places)
}

async fn blocking<T: Send + 'static>(cmd: &'static str, f: impl FnOnce() -> R<T> + Send + 'static) -> R<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(ipc_err(cmd))?
}

#[tauri::command]
pub async fn storage_usage(app: AppHandle) -> R<Usage> {
    blocking("storage_usage (task)", move || {
        let _one = CHANGING.lock();
        Ok(usage(&app))
    })
    .await
}

#[derive(Serialize)]
pub struct Cleaned {
    usage: Usage,
    freed: u64,
}

#[tauri::command]
pub async fn storage_clean(app: AppHandle) -> R<Cleaned> {
    const CMD: &str = "storage_clean";
    blocking(CMD, move || {
        let Some(_one) = Importing::begin() else { return Err(coded(CMD, "busy", json!({}))) };
        let st = app.state::<AppState>();
        let Some(_no_backup) = st.backup.pause() else { return Err(coded(CMD, "busy", json!({}))) };
        let _one = CHANGING.lock();
        let t0 = std::time::Instant::now();
        let before = usage(&app);
        let icons = storage::clean(&st.shared.db, &st.shared.data_dir).map_err(|e| match e {
            CleanError::NoSpace { need } => coded(CMD, "diskFull", json!({ "size": crate::backup::size_text(need) })),
            e => ipc_err(CMD)(e),
        })?;
        crate::page::clear_cache(&app);
        let usage = usage(&app);
        let freed = before.total.saturating_sub(usage.total);
        log::info!("storage: {} MB given back in {} ms; icons: {icons:?}", freed >> 20, t0.elapsed().as_millis());
        Ok(Cleaned { usage, freed })
    })
    .await
}

/// Delete the copies of the database made before large changes.
#[tauri::command]
pub async fn storage_drop_copies(app: AppHandle) -> R<Usage> {
    const CMD: &str = "storage_drop_copies";
    blocking(CMD, move || {
        let Some(_one) = Importing::begin() else { return Err(coded(CMD, "busy", json!({}))) };
        let _one = CHANGING.lock();
        storage::drop_copies(&app.state::<AppState>().shared.data_dir).map_err(ipc_err(CMD))?;
        Ok(usage(&app))
    })
    .await
}
