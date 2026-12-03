// Release builds use the GUI subsystem so no console window opens.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod controller;
mod grid;
mod logging;
mod paths;
#[cfg(test)]
mod perf;
mod strings;
mod text;

use anyhow::{Context, Result};
use devnotes_core::Timestamp;
use devnotes_store::{LOCAL_DB_FILE, Store, daily_backup};
use time::UtcOffset;

slint::include_modules!();

/// Renderer compiled into this build, see the `renderer-*` features.
const RENDERER: &str = if cfg!(feature = "renderer-skia") {
    "skia"
} else {
    "femtovg"
};

/// Deleted notes are removed from the database after this many days.
const PURGE_AFTER_DAYS: i64 = 30;

fn main() -> Result<()> {
    let data = paths::data_dir();
    logging::init(&paths::logs_dir(&data));
    // A release build has no console, so panics go to the log file.
    std::panic::set_hook(Box::new(|info| {
        tracing::error!("panic: {info}");
    }));
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        data = %data.display(),
        renderer = RENDERER,
        "starting"
    );
    let result = run(&data);
    if let Err(err) = &result {
        tracing::error!("{err:#}");
    }
    result
}

fn run(data: &std::path::Path) -> Result<()> {
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name(RENDERER.into())
        .select()
        .with_context(|| {
            format!("failed to start the winit backend with the {RENDERER} renderer")
        })?;

    let store = Store::open(&data.join(LOCAL_DB_FILE)).context("failed to open the database")?;
    maintain(&store, data);

    let window = AppWindow::new().context("failed to create the main window")?;
    let app = controller::App::start(&window, store)?;
    window.run().context("event loop failed")?;
    app.borrow_mut().shutdown();
    tracing::info!("stopped");
    Ok(())
}

/// Daily backup and removal of long-deleted notes. Failures are logged and
/// do not stop the program.
fn maintain(store: &Store, data: &std::path::Path) {
    let offset = UtcOffset::current_local_offset().unwrap_or(UtcOffset::UTC);
    let today = Timestamp::now().datetime().to_offset(offset).date();
    match daily_backup(store, &paths::backups_dir(data), today) {
        Ok(Some(path)) => tracing::info!(path = %path.display(), "backup written"),
        Ok(None) => {}
        Err(err) => tracing::error!("backup failed: {err}"),
    }
    match store.purge_deleted(Timestamp::now().days_before(PURGE_AFTER_DAYS)) {
        Ok(0) => {}
        Ok(n) => tracing::info!(removed = n, "old deleted notes purged"),
        Err(err) => tracing::error!("purge failed: {err}"),
    }
}
