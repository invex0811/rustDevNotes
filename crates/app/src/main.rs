// Release builds use the GUI subsystem so no console window opens.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(test)]
mod contrast;
mod controller;
mod grid;
mod logging;
mod palette;
mod paths;
#[cfg(test)]
mod perf;
mod settings;
mod strings;
mod text;
mod update;
mod win32;
mod window;

use anyhow::{Context, Result};
use devnotes_core::Timestamp;
use devnotes_sheets::Credentials;
use devnotes_store::{Store, daily_backup};
use settings::Settings;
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
    let mcp = std::env::args_os().nth(1).is_some_and(|arg| arg == "mcp");
    logging::init(
        &paths::logs_dir(&data),
        if mcp { "devnotes-mcp" } else { "devnotes" },
    );
    // A release build has no console, so panics go to the log file.
    std::panic::set_hook(Box::new(|info| {
        tracing::error!("panic: {info}");
    }));
    if mcp {
        return run_mcp(&data);
    }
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
    // One window per data folder: a second start shows the first window.
    let key = win32::instance_key(data);
    if !win32::claim_instance(key) {
        let found = win32::focus_other(key);
        tracing::info!(found, "already running, showed the open window");
        return Ok(());
    }

    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name(RENDERER.into())
        // Dark title bar (DWMWA_USE_IMMERSIVE_DARK_MODE); `window` then
        // paints it in the window's own colors where Windows 11 allows.
        .with_winit_window_attributes_hook(|attributes| {
            attributes.with_theme(Some(slint::winit_030::winit::window::Theme::Dark))
        })
        .select()
        .with_context(|| {
            format!("failed to start the winit backend with the {RENDERER} renderer")
        })?;

    let loaded = devnotes_sheets::credentials::load(&paths::credential_account(data));
    if let Err(err) = &loaded {
        tracing::error!("{err}");
    }
    let credentials = loaded.as_ref().ok().cloned().flatten();
    let store = open_active(data, credentials.as_ref())?;
    // Only when the saved connection was read: a failed read must not cost
    // the spreadsheet's database with changes not sent yet.
    let stale = if loaded.is_ok() {
        paths::stale_sheet_files(data, Some(store.path()))
    } else {
        Vec::new()
    };
    for stale in stale {
        match std::fs::remove_file(&stale) {
            Ok(()) => {
                tracing::info!(path = %stale.display(), "removed the database of a disconnected sheet")
            }
            Err(err) => tracing::warn!(path = %stale.display(), "could not remove: {err}"),
        }
    }
    maintain(&store, data);

    let settings_path = settings::settings_path(data);
    let settings = Settings::load(&settings_path);
    let window = AppWindow::new().context("failed to create the main window")?;
    window::restore(window.window(), settings.window);
    let app = controller::App::start(
        &window,
        store,
        data.to_owned(),
        credentials,
        settings.board,
        settings.recent.clone(),
    )?;
    let theme = window.global::<Theme>();
    let title = win32::TitleColors {
        caption: theme.get_window_bg(),
        text: theme.get_text_secondary(),
        border: theme.get_divider(),
    };
    let tracker = window::Tracker::install(
        window.window(),
        settings.window,
        key,
        title,
        controller::window_events(&app),
    );
    start_updates(&window, &app, data);
    window.run().context("event loop failed")?;
    app.borrow_mut().shutdown();
    let settings = Settings {
        window: tracker.placement(window.window()),
        board: app.borrow().board(),
        recent: app.borrow().recent(),
    };
    if let Err(err) = settings.save(&settings_path) {
        tracing::warn!("settings not saved: {err}");
    }
    if update::enabled() {
        update::install_staged(data);
    }
    tracing::info!("stopped");
    Ok(())
}

/// Tells about the update the last close installed and starts looking for
/// the next one. A build from source only says it does not update itself.
fn start_updates(
    window: &AppWindow,
    app: &std::rc::Rc<std::cell::RefCell<controller::App>>,
    data: &std::path::Path,
) {
    let state = window.global::<AppState>();
    if !update::enabled() {
        state.set_update_text(strings::UPDATES_OFF.into());
        return;
    }
    state.set_update_text(strings::UPDATES_AUTO.into());
    if let Some(version) = update::just_installed(data) {
        app.borrow_mut().notify(&strings::updated(&version));
    }
    let ui = window.as_weak();
    update::start(data.to_owned(), move |version| {
        let posted = ui.upgrade_in_event_loop(move |ui| {
            ui.global::<AppState>()
                .set_update_text(strings::update_ready(&version).into());
        });
        if let Err(err) = posted {
            tracing::warn!("the window is gone: {err}");
        }
    });
}

/// `devnotes.exe mcp`: the MCP server for Claude Code on stdin and stdout,
/// on the same database as the window. Started by Claude Code, not by the
/// user; stdout carries only the protocol.
fn run_mcp(data: &std::path::Path) -> Result<()> {
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        data = %data.display(),
        "starting MCP server"
    );
    let result = open_active(data, saved_credentials(data).as_ref())
        .and_then(|store| devnotes_mcp::run_stdio(store).context("MCP server failed"));
    match &result {
        Ok(()) => tracing::info!("MCP server stopped"),
        Err(err) => tracing::error!("{err:#}"),
    }
    result
}

/// The connection saved in the Windows Credential Manager, if any. A broken
/// entry is logged and treated as no connection.
fn saved_credentials(data: &std::path::Path) -> Option<Credentials> {
    match devnotes_sheets::credentials::load(&paths::credential_account(data)) {
        Ok(credentials) => credentials,
        Err(err) => {
            tracing::error!("{err}");
            None
        }
    }
}

/// Opens the connected spreadsheet's database, or `local.db`.
fn open_active(data: &std::path::Path, credentials: Option<&Credentials>) -> Result<Store> {
    let path = paths::database(data, credentials);
    let mut store = Store::open(&path).context("failed to open the database")?;
    if let Some(credentials) = credentials
        && !store.is_tracked()
    {
        store
            .track_sheet(&credentials.sheet_id)
            .context("failed to mark the database as the sheet's")?;
    }
    tracing::info!(database = %path.display(), "database opened");
    Ok(store)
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
