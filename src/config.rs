//! The config file: $XDG_CONFIG_HOME/emberge/config.toml (else
//! ~/.config/emberge/config.toml). Everything in it is optional; what cannot
//! be used is reported in the status bar and the rest still applies.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::Deserialize;

use crate::keys::{self, KeyConfig, Keymap};
use crate::theme::{self, Theme};

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub ui: Ui,
    pub theme: BTreeMap<String, String>,
    pub keys: KeyConfig,
}

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Ui {
    /// "auto" (the terminal's background), "dark", "light" or "mono"
    pub theme: String,
    /// Capture the mouse (off: the terminal selects text as usual)
    pub mouse: bool,
    /// "auto" (ASCII on the Linux console), "unicode" or "ascii"
    pub marks: String,
    /// Ring the terminal bell (and notify-send) when emerge stops
    pub notify: bool,
    /// Park the terminal cursor on the selected row, for screen readers and
    /// braille displays
    pub screen_reader: bool,
}

impl Default for Ui {
    fn default() -> Self {
        Ui {
            theme: "auto".into(),
            mouse: true,
            marks: "auto".into(),
            notify: true,
            screen_reader: false,
        }
    }
}

pub fn path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
        });
    base.join("emberge").join("config.toml")
}

/// Where emberge keeps what it remembers (the command log)
pub fn state_dir() -> PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                .join(".local")
                .join("state")
        });
    base.join("emberge")
}

/// What was read: the settings, and the problems to show
pub struct Loaded {
    pub config: Config,
    pub keys: Keymap,
    pub problems: Vec<String>,
}

pub fn parse(text: &str) -> (Config, Vec<String>) {
    match toml::from_str::<Config>(text) {
        Ok(c) => (c, Vec::new()),
        Err(e) => (
            Config::default(),
            vec![format!(
                "{}: {} (using the defaults)",
                path().display(),
                e.message()
            )],
        ),
    }
}

/// Reads the config and sets the theme. `forced_theme` comes from --theme or
/// --no-color, and wins over the file (no-color.org: explicit settings beat
/// NO_COLOR, NO_COLOR beats the file's colours)
pub fn load(forced_theme: Option<&str>) -> Loaded {
    let (config, mut problems) = match std::fs::read_to_string(path()) {
        Ok(text) => parse(&text),
        Err(_) => (Config::default(), Vec::new()),
    };
    let (keys, key_problems) = Keymap::new(&config.keys);
    problems.extend(key_problems);

    let wanted = forced_theme
        .map(str::to_owned)
        .or_else(|| theme::no_color().then(|| "mono".to_owned()))
        .unwrap_or_else(|| config.ui.theme.clone());
    let mut theme = match wanted.as_str() {
        "dark" => Theme::dark(),
        "light" => Theme::light(),
        "mono" | "none" | "no-color" => Theme::mono(),
        "auto" => {
            if detect_light() {
                Theme::light()
            } else {
                Theme::dark()
            }
        }
        other => {
            problems.push(format!(
                "[ui] theme = \"{other}\": use auto, dark, light or mono"
            ));
            Theme::dark()
        }
    };
    if theme.kind != theme::Kind::Mono {
        problems.extend(theme.apply(&config.theme));
    }
    theme.ascii = match config.ui.marks.as_str() {
        "ascii" => true,
        "unicode" => false,
        "auto" => theme::console(),
        other => {
            problems.push(format!(
                "[ui] marks = \"{other}\": use auto, unicode or ascii"
            ));
            theme::console()
        }
    };
    theme::set(theme);
    Loaded {
        config,
        keys,
        problems,
    }
}

/// A light background: the terminal says so (OSC 11, asked before the screen
/// is taken over, giving up quickly), else COLORFGBG
fn detect_light() -> bool {
    use terminal_colorsaurus::{theme_mode, QueryOptions, ThemeMode};
    let mut options = QueryOptions::default();
    options.timeout = std::time::Duration::from_millis(150);
    match theme_mode(options) {
        Ok(mode) => mode == ThemeMode::Light,
        Err(_) => std::env::var("COLORFGBG")
            .ok()
            .and_then(|v| v.rsplit(';').next().and_then(|bg| bg.parse::<u8>().ok()))
            .is_some_and(|bg| bg == 7 || bg == 15),
    }
}

/// An example config with every key, for --dump-config
pub fn example() -> String {
    format!(
        "# emberge config: {}\n\
         # Every setting is optional; remove what you do not change.\n\
         \n\
         [ui]\n\
         theme = \"auto\"      # auto, dark, light or mono (NO_COLOR also selects mono)\n\
         mouse = true        # off: the terminal selects text as usual (toggle: Alt-m or F2)\n\
         marks = \"auto\"      # auto (ASCII on the Linux console), unicode or ascii\n\
         notify = true       # bell and notify-send when emerge stops\n\
         screen_reader = false  # cursor on the selected row, no animations\n\
         \n\
         [theme]\n\
         # Roles: accent, dim, ok, warn, error, flag_on, flag_off, note, info,\n\
         # selected, chip_text. Values: a colour name, \"#rrggbb\" or a palette\n\
         # index, then bold, underlined, italic, dim or reversed.\n\
         # accent = \"cyan\"\n\
         # flag_on = \"red bold\"\n\
         \n\
         # Keys: a list per action, \"none\" to unbind. Keys look like\n\
         # \"a\", \"A\", \"ctrl-p\", \"alt-m\", \"space\", \"enter\", \"esc\", \"tab\",\n\
         # \"up\", \"pgdn\", \"home\", \"f2\".\n{}",
        path().display(),
        keys::default_config()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_example_parses_cleanly() {
        let (config, problems) = parse(&example());
        assert!(problems.is_empty(), "{problems:?}");
        assert!(config.ui.mouse);
        let (_, problems) = Keymap::new(&config.keys);
        assert!(problems.is_empty(), "{problems:?}");
    }

    #[test]
    fn unknown_settings_are_reported() {
        let (_, problems) = parse("[ui]\nmouse = false\ncolour = 1\n");
        assert_eq!(problems.len(), 1);
        let (config, problems) = parse("[ui]\nmouse = false\n[keys.global]\napply = \"x\"\n");
        assert!(problems.is_empty());
        assert!(!config.ui.mouse);
    }
}
