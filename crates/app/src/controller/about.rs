//! The rest of the settings dialog: the Claude Code command, the data
//! folders and the program's version.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

use slint::ComponentHandle;

use super::{App, set_clipboard, with_app};
use crate::{AppState, AppWindow, paths, strings};

pub(super) fn install(ui: &AppWindow, app: &Rc<RefCell<App>>) {
    let state = ui.global::<AppState>();
    let weak: Weak<RefCell<App>> = Rc::downgrade(app);
    macro_rules! on {
        ($setter:ident, $method:ident) => {{
            let weak = weak.clone();
            state.$setter(move || with_app(&weak, App::$method));
        }};
    }
    on!(on_copy_mcp_command, copy_mcp_command);
    on!(on_open_data_folder, open_data_folder);
    on!(on_open_backups_folder, open_backups_folder);

    let data = app.borrow().data_dir.clone();
    state.set_app_version(env!("CARGO_PKG_VERSION").into());
    state.set_data_path(data.display().to_string().into());
    state.set_mcp_command(current_mcp_command(&data).into());
    state.set_font_licenses(FONT_LICENSES.join("\n\n").into());
}

/// The OFL notices of the fonts embedded into the binary, shown in
/// "О программе" as the license asks.
const FONT_LICENSES: [&str; 2] = [
    include_str!("../../assets/fonts/OFL-Inter.txt"),
    include_str!("../../assets/fonts/OFL-JetBrainsMono.txt"),
];

/// The command for this exe and data folder; the data folder is passed
/// only when it is not the usual one.
fn current_mcp_command(data: &Path) -> String {
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("devnotes.exe"));
    let custom = std::env::var_os(paths::DATA_DIR_VAR)
        .is_some_and(|v| !v.is_empty())
        .then_some(data);
    mcp_command(&exe, custom)
}

/// `claude mcp add` for every project of the user (`--scope user`), as in
/// docs/MCP.md. The path is quoted: it may contain spaces.
pub fn mcp_command(exe: &Path, data_dir: Option<&Path>) -> String {
    let env = data_dir
        .map(|dir| {
            // `--transport` keeps the name from being read as a variable.
            format!(
                "--env {}={} --transport stdio ",
                paths::DATA_DIR_VAR,
                quoted_if_spaced(dir)
            )
        })
        .unwrap_or_default();
    format!(
        "claude mcp add --scope user {env}devnotes -- \"{}\" mcp",
        exe.display()
    )
}

fn quoted_if_spaced(path: &Path) -> String {
    let text = path.display().to_string();
    if text.contains(' ') {
        format!("\"{text}\"")
    } else {
        text
    }
}

impl App {
    fn copy_mcp_command(&mut self) {
        let command = current_mcp_command(&self.data_dir);
        let message = match set_clipboard(&command) {
            Ok(()) => strings::MCP_COMMAND_COPIED,
            Err(err) => {
                tracing::error!("clipboard: {err}");
                strings::COPY_FAILED
            }
        };
        self.show_toast(message, Vec::new());
    }

    fn open_data_folder(&mut self) {
        let dir = self.data_dir.clone();
        self.open_folder(&dir);
    }

    fn open_backups_folder(&mut self) {
        let dir = paths::backups_dir(&self.data_dir);
        self.open_folder(&dir);
    }

    /// Shows the folder in Explorer; creates it if nothing was saved there yet.
    fn open_folder(&mut self, dir: &Path) {
        let opened = std::fs::create_dir_all(dir).and_then(|()| {
            std::process::Command::new("explorer.exe")
                .arg(dir)
                .spawn()
                .map(drop)
        });
        if let Err(err) = opened {
            tracing::error!(dir = %dir.display(), "could not open the folder: {err}");
            self.show_toast(strings::FOLDER_OPEN_FAILED, Vec::new());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_names_this_exe_and_a_custom_data_folder() {
        assert_eq!(
            mcp_command(Path::new(r"C:\Users\Анна\Downloads\DevNotes.exe"), None),
            r#"claude mcp add --scope user devnotes -- "C:\Users\Анна\Downloads\DevNotes.exe" mcp"#
        );
        assert_eq!(
            mcp_command(
                Path::new(r"D:\My Apps\devnotes.exe"),
                Some(Path::new(r"D:\DevNotesDesktop\.devdata"))
            ),
            r#"claude mcp add --scope user --env DEVNOTES_DATA_DIR=D:\DevNotesDesktop\.devdata --transport stdio devnotes -- "D:\My Apps\devnotes.exe" mcp"#
        );
        assert!(
            mcp_command(Path::new("devnotes.exe"), Some(Path::new(r"D:\my data")))
                .contains(r#"DEVNOTES_DATA_DIR="D:\my data" "#)
        );
    }
}
