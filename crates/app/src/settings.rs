//! `settings.json` in the data folder: the window's size, position and
//! "развёрнуто", and the last view (grid or board). A missing or broken file
//! means the defaults; it is written again when the window closes.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

pub const SETTINGS_FILE: &str = "settings.json";

/// The window as it was when it closed, in physical pixels. The size and
/// position are those of the restored window, also when it was maximized,
/// so un-maximizing after a start goes back to them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    /// The outer top-left corner, frame included.
    pub x: i32,
    pub y: i32,
    /// The inner size, frame excluded.
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settings {
    pub window: Option<Placement>,
    /// The board was shown rather than the grid.
    pub board: bool,
    /// The notes opened last, newest first: the palette lists them.
    pub recent: Vec<String>,
}

pub fn settings_path(data: &Path) -> PathBuf {
    data.join(SETTINGS_FILE)
}

/// Sizes outside this range are a broken file, not a window.
const MAX_SIDE: u32 = 32_000;
/// More recent notes than the palette shows are not kept.
const MAX_RECENT: usize = 20;

impl Settings {
    pub fn load(path: &Path) -> Settings {
        match std::fs::read_to_string(path) {
            Ok(text) => Settings::parse(&text),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Settings::default(),
            Err(err) => {
                tracing::warn!(path = %path.display(), "settings not read: {err}");
                Settings::default()
            }
        }
    }

    /// Reads what it can; unknown or wrong values fall back to defaults.
    pub fn parse(text: &str) -> Settings {
        // Notepad and PowerShell may start the file with a byte order mark.
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let Ok(root) = serde_json::from_str::<Value>(text) else {
            tracing::warn!("settings.json is not JSON, using defaults");
            return Settings::default();
        };
        Settings {
            window: root.get("window").and_then(placement),
            board: root.get("view").and_then(Value::as_str) == Some("board"),
            recent: root
                .get("recent")
                .and_then(Value::as_array)
                .map(|ids| {
                    ids.iter()
                        .filter_map(Value::as_str)
                        .filter(|id| !id.is_empty())
                        .take(MAX_RECENT)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    pub fn to_json(&self) -> String {
        let mut root = json!({
            "view": if self.board { "board" } else { "grid" },
            "recent": self.recent,
        });
        if let Some(p) = self.window {
            root["window"] = json!({
                "x": p.x,
                "y": p.y,
                "width": p.width,
                "height": p.height,
                "maximized": p.maximized,
            });
        }
        let mut text = serde_json::to_string_pretty(&root).unwrap_or_default();
        text.push('\n');
        text
    }

    /// Writes next to the file and renames, so a crash leaves the old file.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let temp = path.with_extension("json.tmp");
        std::fs::write(&temp, self.to_json())?;
        std::fs::rename(&temp, path)
    }
}

fn placement(value: &Value) -> Option<Placement> {
    let int = |key: &str| value.get(key).and_then(Value::as_i64);
    let side = |key: &str| {
        int(key)
            .and_then(|v| u32::try_from(v).ok())
            .filter(|v| (1..=MAX_SIDE).contains(v))
    };
    let coordinate = |key: &str| int(key).and_then(|v| i32::try_from(v).ok());
    Some(Placement {
        x: coordinate("x")?,
        y: coordinate("y")?,
        width: side("width")?,
        height: side("height")?,
        maximized: value
            .get("maximized")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_settings_are_read_back() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = settings_path(dir.path());
        assert_eq!(Settings::load(&path), Settings::default());

        let settings = Settings {
            window: Some(Placement {
                x: -1900,
                y: 40,
                width: 1600,
                height: 900,
                maximized: true,
            }),
            board: true,
            recent: vec!["n1".into(), "n2".into()],
        };
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path), settings);
        assert!(!dir.path().join("settings.json.tmp").exists());

        let grid = Settings {
            window: None,
            board: false,
            recent: Vec::new(),
        };
        grid.save(&path).unwrap();
        assert_eq!(Settings::load(&path), grid);
    }

    #[test]
    fn broken_values_fall_back_to_defaults() {
        assert_eq!(Settings::parse("not json"), Settings::default());
        assert_eq!(Settings::parse("[]"), Settings::default());
        assert!(Settings::parse("\u{feff}{\"view\": \"board\"}").board);
        let parsed = Settings::parse(r#"{"view": "board", "window": {"x": 1, "y": 2}}"#);
        assert_eq!(parsed.window, None);
        assert!(parsed.board);
        for size in ["0", "-5", "40000", "\"800\""] {
            let text =
                format!(r#"{{"window": {{"x": 0, "y": 0, "width": {size}, "height": 700}}}}"#);
            assert_eq!(Settings::parse(&text).window, None, "{size}");
        }
        let without_flag =
            Settings::parse(r#"{"window": {"x": 0, "y": 0, "width": 1200, "height": 700}}"#);
        assert_eq!(without_flag.window.map(|p| p.maximized), Some(false));
        assert!(!without_flag.board);
        let recent = Settings::parse(r#"{"recent": ["a", 5, "", "b"]}"#);
        assert_eq!(recent.recent, ["a", "b"]);
    }
}
