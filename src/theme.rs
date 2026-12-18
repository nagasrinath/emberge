//! Colours by role, so the screens never name a colour themselves: the dark
//! and light themes use the terminal's own palette (so its colour scheme
//! applies), and the mono theme (NO_COLOR) carries every meaning with bold,
//! underline and reverse video, and the marks that go with each state.

use std::collections::BTreeMap;
use std::str::FromStr;
use std::sync::OnceLock;

use ratatui::style::{Color, Modifier, Style};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Dark,
    Light,
    Mono,
}

#[derive(Debug, Clone)]
pub struct Theme {
    pub kind: Kind,
    /// Focused borders, keys, counts, links
    pub accent: Style,
    /// Secondary text: origins, explanations, unfocused borders
    pub dim: Style,
    /// Installed, done, prebuilt
    pub ok: Style,
    /// Staged changes, warnings
    pub warn: Style,
    /// Errors, removals, blockers
    pub error: Style,
    /// A USE flag that is on, and off (Portage's red and blue)
    pub flag_on: Style,
    pub flag_off: Style,
    /// Remarks: why it compiles, differs from the installed copy
    pub note: Style,
    /// Settings and overlay screens
    pub info: Style,
    /// The selected row
    pub selected: Style,
    /// Text on the coloured chips of the status bar
    pub chip_text: Color,
    /// ASCII marks instead of ● ⚙ ≠ → ✓ ✗ (the Linux console's fonts lack them)
    pub ascii: bool,
}

impl Theme {
    pub fn dark() -> Self {
        Theme {
            kind: Kind::Dark,
            accent: Style::new().fg(Color::Cyan),
            dim: Style::new().fg(Color::DarkGray),
            ok: Style::new().fg(Color::Green),
            warn: Style::new().fg(Color::Yellow),
            error: Style::new().fg(Color::Red),
            flag_on: Style::new().fg(Color::Red).add_modifier(Modifier::BOLD),
            flag_off: Style::new().fg(Color::Blue),
            note: Style::new().fg(Color::Magenta),
            info: Style::new().fg(Color::Blue),
            selected: Style::new().add_modifier(Modifier::REVERSED),
            chip_text: Color::Black,
            ascii: false,
        }
    }

    /// For light backgrounds: yellow and cyan text are unreadable there,
    /// and bright grey too faint
    pub fn light() -> Self {
        Theme {
            kind: Kind::Light,
            accent: Style::new().fg(Color::Blue),
            dim: Style::new().fg(Color::Gray),
            ok: Style::new().fg(Color::Green),
            warn: Style::new().fg(Color::Indexed(130)),
            error: Style::new().fg(Color::Red),
            flag_on: Style::new().fg(Color::Red).add_modifier(Modifier::BOLD),
            flag_off: Style::new().fg(Color::Blue),
            note: Style::new().fg(Color::Magenta),
            info: Style::new().fg(Color::Blue),
            selected: Style::new().add_modifier(Modifier::REVERSED),
            chip_text: Color::White,
            ascii: false,
        }
    }

    /// No colour at all (NO_COLOR): attributes and marks only
    pub fn mono() -> Self {
        let plain = Style::new();
        Theme {
            kind: Kind::Mono,
            accent: plain.add_modifier(Modifier::BOLD),
            dim: plain.add_modifier(Modifier::DIM),
            ok: plain,
            warn: plain.add_modifier(Modifier::UNDERLINED),
            error: plain.add_modifier(Modifier::BOLD),
            flag_on: plain.add_modifier(Modifier::BOLD),
            flag_off: plain,
            note: plain.add_modifier(Modifier::ITALIC),
            info: plain,
            selected: plain.add_modifier(Modifier::REVERSED),
            chip_text: Color::Reset,
            ascii: false,
        }
    }

    /// A chip of the status bar in the colour of a role: reverse video in mono
    pub fn chip(&self, role: Style) -> Style {
        if self.kind == Kind::Mono {
            return Style::new().add_modifier(Modifier::REVERSED | Modifier::BOLD);
        }
        Style::new()
            .fg(self.chip_text)
            .bg(role.fg.unwrap_or(Color::Gray))
            .add_modifier(Modifier::BOLD)
    }

    /// Sets the roles named in the config's [theme]: a colour name ("cyan",
    /// "light-red"), "#rrggbb" or a palette index ("130"), optionally with
    /// " bold", " underlined", " italic", " dim", " reversed"
    pub fn apply(&mut self, config: &BTreeMap<String, String>) -> Vec<String> {
        let mut problems = Vec::new();
        for (role, value) in config {
            let slot = match role.as_str() {
                "accent" => &mut self.accent,
                "dim" => &mut self.dim,
                "ok" => &mut self.ok,
                "warn" => &mut self.warn,
                "error" => &mut self.error,
                "flag_on" => &mut self.flag_on,
                "flag_off" => &mut self.flag_off,
                "note" => &mut self.note,
                "info" => &mut self.info,
                "selected" => &mut self.selected,
                "chip_text" => {
                    match Color::from_str(value.trim()) {
                        Ok(c) => self.chip_text = c,
                        Err(_) => {
                            problems.push(format!("[theme] chip_text: \"{value}\" is not a colour"))
                        }
                    }
                    continue;
                }
                _ => {
                    problems.push(format!(
                        "[theme] {role}: no such role (accent, dim, ok, warn, error, flag_on, flag_off, note, info, selected, chip_text)"
                    ));
                    continue;
                }
            };
            match parse_style(value) {
                Some(style) => *slot = style,
                None => problems.push(format!("[theme] {role}: \"{value}\" is not a colour")),
            }
        }
        problems
    }

    /// A mark, or its ASCII stand-in
    pub fn mark(&self, unicode: &'static str, ascii: &'static str) -> &'static str {
        if self.ascii {
            ascii
        } else {
            unicode
        }
    }
}

fn parse_style(value: &str) -> Option<Style> {
    let mut style = Style::new();
    for word in value.split_whitespace() {
        style = match word.to_ascii_lowercase().as_str() {
            "bold" => style.add_modifier(Modifier::BOLD),
            "underlined" | "underline" => style.add_modifier(Modifier::UNDERLINED),
            "italic" => style.add_modifier(Modifier::ITALIC),
            "dim" => style.add_modifier(Modifier::DIM),
            "reversed" | "reverse" => style.add_modifier(Modifier::REVERSED),
            "default" | "none" => style,
            colour => style.fg(Color::from_str(colour).ok()?),
        };
    }
    Some(style)
}

static THEME: OnceLock<Theme> = OnceLock::new();

/// Set once at start, before the first frame
pub fn set(theme: Theme) {
    let _ = THEME.set(theme);
}

/// The theme in use (dark until set)
pub fn get() -> &'static Theme {
    THEME.get_or_init(Theme::dark)
}

/// NO_COLOR set and not empty (no-color.org)
pub fn no_color() -> bool {
    std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty())
}

/// The Linux console's fonts have few of the marks
pub fn console() -> bool {
    std::env::var("TERM").is_ok_and(|t| t == "linux")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_overrides_roles() {
        let mut theme = Theme::dark();
        let mut config = BTreeMap::new();
        config.insert("accent".to_owned(), "#ff8800 bold".to_owned());
        config.insert("flag_on".to_owned(), "130".to_owned());
        config.insert("nope".to_owned(), "red".to_owned());
        config.insert("warn".to_owned(), "notacolour".to_owned());
        let problems = theme.apply(&config);
        assert_eq!(theme.accent.fg, Some(Color::Rgb(0xff, 0x88, 0)));
        assert!(theme.accent.add_modifier.contains(Modifier::BOLD));
        assert_eq!(theme.flag_on.fg, Some(Color::Indexed(130)));
        assert_eq!(problems.len(), 2, "{problems:?}");
    }

    #[test]
    fn mono_has_no_colour() {
        let t = Theme::mono();
        for s in [
            t.accent, t.dim, t.ok, t.warn, t.error, t.flag_on, t.flag_off, t.note, t.info,
        ] {
            assert_eq!(s.fg, None);
            assert_eq!(s.bg, None);
        }
        assert_eq!(t.chip(t.error).bg, None);
    }
}
