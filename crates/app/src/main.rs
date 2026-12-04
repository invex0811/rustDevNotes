// Release builds use the GUI subsystem so no console window opens.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use anyhow::{Context, Result};

slint::include_modules!();

/// Renderer compiled into this build, see the `renderer-*` features.
const RENDERER: &str = if cfg!(feature = "renderer-skia") {
    "skia"
} else {
    "femtovg"
};

fn main() -> Result<()> {
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name(RENDERER.into())
        .select()
        .with_context(|| {
            format!("failed to start the winit backend with the {RENDERER} renderer")
        })?;

    let window = AppWindow::new().context("failed to create the main window")?;
    window.run().context("event loop failed")?;
    Ok(())
}
