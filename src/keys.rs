//! The keys: one table of every action, its default keys and what it does.
//! The status-bar hints, the help screen and the command palette are drawn
//! from it, and the config file rebinds keys through it, so they never
//! disagree.
//!
//! Handlers match on each action's first default key (its canonical key);
//! a key pressed is first translated to the canonical key of the action it
//! is bound to.

use std::collections::{BTreeMap, HashMap, HashSet};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// Where a key works
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Ctx {
    /// The package list, the flags and the versions alike
    Global,
    List,
    Flags,
    Versions,
    Preview,
    Pending,
    News,
    Security,
    Settings,
    Overlays,
    /// The emerge pane once emerge stopped, and its scrolling
    Running,
}

impl Ctx {
    pub const ALL: [Ctx; 11] = [
        Ctx::Global,
        Ctx::List,
        Ctx::Flags,
        Ctx::Versions,
        Ctx::Preview,
        Ctx::Pending,
        Ctx::News,
        Ctx::Security,
        Ctx::Settings,
        Ctx::Overlays,
        Ctx::Running,
    ];

    /// Its name in the config file
    pub fn name(self) -> &'static str {
        match self {
            Ctx::Global => "global",
            Ctx::List => "list",
            Ctx::Flags => "flags",
            Ctx::Versions => "versions",
            Ctx::Preview => "preview",
            Ctx::Pending => "pending",
            Ctx::News => "news",
            Ctx::Security => "security",
            Ctx::Settings => "settings",
            Ctx::Overlays => "overlays",
            Ctx::Running => "running",
        }
    }

    /// The heading in the help screen
    pub fn title(self) -> &'static str {
        match self {
            Ctx::Global => "Everywhere in the main screen",
            Ctx::List => "Package list",
            Ctx::Flags => "USE flags",
            Ctx::Versions => "Versions",
            Ctx::Preview => "Apply preview",
            Ctx::Pending => "Pending changes (c)",
            Ctx::News => "News (N)",
            Ctx::Security => "Security advisories (S)",
            Ctx::Settings => "System settings (G)",
            Ctx::Overlays => "Overlays (O)",
            Ctx::Running => "Emerge pane",
        }
    }

    fn from_name(name: &str) -> Option<Ctx> {
        Ctx::ALL.into_iter().find(|c| c.name() == name)
    }

    /// The contexts whose keys work here, most specific first
    pub fn chain(self) -> &'static [Ctx] {
        match self {
            Ctx::List => &[Ctx::List, Ctx::Global],
            Ctx::Flags => &[Ctx::Flags, Ctx::Global],
            Ctx::Versions => &[Ctx::Versions, Ctx::Global],
            Ctx::Global => &[Ctx::Global],
            Ctx::Preview => &[Ctx::Preview],
            Ctx::Pending => &[Ctx::Pending],
            Ctx::News => &[Ctx::News],
            Ctx::Security => &[Ctx::Security],
            Ctx::Settings => &[Ctx::Settings],
            Ctx::Overlays => &[Ctx::Overlays],
            Ctx::Running => &[Ctx::Running],
        }
    }
}

pub struct Binding {
    pub ctx: Ctx,
    /// Its name in the config file
    pub action: &'static str,
    /// Default keys; the first is the one the handlers match on
    pub keys: &'static [&'static str],
    pub desc: &'static str,
    /// Its label in the status-bar hints, when it has one there (most
    /// important first)
    pub hint: Option<&'static str>,
}

const fn b(
    ctx: Ctx,
    action: &'static str,
    keys: &'static [&'static str],
    desc: &'static str,
    hint: Option<&'static str>,
) -> Binding {
    Binding {
        ctx,
        action,
        keys,
        desc,
        hint,
    }
}

use Ctx::*;

pub const BINDINGS: &[Binding] = &[
    // Everywhere in the main screen
    b(Global, "help", &["?"], "all the keys", Some("help")),
    b(
        Global,
        "palette",
        &[":", "ctrl-p"],
        "command palette: find any action by name",
        Some("commands"),
    ),
    b(
        Global,
        "search",
        &["/"],
        "new search (Esc in the list clears the current one)",
        Some("search"),
    ),
    b(
        Global,
        "install",
        &["+"],
        "queue the package for installation",
        Some("install"),
    ),
    b(
        Global,
        "toggle-install",
        &["i"],
        "queue or unqueue the package",
        None,
    ),
    b(
        Global,
        "remove",
        &["-"],
        "unqueue; on an installed package, mark it for removal",
        Some("remove"),
    ),
    b(
        Global,
        "versions",
        &["v"],
        "go to the versions: mask or unmask single versions",
        Some("versions"),
    ),
    b(
        Global,
        "licenses",
        &["L"],
        "accept the licenses the package needs (package.license)",
        None,
    ),
    b(
        Global,
        "testing",
        &["t"],
        "accept (or stop accepting) testing versions",
        None,
    ),
    b(
        Global,
        "match-binary",
        &["b"],
        "set the flags to the nearest prebuilt binary",
        None,
    ),
    b(
        Global,
        "installed-only",
        &["I"],
        "show installed packages only",
        None,
    ),
    b(
        Global,
        "why",
        &["w"],
        "why is this installed: what needs it",
        None,
    ),
    b(
        Global,
        "changes",
        &["c"],
        "pending changes",
        Some("changes"),
    ),
    b(Global, "undo", &["u"], "undo the last change", Some("undo")),
    b(
        Global,
        "redo",
        &["ctrl-r"],
        "redo what undo took back",
        None,
    ),
    b(
        Global,
        "apply",
        &["A"],
        "apply: preview what emerge will do; A again runs it",
        Some("apply"),
    ),
    b(
        Global,
        "update-world",
        &["U"],
        "update the whole system (emerge -uDN @world): opens the preview",
        None,
    ),
    b(
        Global,
        "depclean",
        &["D"],
        "remove what nothing needs (emerge --depclean): opens the preview",
        None,
    ),
    b(Global, "news", &["N"], "read Gentoo's news items", None),
    b(
        Global,
        "security",
        &["S"],
        "security advisories (GLSA) that affect this system",
        None,
    ),
    b(
        Global,
        "settings",
        &["G"],
        "system settings: profile, global USE, VIDEO_CARDS, jobs...",
        None,
    ),
    b(
        Global,
        "overlays",
        &["O"],
        "overlays: enable or disable them (eselect repository)",
        None,
    ),
    b(
        Global,
        "log",
        &["!"],
        "log of the commands emberge ran and the files it wrote",
        None,
    ),
    b(
        Global,
        "mouse",
        &["M-m", "f2"],
        "mouse on or off (off lets the terminal select text)",
        None,
    ),
    b(
        Global,
        "copy",
        &["y"],
        "copy the package's atom (OSC 52, works over SSH)",
        None,
    ),
    b(Global, "pane-search", &["1"], "go to the search", None),
    b(Global, "pane-list", &["2"], "go to the package list", None),
    b(Global, "pane-flags", &["3"], "go to the USE flags", None),
    b(Global, "pane-versions", &["4"], "go to the versions", None),
    b(
        Global,
        "quit",
        &["q"],
        "quit (asks when changes are not applied)",
        Some("quit"),
    ),
    b(
        Global,
        "quit-anyway",
        &["Q"],
        "quit without applying the changes",
        None,
    ),
    // Package list
    b(List, "up", &["k", "up"], "move up", None),
    b(List, "down", &["j", "down"], "move down", None),
    b(List, "page-up", &["pgup"], "page up", None),
    b(List, "page-down", &["pgdn"], "page down", None),
    b(List, "top", &["g", "home"], "first package", None),
    b(List, "bottom", &["G", "end"], "last package", None),
    b(
        List,
        "flags",
        &["enter", "tab", "right", "l"],
        "go to the USE flags",
        Some("flags"),
    ),
    b(List, "clear-search", &["esc"], "clear the search", None),
    b(
        List,
        "scope",
        &["s"],
        "search scope: all, installed, world, queued",
        None,
    ),
    // USE flags
    b(Flags, "up", &["k", "up"], "move up", None),
    b(Flags, "down", &["j", "down"], "move down", None),
    b(Flags, "page-up", &["pgup"], "page up", None),
    b(Flags, "page-down", &["pgdn"], "page down", None),
    b(
        Flags,
        "toggle",
        &["space", "enter"],
        "switch the flag for this package",
        Some("switch"),
    ),
    b(
        Flags,
        "drop",
        &["d"],
        "drop emberge's setting for the flag",
        Some("default"),
    ),
    b(
        Flags,
        "only",
        &["o"],
        "only this one on in its group (l10n_*, python_targets_*...)",
        None,
    ),
    b(
        Flags,
        "group",
        &["*"],
        "switch the whole group on or off",
        None,
    ),
    b(
        Flags,
        "back",
        &["esc", "tab", "left", "h"],
        "back to the package list",
        Some("back"),
    ),
    // Versions
    b(Versions, "up", &["k", "up"], "move up", None),
    b(Versions, "down", &["j", "down"], "move down", None),
    b(
        Versions,
        "mask",
        &["m"],
        "mask this version, or unmask one the repository masks",
        Some("mask"),
    ),
    b(
        Versions,
        "ebuild",
        &["e"],
        "read the version's ebuild, and what changed from the installed one",
        Some("ebuild"),
    ),
    b(
        Versions,
        "mask-newer",
        &["M"],
        "mask this version and everything newer",
        Some("mask newer"),
    ),
    b(
        Versions,
        "back",
        &["esc", "tab", "left", "h", "v"],
        "back to the package list",
        Some("back"),
    ),
    // Preview
    b(
        Preview,
        "run",
        &["A", "enter", "y"],
        "run it: write the files, then emerge in a pane",
        Some("run"),
    ),
    b(
        Preview,
        "accept",
        &["a"],
        "make the changes emerge asks for, and check again",
        Some("accept emerge's changes"),
    ),
    b(
        Preview,
        "cancel",
        &["esc", "n", "q"],
        "back, changing nothing",
        Some("back"),
    ),
    b(Preview, "down", &["j", "down"], "scroll down", None),
    b(Preview, "up", &["k", "up"], "scroll up", None),
    b(Preview, "page-down", &["pgdn", "space"], "page down", None),
    b(Preview, "page-up", &["pgup"], "page up", None),
    b(
        Preview,
        "next-tab",
        &["tab", "right", "l"],
        "next tab: overview, packages by action, risks, the exact commands",
        Some("commands"),
    ),
    b(
        Preview,
        "prev-tab",
        &["backtab", "left", "h"],
        "the previous tab",
        None,
    ),
    // Pending changes
    b(Pending, "up", &["k", "up"], "move up", None),
    b(Pending, "down", &["j", "down"], "move down", None),
    b(
        Pending,
        "drop",
        &["x", "-", "delete", "backspace"],
        "drop this change",
        Some("drop"),
    ),
    b(
        Pending,
        "drop-all",
        &["X"],
        "drop every change",
        Some("drop all"),
    ),
    b(
        Pending,
        "undo",
        &["u"],
        "undo the last change",
        Some("undo"),
    ),
    b(
        Pending,
        "apply",
        &["A"],
        "apply: preview, then run",
        Some("apply"),
    ),
    b(Pending, "close", &["esc", "c", "q"], "close", Some("close")),
    // News
    b(News, "up", &["k", "up"], "previous item", None),
    b(News, "down", &["j", "down"], "next item", None),
    b(
        News,
        "page-down",
        &["pgdn", "space"],
        "scroll the item down",
        Some("scroll"),
    ),
    b(News, "page-up", &["pgup"], "scroll the item up", None),
    b(
        News,
        "mark-read",
        &["m"],
        "mark them all read (eselect news read)",
        Some("mark read"),
    ),
    b(
        News,
        "unread-only",
        &["f"],
        "unread items only, or all",
        Some("unread only"),
    ),
    b(News, "close", &["esc", "q", "N"], "close", Some("close")),
    // Security
    b(Security, "up", &["k", "up"], "scroll up", None),
    b(Security, "down", &["j", "down"], "scroll down", None),
    b(Security, "page-down", &["pgdn", "space"], "page down", None),
    b(Security, "page-up", &["pgup"], "page up", None),
    b(
        Security,
        "fix",
        &["f"],
        "fix them all (glsa-check --fix), with a preview",
        Some("fix"),
    ),
    b(
        Security,
        "recheck",
        &["r"],
        "check again",
        Some("check again"),
    ),
    b(
        Security,
        "close",
        &["esc", "q", "S"],
        "close",
        Some("close"),
    ),
    // Settings
    b(Settings, "up", &["k", "up"], "move up", None),
    b(Settings, "down", &["j", "down"], "move down", None),
    b(Settings, "page-up", &["pgup"], "page up", None),
    b(Settings, "page-down", &["pgdn"], "page down", None),
    b(
        Settings,
        "options",
        &["right", "l"],
        "go to the section's options",
        None,
    ),
    b(
        Settings,
        "sections",
        &["left", "h"],
        "back to the sections",
        None,
    ),
    b(
        Settings,
        "switch-pane",
        &["tab"],
        "between the sections and their options",
        None,
    ),
    b(
        Settings,
        "toggle",
        &["space", "enter"],
        "switch the option",
        Some("switch"),
    ),
    b(
        Settings,
        "filter",
        &["/"],
        "filter the options",
        Some("filter"),
    ),
    b(Settings, "more", &["+", "="], "more jobs", None),
    b(Settings, "less", &["-"], "fewer jobs", None),
    b(
        Settings,
        "reset",
        &["r"],
        "back to the profile's default",
        Some("reset"),
    ),
    b(Settings, "undo", &["u"], "undo the last change", None),
    b(Settings, "changes", &["c"], "pending changes", None),
    b(
        Settings,
        "apply",
        &["A"],
        "apply: preview, then run",
        Some("apply"),
    ),
    b(
        Settings,
        "close",
        &["esc", "q", "G"],
        "close",
        Some("close"),
    ),
    // Overlays
    b(Overlays, "up", &["k", "up"], "move up", None),
    b(Overlays, "down", &["j", "down"], "move down", None),
    b(Overlays, "page-up", &["pgup"], "page up", None),
    b(Overlays, "page-down", &["pgdn"], "page down", None),
    b(Overlays, "top", &["g", "home"], "first overlay", None),
    b(Overlays, "bottom", &["G", "end"], "last overlay", None),
    b(
        Overlays,
        "toggle",
        &["space", "enter"],
        "enable or disable the overlay",
        Some("enable/disable"),
    ),
    b(
        Overlays,
        "filter",
        &["/"],
        "filter by name and description",
        Some("filter"),
    ),
    b(
        Overlays,
        "sync",
        &["s"],
        "sync every repository (emaint sync --auto)",
        Some("sync all"),
    ),
    b(Overlays, "undo", &["u"], "undo the last change", None),
    b(Overlays, "changes", &["c"], "pending changes", None),
    b(
        Overlays,
        "apply",
        &["A"],
        "apply: preview, then run",
        Some("apply"),
    ),
    b(
        Overlays,
        "close",
        &["esc", "q", "O"],
        "close",
        Some("close"),
    ),
    // Emerge pane
    b(
        Running,
        "scroll-up",
        &["pgup"],
        "scroll back",
        Some("scroll"),
    ),
    b(Running, "scroll-down", &["pgdn"], "scroll forward", None),
    b(
        Running,
        "zoom",
        &["ctrl-z"],
        "the pane fills the screen, or not",
        Some("zoom"),
    ),
    b(
        Running,
        "close",
        &["enter", "esc", "q"],
        "close the pane once emerge stopped",
        Some("close"),
    ),
    b(
        Running,
        "hide",
        &["ctrl-b"],
        "browse the packages while emerge runs (Ctrl-B brings it back)",
        Some("browse"),
    ),
    b(
        Global,
        "show-run",
        &["ctrl-b"],
        "back to the emerge pane, when it runs in the background",
        None,
    ),
    b(
        Global,
        "build-settings",
        &["E"],
        "build settings for the package (package.env): jobs, LTO, compiler, debug",
        None,
    ),
    b(
        Running,
        "stop-after",
        &["ctrl-x"],
        "stop once the packages building now are done (again: take it back)",
        Some("stop after this"),
    ),
    b(
        Running,
        "jobs",
        &["ctrl-t"],
        "each package building now, with the end of its build log",
        Some("jobs"),
    ),
    b(
        Running,
        "resume",
        &["r"],
        "after a stop: go on where emerge stopped (emerge --resume)",
        None,
    ),
    b(
        Running,
        "resume-skip",
        &["s"],
        "after a failure: go on without the package that failed (--skipfirst)",
        None,
    ),
    b(
        List,
        "which-key",
        &["space"],
        "show the keys that work here; press one to run it",
        Some("keys"),
    ),
    b(
        Preview,
        "review",
        &["e"],
        "read the ebuilds that come from overlays, one after another",
        Some("read overlay ebuilds"),
    ),
    b(
        Global,
        "backups",
        &["B"],
        "the files emberge replaced, kept at each apply: put one back",
        Some("backups"),
    ),
    b(
        Global,
        "welcome",
        &["f1"],
        "the welcome screen and its choices, again",
        None,
    ),
    b(
        Pending,
        "export",
        &["e"],
        "save the queued packages as a set file (for emerge @set)",
        Some("export set"),
    ),
];

/// A key as written in the config file: "a", "A", "ctrl-p", "M-m" (Alt),
/// "space", "enter", "esc", "tab", "backtab", "up", "pgdn", "f2"...
pub fn parse(spec: &str) -> Option<(KeyCode, KeyModifiers)> {
    let mut mods = KeyModifiers::NONE;
    let mut rest = spec;
    loop {
        let lower = rest.to_ascii_lowercase();
        let strip = |p: &str| lower.starts_with(p) && rest.len() > p.len();
        if strip("ctrl-") || strip("c-") {
            mods |= KeyModifiers::CONTROL;
        } else if strip("alt-") || strip("m-") || strip("a-") {
            mods |= KeyModifiers::ALT;
        } else {
            break;
        }
        rest = &rest[rest.find('-')? + 1..];
    }
    let code = match rest.to_ascii_lowercase().as_str() {
        "space" => KeyCode::Char(' '),
        "enter" | "return" => KeyCode::Enter,
        "esc" | "escape" => KeyCode::Esc,
        "tab" => KeyCode::Tab,
        "backtab" | "s-tab" => KeyCode::BackTab,
        "backspace" | "bs" => KeyCode::Backspace,
        "delete" | "del" => KeyCode::Delete,
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "pgup" | "pageup" => KeyCode::PageUp,
        "pgdn" | "pagedown" => KeyCode::PageDown,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "minus" => KeyCode::Char('-'),
        "plus" => KeyCode::Char('+'),
        f if f.len() > 1 && f.starts_with('f') => KeyCode::F(f[1..].parse().ok()?),
        _ => {
            let mut chars = rest.chars();
            let c = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            // Ctrl keys come as lower case
            KeyCode::Char(if mods.contains(KeyModifiers::CONTROL) {
                c.to_ascii_lowercase()
            } else {
                c
            })
        }
    };
    Some((code, mods))
}

/// How a key is shown: "A", "Ctrl-P", "Alt-m", "Space", "PgDn"
pub fn show(spec: &str) -> String {
    let Some((code, mods)) = parse(spec) else {
        return spec.to_owned();
    };
    let mut s = String::new();
    if mods.contains(KeyModifiers::CONTROL) {
        s.push_str("Ctrl-");
    }
    if mods.contains(KeyModifiers::ALT) {
        s.push_str("Alt-");
    }
    s.push_str(&match code {
        KeyCode::Char(' ') => "Space".into(),
        KeyCode::Char(c) if mods.contains(KeyModifiers::CONTROL) => c.to_ascii_uppercase().into(),
        KeyCode::Char(c) => c.to_string(),
        KeyCode::Enter => "Enter".into(),
        KeyCode::Esc => "Esc".into(),
        KeyCode::Tab => "Tab".into(),
        KeyCode::BackTab => "Shift-Tab".into(),
        KeyCode::Backspace => "Backspace".into(),
        KeyCode::Delete => "Del".into(),
        KeyCode::Up => "↑".into(),
        KeyCode::Down => "↓".into(),
        KeyCode::Left => "←".into(),
        KeyCode::Right => "→".into(),
        KeyCode::PageUp => "PgUp".into(),
        KeyCode::PageDown => "PgDn".into(),
        KeyCode::Home => "Home".into(),
        KeyCode::End => "End".into(),
        KeyCode::F(n) => format!("F{n}"),
        other => format!("{other:?}"),
    });
    s
}

/// A key pressed, made comparable: Shift is part of the character
fn normal(code: KeyCode, mods: KeyModifiers) -> (KeyCode, KeyModifiers) {
    let mods = mods & (KeyModifiers::CONTROL | KeyModifiers::ALT);
    let code = match code {
        KeyCode::Char(c) if mods.contains(KeyModifiers::CONTROL) => {
            KeyCode::Char(c.to_ascii_lowercase())
        }
        other => other,
    };
    (code, mods)
}

/// The keys in effect: the defaults with the config file's changes
pub struct Keymap {
    /// For each context: key pressed → the action's index in BINDINGS
    map: HashMap<Ctx, HashMap<(KeyCode, KeyModifiers), usize>>,
    /// Default keys taken away by the config, per context
    unbound: HashMap<Ctx, HashSet<(KeyCode, KeyModifiers)>>,
    /// The keys of each binding, as configured
    keys: Vec<Vec<String>>,
}

impl Default for Keymap {
    fn default() -> Self {
        Self::new(&BTreeMap::new()).0
    }
}

/// The [keys] part of the config: context → action → keys
/// The [keys.*] sections of a key preset, for the config file: "emacs"
/// adds Ctrl-P/N and Ctrl-V/Alt-V to moving around (the palette keeps ":");
/// "vim" is the default
pub fn preset(name: &str) -> String {
    if name != "emacs" {
        return String::new();
    }
    let extra = [
        ("up", "ctrl-p"),
        ("down", "ctrl-n"),
        ("page-up", "M-v"),
        ("page-down", "ctrl-v"),
    ];
    let mut out = String::from("\n[keys.global]\npalette = \":\"\n");
    let mut section = None;
    for b in BINDINGS {
        let Some((_, key)) = extra.iter().find(|(a, _)| *a == b.action) else {
            continue;
        };
        if section != Some(b.ctx) {
            out.push_str(&format!("\n[keys.{}]\n", b.ctx.name()));
            section = Some(b.ctx);
        }
        let keys: Vec<String> = b
            .keys
            .iter()
            .chain(std::iter::once(key))
            .map(|k| format!("\"{k}\""))
            .collect();
        out.push_str(&format!("{} = [{}]\n", b.action, keys.join(", ")));
    }
    out
}

pub type KeyConfig = BTreeMap<String, BTreeMap<String, KeyList>>;

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(untagged)]
pub enum KeyList {
    One(String),
    Many(Vec<String>),
}

impl KeyList {
    fn list(&self) -> Vec<String> {
        match self {
            KeyList::One(k) => vec![k.clone()],
            KeyList::Many(k) => k.clone(),
        }
    }
}

impl Keymap {
    /// The defaults changed by the config; also returns what in the config
    /// could not be used, so it is shown instead of failing
    pub fn new(config: &KeyConfig) -> (Self, Vec<String>) {
        let mut problems = Vec::new();
        let mut keys: Vec<Vec<String>> = BINDINGS
            .iter()
            .map(|b| b.keys.iter().map(|k| (*k).to_owned()).collect())
            .collect();
        for (ctx_name, actions) in config {
            let Some(ctx) = Ctx::from_name(ctx_name) else {
                problems.push(format!(
                    "[keys.{ctx_name}]: no such place (one of {})",
                    ctx_names()
                ));
                continue;
            };
            for (action, list) in actions {
                let Some(i) = BINDINGS
                    .iter()
                    .position(|b| b.ctx == ctx && b.action == action)
                else {
                    problems.push(format!("[keys.{ctx_name}] {action}: no such action there"));
                    continue;
                };
                let mut new = Vec::new();
                for k in list.list() {
                    if k == "none" || k.is_empty() {
                        continue;
                    }
                    if parse(&k).is_some() {
                        new.push(k);
                    } else {
                        problems.push(format!("[keys.{ctx_name}] {action}: \"{k}\" is not a key"));
                    }
                }
                keys[i] = new;
            }
        }
        let mut map: HashMap<Ctx, HashMap<_, usize>> = HashMap::new();
        let mut unbound: HashMap<Ctx, HashSet<_>> = HashMap::new();
        for (i, b) in BINDINGS.iter().enumerate() {
            for k in b.keys {
                if let Some((c, m)) = parse(k) {
                    unbound.entry(b.ctx).or_default().insert(normal(c, m));
                }
            }
            for k in &keys[i] {
                if let Some((c, m)) = parse(k) {
                    let key = normal(c, m);
                    if let Some(&other) = map.get(&b.ctx).and_then(|m| m.get(&key)) {
                        if other != i {
                            problems.push(format!(
                                "{} is bound twice in [keys.{}]: {} and {}",
                                show(k),
                                b.ctx.name(),
                                BINDINGS[other].action,
                                b.action
                            ));
                            continue;
                        }
                    }
                    map.entry(b.ctx).or_default().insert(key, i);
                }
            }
        }
        // A default key stays bound only through its action's keys
        for (ctx, set) in unbound.iter_mut() {
            if let Some(m) = map.get(ctx) {
                set.retain(|k| !m.contains_key(k));
            }
        }
        (Keymap { map, unbound, keys }, problems)
    }

    /// The key the handlers expect for this key pressed here: the canonical
    /// key of the action it is bound to; None when the config took it away;
    /// other keys unchanged
    pub fn translate(&self, ctx: Ctx, key: KeyEvent) -> Option<KeyEvent> {
        let pressed = normal(key.code, key.modifiers);
        for c in ctx.chain() {
            if let Some(&i) = self.map.get(c).and_then(|m| m.get(&pressed)) {
                return Some(canonical(i));
            }
        }
        for c in ctx.chain() {
            if self.unbound.get(c).is_some_and(|s| s.contains(&pressed)) {
                return None;
            }
        }
        Some(key)
    }

    /// The key event that runs an action (for the command palette)
    pub fn event_for(&self, index: usize) -> KeyEvent {
        canonical(index)
    }

    /// The action's keys, as shown: "A", "Ctrl-P"
    pub fn keys_of(&self, index: usize) -> Vec<String> {
        self.keys[index].iter().map(|k| show(k)).collect()
    }

    /// The first key of an action here, as shown (for hints and messages)
    pub fn key(&self, ctx: Ctx, action: &str) -> String {
        BINDINGS
            .iter()
            .position(|b| b.ctx == ctx && b.action == action)
            .and_then(|i| self.keys[i].first())
            .map_or_else(|| "(unbound)".to_owned(), |k| show(k))
    }

    /// The status-bar hints here: (keys, label), most important first
    pub fn hints(&self, ctx: Ctx) -> Vec<(String, &'static str)> {
        let mut out = Vec::new();
        for c in ctx.chain() {
            for (i, b) in BINDINGS.iter().enumerate() {
                if b.ctx == *c {
                    if let (Some(label), Some(k)) = (b.hint, self.keys[i].first()) {
                        out.push((show(k), label));
                    }
                }
            }
        }
        // help last but always kept: the caller truncates from the end
        // before it
        if let Some(at) = out.iter().position(|(_, l)| *l == "help") {
            let help = out.remove(at);
            out.push(help);
        }
        out
    }
}

fn ctx_names() -> String {
    Ctx::ALL.map(|c| c.name()).join(", ")
}

/// The handlers match on the first default key
fn canonical(index: usize) -> KeyEvent {
    let (code, mods) = parse(BINDINGS[index].keys[0]).expect("default keys parse");
    KeyEvent::new(code, mods)
}

/// The default config's [keys] section, every action listed, for
/// --dump-config
pub fn default_config() -> String {
    let mut out = String::new();
    for ctx in Ctx::ALL {
        out.push_str(&format!("\n[keys.{}]\n", ctx.name()));
        for b in BINDINGS.iter().filter(|b| b.ctx == ctx) {
            let keys: Vec<String> = b
                .keys
                .iter()
                .map(|k| format!("\"{}\"", k.replace('\\', "\\\\").replace('"', "\\\"")))
                .collect();
            out.push_str(&format!(
                "{} = [{}]  # {}\n",
                b.action,
                keys.join(", "),
                b.desc
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    #[test]
    fn the_emacs_preset_is_valid() {
        let text = super::preset("emacs");
        let config: KeyConfig = toml::from_str::<BTreeMap<String, KeyConfig>>(&text)
            .unwrap()
            .remove("keys")
            .unwrap();
        let (keys, problems) = Keymap::new(&config);
        assert!(problems.is_empty(), "{problems:?}");
        let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        assert_eq!(
            keys.translate(Ctx::List, ctrl('n')).map(|k| k.code),
            Some(KeyCode::Char('j'))
        );
        assert!(super::preset("vim").is_empty());
    }

    #[test]
    fn every_default_key_parses_once_per_context() {
        let (_, problems) = Keymap::new(&BTreeMap::new());
        assert!(problems.is_empty(), "{problems:?}");
        for b in BINDINGS {
            for k in b.keys {
                assert!(parse(k).is_some(), "{k}");
            }
        }
    }

    #[test]
    fn parses_keys() {
        assert_eq!(parse("A"), Some((KeyCode::Char('A'), KeyModifiers::NONE)));
        assert_eq!(
            parse("ctrl-P"),
            Some((KeyCode::Char('p'), KeyModifiers::CONTROL))
        );
        assert_eq!(parse("M-m"), Some((KeyCode::Char('m'), KeyModifiers::ALT)));
        assert_eq!(
            parse("space"),
            Some((KeyCode::Char(' '), KeyModifiers::NONE))
        );
        assert_eq!(parse("-"), Some((KeyCode::Char('-'), KeyModifiers::NONE)));
        assert_eq!(parse("f2"), Some((KeyCode::F(2), KeyModifiers::NONE)));
        assert_eq!(parse("nope"), None);
        assert_eq!(show("ctrl-p"), "Ctrl-P");
    }

    #[test]
    fn rebinding_moves_the_action_and_frees_the_old_key() {
        let mut config = KeyConfig::new();
        config
            .entry("global".into())
            .or_default()
            .insert("apply".into(), KeyList::One("x".into()));
        let (keys, problems) = Keymap::new(&config);
        assert!(problems.is_empty(), "{problems:?}");
        // x now applies: the handlers see A
        assert_eq!(keys.translate(Ctx::List, key('x')), Some(key('A')));
        // A no longer does anything
        assert_eq!(keys.translate(Ctx::List, key('A')), None);
        // Unrelated keys pass through
        assert_eq!(keys.translate(Ctx::List, key('z')), Some(key('z')));
        assert_eq!(keys.key(Ctx::Global, "apply"), "x");
    }

    #[test]
    fn the_more_specific_context_wins() {
        let keys = Keymap::default();
        // v leaves the versions, and goes to them from the list
        assert_eq!(
            keys.translate(Ctx::Versions, key('v')),
            Some(KeyEvent::from(KeyCode::Esc))
        );
        assert_eq!(keys.translate(Ctx::List, key('v')), Some(key('v')));
    }

    #[test]
    fn reports_bad_config() {
        let mut config = KeyConfig::new();
        config.entry("lst".into()).or_default();
        config
            .entry("list".into())
            .or_default()
            .insert("fly".into(), KeyList::One("x".into()));
        config
            .entry("flags".into())
            .or_default()
            .insert("drop".into(), KeyList::One("ctrl-".into()));
        let (_, problems) = Keymap::new(&config);
        assert_eq!(problems.len(), 3, "{problems:?}");
    }

    #[test]
    fn help_is_the_last_hint() {
        let keys = Keymap::default();
        let hints = keys.hints(Ctx::List);
        assert_eq!(hints.last().unwrap().1, "help");
        assert!(hints.iter().any(|(_, l)| *l == "flags"));
    }

    #[test]
    fn dumped_config_reads_back() {
        let text = default_config();
        let parsed: BTreeMap<String, KeyConfig> = toml::from_str(&text).unwrap();
        let (_, problems) = Keymap::new(&parsed["keys"]);
        assert!(problems.is_empty(), "{problems:?}");
    }
}
