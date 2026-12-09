//! Text contrast of the theme: every text color against every surface it
//! is drawn on reaches 4.5:1 (WCAG AA). The colors are read from
//! `ui/theme.slint`, so a change there is checked here.

use std::collections::HashMap;

const THEME: &str = include_str!("../ui/theme.slint");

/// Minimum contrast for body text.
const AA: f64 = 4.5;

/// `name: #RRGGBB;` declarations of the theme.
fn tokens() -> HashMap<String, [f64; 3]> {
    THEME
        .lines()
        .filter_map(|line| {
            let line = line.trim().strip_prefix("out property <color> ")?;
            let (name, value) = line.split_once(':')?;
            let hex = value.trim().strip_prefix('#')?.strip_suffix(';')?;
            Some((name.trim().to_owned(), rgb(hex)))
        })
        .collect()
}

/// The label palette of `tag-color`: `root.tag-…` names or `#RRGGBB`.
fn tag_colors() -> Vec<[f64; 3]> {
    let t = tokens();
    let start = THEME.find("tag-color(").expect("tag-color in theme");
    let list = &THEME[start..];
    let list = &list[list.find('[').unwrap() + 1..list.find(']').unwrap()];
    list.split(',')
        .map(|item| {
            let item = item.trim();
            match item.strip_prefix("root.") {
                Some(name) => *t.get(name).unwrap_or_else(|| panic!("{name} in theme")),
                None => rgb(item.trim_start_matches('#')),
            }
        })
        .collect()
}

fn rgb(hex: &str) -> [f64; 3] {
    let channel = |i: usize| f64::from(u8::from_str_radix(&hex[i..i + 2], 16).unwrap());
    [channel(0), channel(2), channel(4)]
}

fn luminance(color: [f64; 3]) -> f64 {
    let linear = |c: f64| {
        let c = c / 255.0;
        if c <= 0.039_28 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(color[0]) + 0.7152 * linear(color[1]) + 0.0722 * linear(color[2])
}

fn contrast(a: [f64; 3], b: [f64; 3]) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// `top` with `alpha` over `bottom`, as badges are drawn.
fn blend(top: [f64; 3], alpha: f64, bottom: [f64; 3]) -> [f64; 3] {
    [0, 1, 2].map(|i| top[i] * alpha + bottom[i] * (1.0 - alpha))
}

#[test]
fn text_is_readable_on_every_surface() {
    let t = tokens();
    let c = |name: &str| *t.get(name).unwrap_or_else(|| panic!("{name} in theme"));
    let surfaces = [
        "window-bg",
        "sidebar-bg",
        "panel-bg",
        "card-bg",
        "selected-bg",
        "segment-selected-bg",
        "hover-bg",
        "input-bg",
        "code-bg",
        "card-red",
        "card-violet",
        "card-green",
        "card-yellow",
    ];
    let mut failures = Vec::new();
    let mut check = |fg_name: &str, fg: [f64; 3], bg_name: &str, bg: [f64; 3]| {
        let ratio = contrast(fg, bg);
        if ratio < AA {
            failures.push(format!("{fg_name} on {bg_name}: {ratio:.2}"));
        }
    };

    for text in ["text", "text-secondary", "accent", "danger", "ai-text"] {
        for surface in surfaces {
            check(text, c(text), surface, c(surface));
        }
    }
    // Tertiary text (captions, meta) is never drawn on a selected segment
    // or a pressed button: those show the primary text.
    for surface in surfaces.iter().filter(|s| **s != "segment-selected-bg") {
        check("text-muted", c("text-muted"), surface, c(surface));
    }
    check("on-accent", c("on-accent"), "accent", c("accent"));

    // Tinted blocks: a search match (accent at 20 %), the "ИИ" mark
    // (accent at 7 %) and "Как починил" (green at 5 %), on cards and panels.
    let accent = c("accent");
    for surface in ["card-bg", "panel-bg", "window-bg", "selected-bg"] {
        let bg = c(surface);
        check(
            "match-text",
            c("match-text"),
            surface,
            blend(accent, 0.2, bg),
        );
        check("ai-text", c("ai-text"), surface, blend(accent, 0.07, bg));
        let solution = blend(c("tag-green"), 0.05, bg);
        check("tag-green", c("tag-green"), surface, solution);
        check("text", c("text"), surface, solution);
    }

    // Status and label badges: colored text on the same color at 14 %, on
    // any card or panel.
    let alpha: f64 = THEME
        .split("badge-bg-alpha:")
        .nth(1)
        .and_then(|rest| rest.split(';').next())
        .and_then(|v| v.trim().parse().ok())
        .expect("badge-bg-alpha in theme");
    let mut tones: Vec<(String, [f64; 3])> = ["status-new", "status-wip", "status-done"]
        .iter()
        .map(|name| (name.to_string(), c(name)))
        .collect();
    tones.extend(
        tag_colors()
            .into_iter()
            .enumerate()
            .map(|(i, color)| (format!("tag-color({i})"), color)),
    );
    // Badges sit on cards, panels and list rows, never on a selected segment.
    // The same colors also stand as plain text: "как починил:" in the
    // palette, the counts of the status segments, the sync state.
    for (name, tone) in &tones {
        for surface in surfaces.iter().filter(|s| **s != "segment-selected-bg") {
            let badge = blend(*tone, alpha, c(surface));
            check(name, *tone, &format!("its badge on {surface}"), badge);
            check(name, *tone, surface, c(surface));
        }
    }

    assert!(
        failures.is_empty(),
        "contrast below 4.5:1:\n{}",
        failures.join("\n")
    );
}

#[test]
fn contrast_matches_known_values() {
    let white = [255.0; 3];
    let black = [0.0; 3];
    assert!((contrast(white, black) - 21.0).abs() < 1e-9);
    assert!((contrast(white, white) - 1.0).abs() < 1e-9);
    // #767676 on white is the classic 4.54:1.
    assert!((contrast(rgb("767676"), white) - 4.54).abs() < 0.01);
}
