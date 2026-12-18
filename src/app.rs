//! Application state and key handling.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;
use ratatui::crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind,
    KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};
use ratatui::crossterm::{execute, queue};
use ratatui::layout::{Position, Rect};
use ratatui::widgets::{ListState, TableState};
use ratatui::DefaultTerminal;
use serde::{Deserialize, Serialize};

use crate::history::History;
use crate::keys::{self, Ctx, Keymap};
use crate::news::{self, NewsItem};
use crate::portage::{Bridge, EbuildText, Flag, PkgEntry, PkgInfo, Response, WhyAnswer};
use crate::preflight::{self, Preview};
use crate::repos::RepoInfo;
use crate::runner::Runner;
use crate::security::{self, Advisory};
use crate::settings::{self, Globals};
use crate::stage::{self, Overrides, Plan};
use crate::ui;

/// Details are asked for once the selection rests this long, not for every
/// package scrolled past
const INFO_DELAY: Duration = Duration::from_millis(100);
/// How often counting clocks move on screen
const LIVE_REDRAW: Duration = Duration::from_millis(500);
/// Waiting for input while a worker may answer, and while nothing happens
const BUSY_POLL: Duration = Duration::from_millis(30);
const IDLE_POLL: Duration = Duration::from_millis(500);
const UNDO_LIMIT: usize = 200;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    /// Typing searches; the arrow keys still move the list
    Search,
    List,
    Flags,
    /// The versions table: masking and unmasking single versions
    Versions,
}

/// What emberge does to one version, staged or saved
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VersionMark {
    None,
    /// Masked by emberge's file
    Masked,
    /// Unmasked by emberge's file
    Unmasked,
    MaskStaged,
    UnmaskStaged,
    /// Going back to how the repository has it
    ResetStaged,
}

/// Whether `atom` ("=cp-v" or ">=cp-v") covers `version`, given the
/// versions newest first (Portage's order, reversed)
fn covers(atom: &str, cp: &str, version: &str, newest_first: &[&str]) -> bool {
    if let Some(v) = atom.strip_prefix(&format!(">={cp}-")) {
        match (
            newest_first.iter().position(|x| *x == v),
            newest_first.iter().position(|x| *x == version),
        ) {
            (Some(limit), Some(at)) => at <= limit,
            _ => false,
        }
    } else {
        atom == format!("={cp}-{version}")
    }
}

/// The licenses a version still needs accepted, from Portage's mask reason
/// "google-chrome license(s)"
pub fn missing_licenses(masks: &[String]) -> Vec<String> {
    masks
        .iter()
        .filter_map(|m| m.strip_suffix(" license(s)"))
        .flat_map(|l| l.split_whitespace().map(str::to_owned))
        .collect()
}

pub enum Mode {
    Normal,
    /// What applying would do, worked out by emerge --pretend
    Preview(Box<PreviewView>),
    /// The apply script running in a pane
    Running(Box<Runner>),
    Pending,
    News,
    Security,
    Settings,
    Overlays,
    Help,
    /// Every action by name, to run one
    Palette(PaletteView),
    /// The commands emberge ran as root and the files it wrote
    Log,
    /// What needs an installed package
    Why(Box<WhyView>),
    /// A version's ebuild
    Ebuild(Box<EbuildView>),
    /// A package's build settings (package.env)
    Env(EnvView),
    /// The keys of a context, after the leader (Space): the next key runs
    WhichKey(Ctx),
    /// The first start: a few choices, saved in the config file
    Welcome(WelcomeView),
    /// The backups of the files emberge replaced
    Backups(BackupsView),
}

pub struct BackupsView {
    pub list: Vec<stage::Backup>,
    pub sel: usize,
    /// Showing what restoring the selected one runs, before it does
    pub confirm: bool,
}

/// The choices of the first start: (setting, values, what it does)
pub const WELCOME: &[(&str, &[&str], &str)] = &[
    (
        "theme",
        &["auto", "dark", "light", "mono"],
        "colours: auto follows the terminal's background; mono has none",
    ),
    (
        "mouse",
        &["true", "false"],
        "click and scroll in emberge (off: the terminal selects text as usual)",
    ),
    (
        "marks",
        &["auto", "unicode", "ascii"],
        "symbols: ascii for fonts and consoles without them",
    ),
    (
        "notify",
        &["true", "false"],
        "a bell and a desktop notification when emerge ends",
    ),
    (
        "screen_reader",
        &["false", "true"],
        "keep the terminal cursor on the selected row, for screen readers",
    ),
    (
        "keys",
        &["vim", "emacs"],
        "j k g G move (vim), or also Ctrl-P/N, Ctrl-V, Alt-V (emacs)",
    ),
];

#[derive(Default)]
pub struct WelcomeView {
    pub sel: usize,
    /// The value chosen for each setting (index in its values)
    pub choice: [usize; 6],
}

pub struct EnvView {
    pub cp: String,
    pub sel: usize,
}

pub struct EbuildView {
    pub cpv: String,
    pub answer: Option<Result<EbuildText, String>>,
    /// Show the changes from the installed ebuild (else the whole text)
    pub diff: bool,
    pub scroll: u16,
    /// The screen it was opened from, to go back to (the preview)
    pub back: Option<Box<Mode>>,
}

#[derive(Default)]
pub struct PaletteView {
    pub query: String,
    pub cursor: usize,
    pub sel: usize,
    /// The keys' context the palette was opened from
    pub ctx: Option<Ctx>,
}

pub struct WhyView {
    pub cp: String,
    pub answer: Option<Result<WhyAnswer, String>>,
    pub scroll: u16,
}

/// Which packages the list shows
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Scope {
    #[default]
    All,
    Installed,
    /// In the world file: installed on purpose
    World,
    /// Queued, marked for removal or changed
    Changed,
    /// In an overlay
    Overlay,
}

impl Scope {
    pub fn label(self) -> &'static str {
        match self {
            Scope::All => "all",
            Scope::Installed => "installed",
            Scope::World => "world",
            Scope::Changed => "changed",
            Scope::Overlay => "in overlays",
        }
    }
}

/// One line of the command log
#[derive(Debug, Clone)]
pub struct LogEntry {
    pub when: String,
    pub what: String,
    /// The shell commands, or the result
    pub detail: String,
}

/// The parts of the settings screen
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Section {
    Profile,
    /// Index into Globals::variables
    Var(usize),
    Jobs,
}

/// Where the settings screen is
#[derive(Default)]
pub struct SettingsView {
    pub section: usize,
    /// In the options (else in the section list)
    pub in_options: bool,
    pub options: ListState,
    pub filter: String,
    /// Typing into the filter
    pub typing: bool,
}

/// The variables of make.conf emberge edits, besides MAKEOPTS
const MANAGED: [&str; 7] = [
    "USE",
    "VIDEO_CARDS",
    "INPUT_DEVICES",
    "L10N",
    "FEATURES",
    "ACCEPT_KEYWORDS",
    "MAKEOPTS",
];

/// The preview's tabs
pub const PREVIEW_TABS: [&str; 4] = ["Overview", "Packages", "Risks", "Commands"];

pub struct PreviewView {
    /// Unread news items when the preview opened: read them before applying
    pub unread_news: usize,
    pub plan: Plan,
    pub preview: Option<Preview>,
    rx: Option<Receiver<Preview>>,
    pub started: Instant,
    pub scroll: u16,
    /// Which of PREVIEW_TABS shows
    pub tab: u8,
    /// The overlay ebuild e shows next
    pub next_review: usize,
}

impl PreviewView {
    /// Whether applying would change anything (once the preview is known)
    pub fn has_work(&self) -> bool {
        let files = self.plan.files_change()
            || self.plan.globals_change()
            || !self.plan.repo_enable.is_empty()
            || !self.plan.repo_disable.is_empty();
        match &self.preview {
            Some(p) => {
                files || !p.entries.is_empty() || !p.removable.is_empty() || !p.cleanup.is_empty()
            }
            None => true,
        }
    }
}

/// Where a flag's shown state comes from
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// What Portage does now (see Flag::origin)
    None,
    /// Set in emberge's file, unchanged
    Saved,
    /// Changed here, not yet applied
    Staged,
    /// emberge's setting is removed when applied
    Removed,
}

/// Whether the version emerge would install comes prebuilt
pub enum BinStatus {
    /// No binary packages on this system
    Unused,
    /// The binhost has no build of this version
    NoBuild,
    /// A -bin package: it installs the upstream build, nothing compiles
    Upstream,
    Prebuilt,
    /// The nearest build differs in these flags ("+gtk": on here, off in the build)
    Compiles(Vec<String>),
}

/// One staged change, as listed in the pending panel
pub enum PendingItem {
    RepoEnable(String),
    RepoDisable(String),
    Mask(String),
    Unmask(String),
    /// Licenses accepted for a package
    License(String),
    /// Build settings of a package (package.env)
    Env(String),
    Profile(String),
    /// A make.conf variable
    Setting(String),
    UpdateWorld,
    Depclean,
    Install(String),
    Remove(String),
    Use(String),
    Keyword(String),
}

#[derive(Clone)]
struct Snapshot {
    pending: Overrides,
    queue: BTreeSet<String>,
    remove: BTreeSet<String>,
    update_world: bool,
    depclean: bool,
    make_conf: String,
    profile_new: Option<String>,
    repo_enable: BTreeSet<String>,
    repo_disable: BTreeSet<String>,
}

/// Where things were drawn, for the mouse
#[derive(Default, Clone, Copy)]
pub struct Areas {
    pub list: Rect,
    pub flags: Rect,
}

#[derive(Serialize, Deserialize)]
struct ListCache {
    arch: String,
    packages: Vec<PkgEntry>,
    #[serde(default)]
    repos: BTreeMap<String, String>,
}

fn cache_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("emberge").join("packages.json"))
}

fn load_cache() -> Option<ListCache> {
    let text = std::fs::read_to_string(cache_path()?).ok()?;
    serde_json::from_str(&text).ok()
}

fn save_cache(cache: &ListCache) {
    let Some(path) = cache_path() else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string(cache) {
        let tmp = path.with_extension("tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(tmp, path);
        }
    }
}

pub struct App {
    bridge: Bridge,
    pub arch: String,
    pub packages: Vec<PkgEntry>,
    /// Lower-case "category/name description" of each package, for searching
    haystack: Vec<String>,
    /// Indexes into `packages` matching the search, best match first
    pub filtered: Vec<usize>,
    pub query: String,
    /// The emerge pane shows each job and its build log
    pub jobs_view: bool,
    /// Where the cursor is in the query, in characters
    pub query_cursor: usize,
    pub scope: Scope,
    /// The world file's entries (for the world scope)
    world: BTreeSet<String>,
    /// The keys in effect (defaults and the config file's)
    pub keys: Keymap,
    pub mouse: bool,
    pub notify: bool,
    pub screen_reader: bool,
    pub log: Vec<LogEntry>,
    pub log_scroll: u16,
    /// Undone snapshots, for redo
    future: Vec<Snapshot>,
    pub help_filter: String,
    pub help_scroll: u16,
    /// Show only unread news
    pub news_unread_only: bool,
    /// The emerge pane fills the screen
    pub zoomed: bool,
    /// Bytes for the terminal, written after the next frame (OSC 52 copy)
    pub osc: Option<String>,
    /// The emerge pane, hidden while the user browses
    pub background: Option<Box<Runner>>,
    pub selected: usize,
    /// First row shown in the package list, and how many fit (set when drawing)
    pub offset: usize,
    pub page: usize,
    pub focus: Focus,
    pub mode: Mode,
    pub cache: HashMap<String, PkgInfo>,
    pub failed: HashMap<String, String>,
    /// The package whose details were drawn last, kept on screen while the
    /// next one loads
    pub last_shown: Option<String>,
    in_flight: HashSet<String>,
    selected_at: Instant,
    pub flags: ListState,
    /// The row selected in the versions table (newest first)
    pub versions: TableState,
    pub saved: Overrides,
    pub pending: Overrides,
    pub queue: BTreeSet<String>,
    pub remove: BTreeSet<String>,
    pub update_world: bool,
    pub depclean: bool,
    history: Vec<Snapshot>,
    /// Repository name -> location
    repos: BTreeMap<String, String>,
    pub news: Vec<NewsItem>,
    pub news_sel: usize,
    pub news_scroll: u16,
    /// None while glsa-check runs
    pub advisories: Option<Result<Vec<Advisory>, String>>,
    advisories_rx: Option<Receiver<Result<Vec<Advisory>, String>>>,
    /// The advisories shown come from the last check, made then (while a
    /// new one runs, or when it failed)
    pub advisories_from: Option<String>,
    pub sec_sel: usize,
    pub sec_scroll: u16,
    /// Past compile times, read when something is applied
    pub build_times: Option<History>,
    /// The system-wide settings, asked for when the settings screen opens
    pub globals: Option<Globals>,
    globals_asked: bool,
    /// make.conf as on disk, and with the staged changes
    pub make_conf_saved: String,
    pub make_conf: String,
    pub profile_new: Option<String>,
    pub settings_view: SettingsView,
    /// The running apply changes make.conf or the profile
    applying_globals: bool,
    /// The overlays, asked for when the overlays screen opens
    pub repo_info: Option<RepoInfo>,
    repo_asked: bool,
    pub repo_sel: ListState,
    pub repo_filter: String,
    pub repo_typing: bool,
    pub repo_enable: BTreeSet<String>,
    pub repo_disable: BTreeSet<String>,
    pub areas: Areas,
    pub pending_sel: usize,
    pub message: String,
    /// No package list yet
    pub loading: bool,
    /// Showing the cached list while Portage reads the current one
    pub refreshing: bool,
    quit: bool,
}

/// Lower is better: exact name, name prefix, in the name, in the category,
/// then every word of the search somewhere in the name or description.
/// Within each, the acct-group/acct-user packages (service accounts, never
/// what anyone searches for) come after the rest. `haystack` is the
/// lower-case "category/name description".
/// A search: words to find, plus "cat:" (category contains) and "!word"
/// (leave out what has it)
#[derive(Debug, Default, PartialEq)]
pub struct Filter {
    pub words: String,
    pub category: Vec<String>,
    pub without: Vec<String>,
    /// ::repo: only packages in that overlay ("::gentoo": in no overlay)
    pub repo: Option<String>,
    /// desc:word: the word in the name or description, not just the name
    pub desc: Vec<String>,
}

impl Filter {
    pub fn parse(query: &str) -> Self {
        let mut f = Filter::default();
        let mut words = Vec::new();
        for token in query.to_lowercase().split_whitespace() {
            if let Some(cat) = token.strip_prefix("cat:").filter(|c| !c.is_empty()) {
                f.category.push(cat.to_owned());
            } else if let Some(repo) = token.strip_prefix("::").filter(|r| !r.is_empty()) {
                f.repo = Some(repo.to_owned());
            } else if let Some(word) = token.strip_prefix("desc:").filter(|w| !w.is_empty()) {
                f.desc.push(word.to_owned());
            } else if let Some(word) = token.strip_prefix('!').filter(|w| !w.is_empty()) {
                f.without.push(word.to_owned());
            } else if !matches!(token, "cat:" | "!" | "::" | "desc:") {
                words.push(token.to_owned());
            }
        }
        f.words = words.join(" ");
        f
    }

    fn keeps(&self, p: &PkgEntry, haystack: &str) -> bool {
        let category = p.cp.split_once('/').map_or("", |(c, _)| c);
        let repo_ok = match self.repo.as_deref() {
            None => true,
            Some("gentoo") => p.repos.is_empty(),
            Some(r) => p.repos.iter().any(|x| x == r),
        };
        repo_ok
            && self.category.iter().all(|c| category.contains(c.as_str()))
            && self.desc.iter().all(|w| haystack.contains(w.as_str()))
            && !self.without.iter().any(|w| haystack.contains(w.as_str()))
    }
}

fn score(cp: &str, haystack: &str, query: &str) -> Option<u8> {
    if query.is_empty() {
        return Some(0);
    }
    let cp = cp.to_lowercase();
    let (category, name) = cp.split_once('/').unwrap_or(("", cp.as_str()));
    let rank = if name == query {
        0
    } else if name.starts_with(query) {
        1
    } else if name.contains(query) {
        2
    } else if cp.contains(query) {
        3
    } else if query.split_whitespace().all(|word| haystack.contains(word)) {
        4
    } else {
        return None;
    };
    Some(rank * 2 + u8::from(category.starts_with("acct-")))
}

fn contains(area: Rect, column: u16, row: u16) -> bool {
    area.contains(Position { x: column, y: row })
}

/// Compares the flags that would be used with each binary build
pub fn bin_status(info: &PkgInfo, on: &BTreeSet<String>) -> BinStatus {
    if info.cp.ends_with("-bin") {
        return BinStatus::Upstream;
    }
    if !info.binhost {
        return BinStatus::Unused;
    }
    let mut nearest: Option<Vec<String>> = None;
    for build in &info.binaries {
        let build: BTreeSet<&str> = build.iter().map(String::as_str).collect();
        let mut diff: Vec<String> = on
            .iter()
            .filter(|f| !build.contains(f.as_str()))
            .map(|f| format!("+{f}"))
            .collect();
        diff.extend(
            build
                .iter()
                .filter(|f| !on.contains(**f))
                .map(|f| format!("-{f}")),
        );
        if diff.is_empty() {
            return BinStatus::Prebuilt;
        }
        if nearest.as_ref().is_none_or(|n| diff.len() < n.len()) {
            nearest = Some(diff);
        }
    }
    match nearest {
        Some(diff) => BinStatus::Compiles(diff),
        None => BinStatus::NoBuild,
    }
}

impl App {
    pub fn new(bridge: Bridge) -> Self {
        let saved = Overrides::load();
        let mut app = Self {
            bridge,
            arch: "amd64".into(),
            packages: Vec::new(),
            haystack: Vec::new(),
            filtered: Vec::new(),
            query: String::new(),
            query_cursor: 0,
            jobs_view: false,
            scope: Scope::All,
            world: read_world(),
            keys: Keymap::default(),
            mouse: true,
            notify: true,
            screen_reader: false,
            log: Vec::new(),
            log_scroll: 0,
            future: Vec::new(),
            help_filter: String::new(),
            help_scroll: 0,
            news_unread_only: false,
            zoomed: false,
            osc: None,
            background: None,
            selected: 0,
            offset: 0,
            page: 10,
            focus: Focus::Search,
            mode: Mode::Normal,
            cache: HashMap::new(),
            failed: HashMap::new(),
            last_shown: None,
            in_flight: HashSet::new(),
            selected_at: Instant::now(),
            flags: ListState::default().with_selected(Some(0)),
            versions: TableState::default().with_selected(Some(0)),
            pending: saved.clone(),
            saved,
            queue: BTreeSet::new(),
            remove: BTreeSet::new(),
            update_world: false,
            depclean: false,
            history: Vec::new(),
            repos: BTreeMap::new(),
            news: Vec::new(),
            news_sel: 0,
            news_scroll: 0,
            advisories: None,
            advisories_rx: None,
            advisories_from: None,
            sec_sel: 0,
            sec_scroll: 0,
            build_times: None,
            globals: None,
            globals_asked: false,
            make_conf_saved: String::new(),
            make_conf: String::new(),
            profile_new: None,
            settings_view: SettingsView::default(),
            applying_globals: false,
            repo_info: None,
            repo_asked: false,
            repo_sel: ListState::default().with_selected(Some(0)),
            repo_filter: String::new(),
            repo_typing: false,
            repo_enable: BTreeSet::new(),
            repo_disable: BTreeSet::new(),
            areas: Areas::default(),
            pending_sel: 0,
            message: String::new(),
            loading: true,
            refreshing: false,
            quit: false,
        };
        // Start from the list saved last time; Portage's answer replaces it
        if let Some(cached) = load_cache() {
            app.arch = cached.arch;
            app.repos = cached.repos;
            app.news = news::load(&app.repos);
            app.set_packages(cached.packages);
            app.loading = false;
            app.refreshing = true;
            app.refilter(None);
        }
        app.check_security();
        app.make_conf_saved = std::fs::read_to_string(settings::MAKE_CONF).unwrap_or_default();
        app.make_conf = app.make_conf_saved.clone();
        // First run: where the keys are
        let seen = crate::config::state_dir().join("seen");
        if !seen.exists() {
            app.message =
                "Welcome: type to search · ? lists every key · : finds any command".into();
            if !crate::config::path().exists() {
                app.mode = Mode::Welcome(WelcomeView::default());
            }
            if std::fs::create_dir_all(crate::config::state_dir()).is_ok() {
                let _ = std::fs::write(&seen, "");
            }
        } else if app.message.is_empty() {
            app.message = tip_of_the_day().into();
        }
        if !stage::legacy_present().is_empty() {
            app.message = "Your zz-gentoo-tui settings are read as before; the next apply moves them to zz-emberge".into();
        }
        app
    }

    /// The sections of the settings screen, in order
    pub fn sections(&self) -> Vec<Section> {
        let mut out = vec![Section::Profile];
        if let Some(g) = &self.globals {
            out.extend((0..g.variables.len()).map(Section::Var));
        }
        out.push(Section::Jobs);
        out
    }

    pub fn current_section(&self) -> Section {
        let sections = self.sections();
        sections[self.settings_view.section.min(sections.len() - 1)]
    }

    /// The indexes of the options shown in the current section (filtered)
    pub fn section_items(&self) -> Vec<usize> {
        let Some(g) = &self.globals else {
            return Vec::new();
        };
        let filter = self.settings_view.filter.to_lowercase();
        let hit = |name: &str, desc: &str| {
            filter.is_empty()
                || name.to_lowercase().contains(&filter)
                || desc.to_lowercase().contains(&filter)
        };
        match self.current_section() {
            Section::Profile => (0..g.profiles.len())
                .filter(|&i| hit(&g.profiles[i].name, ""))
                .collect(),
            Section::Var(v) => {
                let var = &g.variables[v];
                (0..var.options.len())
                    .filter(|&i| hit(&var.options[i].name, &var.options[i].desc))
                    .collect()
            }
            Section::Jobs => Vec::new(),
        }
    }

    /// The profile in effect after apply
    pub fn profile_target(&self) -> Option<&str> {
        self.profile_new
            .as_deref()
            .or(self.globals.as_ref().map(|g| g.current_profile.as_str()))
    }

    /// How many make.conf variables and profile changes are staged
    pub fn settings_changes(&self) -> usize {
        self.pending_items()
            .iter()
            .filter(|i| {
                matches!(
                    i,
                    PendingItem::Setting(_)
                        | PendingItem::Profile(_)
                        | PendingItem::RepoEnable(_)
                        | PendingItem::RepoDisable(_)
                )
            })
            .count()
    }

    /// Puts make.conf back byte for byte when no managed variable differs
    fn tidy_make_conf(&mut self) {
        let same = MANAGED.iter().all(|v| {
            settings::tokens(&self.make_conf, v) == settings::tokens(&self.make_conf_saved, v)
        });
        if same {
            self.make_conf = self.make_conf_saved.clone();
        }
    }

    fn open_settings(&mut self) {
        if !self.globals_asked {
            self.bridge.globals();
            self.globals_asked = true;
        }
        self.mode = Mode::Settings;
    }

    fn settings_toggle(&mut self) {
        let Some(g) = &self.globals else { return };
        let items = self.section_items();
        let Some(&index) = self
            .settings_view
            .options
            .selected()
            .and_then(|i| items.get(i))
        else {
            return;
        };
        match self.current_section() {
            Section::Profile => {
                let name = g.profiles[index].name.clone();
                let current = g.current_profile.clone();
                self.checkpoint();
                self.profile_new = (name != current).then(|| name.clone());
                self.message = if name == current {
                    "Staying on the current profile".into()
                } else {
                    format!("Profile {name} staged: A previews the whole-system update it needs")
                };
            }
            Section::Var(v) => {
                let var = g.variables[v].clone();
                let opt = var.options[index].name.clone();
                let (on, source) = var.state(&self.make_conf, &opt);
                match source {
                    settings::Source::Forced => {
                        self.message = format!("{opt} is forced on by the profile")
                    }
                    settings::Source::Masked => {
                        self.message = format!("{opt} is masked by the profile")
                    }
                    _ => {
                        self.checkpoint();
                        self.make_conf = var.toggle(&self.make_conf, &opt);
                        self.tidy_make_conf();
                        self.message = format!(
                            "{} {opt} {}: A shows what it rebuilds",
                            var.name,
                            if on { "off" } else { "on" }
                        );
                    }
                }
            }
            Section::Jobs => {}
        }
    }

    fn settings_jobs(&mut self, delta: i64) {
        let now = settings::jobs(&self.make_conf).unwrap_or(1) as i64;
        let cpus = self.globals.as_ref().map_or(64, |g| g.cpus) as i64;
        let new = (now + delta).clamp(1, cpus.max(1)) as u64;
        if new as i64 != now {
            self.checkpoint();
            self.make_conf = settings::set_jobs(&self.make_conf, new);
            self.tidy_make_conf();
        }
    }

    fn settings_reset(&mut self) {
        match self.current_section() {
            Section::Profile => {
                if self.profile_new.is_some() {
                    self.checkpoint();
                    self.profile_new = None;
                }
            }
            Section::Var(v) => {
                let Some(g) = &self.globals else { return };
                let var = g.variables[v].clone();
                self.checkpoint();
                self.make_conf = var.reset(&self.make_conf);
                self.tidy_make_conf();
                self.message = format!("{} back to the profile's value", var.name);
            }
            Section::Jobs => {}
        }
    }

    fn key_settings(&mut self, key: KeyEvent) {
        let view = &mut self.settings_view;
        if view.typing {
            match key.code {
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    view.filter.push(c)
                }
                KeyCode::Backspace => {
                    view.filter.pop();
                }
                KeyCode::Esc => {
                    view.filter.clear();
                    view.typing = false;
                }
                KeyCode::Enter | KeyCode::Down | KeyCode::Tab => view.typing = false,
                _ => {}
            }
            view.options.select(Some(0));
            return;
        }
        let sections = self.sections().len();
        let items = self.section_items().len();
        let view = &mut self.settings_view;
        let move_option = |view: &mut SettingsView, delta: i64| {
            let at = view.options.selected().unwrap_or(0) as i64;
            view.options.select(Some(
                (at + delta).clamp(0, items.saturating_sub(1) as i64) as usize
            ));
        };
        match key.code {
            KeyCode::Esc if !view.filter.is_empty() => view.filter.clear(),
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('G') => self.mode = Mode::Normal,
            KeyCode::Tab | KeyCode::Right | KeyCode::Char('l') if !view.in_options => {
                view.in_options = true;
                if view.options.selected().is_none() {
                    view.options.select(Some(0));
                }
            }
            KeyCode::Tab | KeyCode::Left | KeyCode::Char('h') => view.in_options = false,
            KeyCode::Up | KeyCode::Char('k') if !view.in_options => {
                view.section = view.section.saturating_sub(1);
                view.filter.clear();
                view.options.select(Some(0));
            }
            KeyCode::Down | KeyCode::Char('j') if !view.in_options => {
                view.section = (view.section + 1).min(sections - 1);
                view.filter.clear();
                view.options.select(Some(0));
            }
            KeyCode::Up | KeyCode::Char('k') => move_option(view, -1),
            KeyCode::Down | KeyCode::Char('j') => move_option(view, 1),
            KeyCode::PageUp => move_option(view, -10),
            KeyCode::PageDown => move_option(view, 10),
            KeyCode::Char('/') => {
                view.in_options = true;
                view.typing = true;
                view.filter.clear();
            }
            KeyCode::Char('+') | KeyCode::Char('=') => self.settings_jobs(1),
            KeyCode::Char('-') => self.settings_jobs(-1),
            KeyCode::Char(' ') | KeyCode::Enter => {
                if view.in_options {
                    self.settings_toggle();
                } else {
                    view.in_options = true;
                    view.options.select(Some(0));
                }
            }
            KeyCode::Char('r') => self.settings_reset(),
            KeyCode::Char('u') => self.undo(),
            KeyCode::Char('c') => {
                self.pending_sel = 0;
                self.mode = Mode::Pending;
            }
            KeyCode::Char('A') => self.open_apply(),
            _ => {}
        }
    }

    /// Asks glsa-check, on a thread, which advisories affect the system
    fn check_security(&mut self) {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(security::check());
        });
        // The last result at once, until the new one comes
        match security::load_cache() {
            Some((list, when)) => {
                self.advisories = Some(Ok(list));
                self.advisories_from = Some(when);
            }
            None => self.advisories = None,
        }
        self.advisories_rx = Some(rx);
    }

    /// A security check is running
    pub fn checking_security(&self) -> bool {
        self.advisories_rx.is_some()
    }

    /// How many advisories affect the system (0 while checking)
    pub fn affecting(&self) -> usize {
        match &self.advisories {
            Some(Ok(list)) => list.len(),
            _ => 0,
        }
    }

    pub fn run(&mut self, terminal: &mut DefaultTerminal) -> Result<()> {
        self.bridge.list();
        let mut dirty = true;
        let mut drawn = Instant::now();
        while !self.quit {
            dirty |= self.tick();
            // Elapsed-time counters move while something runs or loads
            let live = self.live();
            if live && drawn.elapsed() >= LIVE_REDRAW {
                dirty = true;
            }
            if dirty {
                // One update per frame, so terminals never show half a frame
                let _ = queue!(std::io::stdout(), BeginSynchronizedUpdate);
                let drawn_ok = terminal.draw(|f| ui::draw(f, self));
                // Escape sequences for the terminal itself (clipboard)
                if let Some(osc) = self.osc.take() {
                    use std::io::Write as _;
                    let _ = std::io::stdout().write_all(osc.as_bytes());
                }
                let _ = execute!(std::io::stdout(), EndSynchronizedUpdate);
                drawn_ok?;
                drawn = Instant::now();
                dirty = false;
            }
            // Wait for input; wake up for workers' results and output often
            // enough that they show at once
            let wait = if self.busy() { BUSY_POLL } else { IDLE_POLL };
            if event::poll(wait)? {
                // Handle every queued event before drawing again
                loop {
                    match event::read()? {
                        Event::Key(key) if key.kind == KeyEventKind::Press => {
                            self.on_key(key)?;
                            dirty = true;
                        }
                        Event::Mouse(mouse) => {
                            // Plain moves change nothing
                            if !matches!(mouse.kind, MouseEventKind::Moved) {
                                self.on_mouse(mouse);
                                dirty = true;
                            }
                        }
                        Event::Paste(text) => {
                            self.on_paste(&text);
                            dirty = true;
                        }
                        Event::Resize(..) | Event::FocusGained => dirty = true,
                        _ => {}
                    }
                    if self.quit || !event::poll(Duration::ZERO)? {
                        break;
                    }
                }
            }
        }
        if let Mode::Running(runner) = &mut self.mode {
            runner.kill();
        }
        if let Some(runner) = &mut self.background {
            runner.kill();
        }
        Ok(())
    }

    /// Something shows a counting clock (not for screen readers: a
    /// changing screen makes them read it again and again)
    fn live(&self) -> bool {
        if self.screen_reader {
            return false;
        }
        if self
            .background
            .as_ref()
            .is_some_and(|r| r.finished.is_none())
        {
            return true;
        }
        match &self.mode {
            Mode::Running(runner) => runner.finished.is_none(),
            Mode::Preview(view) => view.rx.is_some(),
            _ => false,
        }
    }

    /// A worker may answer soon: poll for it often
    fn busy(&self) -> bool {
        self.live()
            || self.loading
            || self.refreshing
            || !self.in_flight.is_empty()
            || self.advisories_rx.is_some()
            || self.selected_at.elapsed() < INFO_DELAY * 2
            || self.bridge.waiting()
    }

    pub fn current_cp(&self) -> Option<&str> {
        self.filtered
            .get(self.selected)
            .map(|&i| self.packages[i].cp.as_str())
    }

    fn set_packages(&mut self, packages: Vec<PkgEntry>) {
        self.haystack = packages
            .iter()
            .map(|p| format!("{} {}", p.cp, p.desc).to_lowercase())
            .collect();
        self.packages = packages;
    }

    fn cp_at(&self, index: usize) -> Option<&str> {
        self.filtered
            .get(index)
            .map(|&i| self.packages[i].cp.as_str())
    }

    fn is_installed(&self, cp: &str) -> bool {
        self.packages
            .binary_search_by(|p| p.cp.as_str().cmp(cp))
            .is_ok_and(|i| self.packages[i].installed)
    }

    fn request(&mut self, cp: &str) -> bool {
        if self.cache.contains_key(cp)
            || self.failed.contains_key(cp)
            || self.in_flight.contains(cp)
        {
            return false;
        }
        self.bridge.info(cp);
        self.in_flight.insert(cp.to_owned());
        true
    }

    /// Takes in the workers' results; true when the screen needs drawing
    fn tick(&mut self) -> bool {
        let mut changed = false;
        match &mut self.mode {
            Mode::Preview(view) => {
                if let Some(preview) = view.rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
                    view.preview = Some(preview);
                    view.rx = None;
                    changed = true;
                }
            }
            Mode::Running(runner) => {
                let was_running = runner.finished.is_none();
                changed |= runner.poll();
                if was_running {
                    if let Some((ok, took)) = runner.finished {
                        let tail = runner.tail(12);
                        self.script_ended(ok, took, &tail);
                    }
                }
            }
            _ => {}
        }
        if let Some(runner) = &mut self.background {
            let was_running = runner.finished.is_none();
            changed |= runner.poll();
            if was_running {
                if let Some((ok, took)) = runner.finished {
                    let tail = runner.tail(12);
                    self.script_ended(ok, took, &tail);
                    let key = self.keys.key(Ctx::Global, "show-run");
                    self.message = if ok {
                        format!("emerge finished: {key} shows it")
                    } else {
                        format!("emerge stopped with an error: {key} shows it")
                    };
                }
            }
        }
        if let Some(result) = self
            .advisories_rx
            .as_ref()
            .and_then(|rx| rx.try_recv().ok())
        {
            changed = true;
            self.advisories_rx = None;
            match result {
                Ok(list) => {
                    security::save_cache(&list, &timestamp());
                    self.advisories = Some(Ok(list));
                    self.advisories_from = None;
                }
                // Offline or no glsa-check: the last result stays, marked
                Err(e) if self.advisories_from.is_some() => {
                    self.message = format!("Security check failed ({e}); showing the last one");
                }
                Err(e) => self.advisories = Some(Err(e)),
            }
            self.sec_sel = self.sec_sel.min(self.affecting().saturating_sub(1));
        }
        while let Ok(response) = self.bridge.responses.try_recv() {
            changed = true;
            match response {
                Response::List {
                    arch,
                    packages,
                    repos,
                } => {
                    let keep = self.current_cp().map(str::to_owned);
                    self.arch = arch;
                    self.repos = repos;
                    self.news = news::load(&self.repos);
                    let cache = ListCache {
                        arch: self.arch.clone(),
                        packages,
                        repos: self.repos.clone(),
                    };
                    save_cache(&cache);
                    self.set_packages(cache.packages);
                    self.loading = false;
                    self.refreshing = false;
                    self.refilter(keep);
                }
                Response::Globals(globals) => {
                    if self.profile_new.as_deref() == Some(globals.current_profile.as_str()) {
                        self.profile_new = None;
                    }
                    self.globals = Some(globals);
                }
                Response::Repos(info) => self.repo_info = Some(info),
                Response::Ebuild(text) => {
                    if let Mode::Ebuild(view) = &mut self.mode {
                        if view.cpv == text.cpv {
                            // Something else of it installed: the changes are what to read
                            view.diff =
                                !text.installed_cpv.is_empty() && text.installed_cpv != text.cpv;
                            view.answer = Some(Ok(text));
                        }
                    }
                }
                Response::Error { request, message }
                    if request.starts_with("ebuild ") && matches!(self.mode, Mode::Ebuild(_)) =>
                {
                    if let Mode::Ebuild(view) = &mut self.mode {
                        view.answer = Some(Err(message));
                    }
                }
                Response::Why(answer) => {
                    if let Mode::Why(view) = &mut self.mode {
                        if view.cp == answer.cp {
                            view.answer = Some(Ok(answer));
                        }
                    }
                }
                Response::Info(info) => {
                    self.in_flight.remove(&info.cp);
                    self.cache.insert(info.cp.clone(), info);
                }
                Response::Error { request, message }
                    if request.starts_with("why ") && matches!(self.mode, Mode::Why(_)) =>
                {
                    if let Mode::Why(view) = &mut self.mode {
                        view.answer = Some(Err(message));
                    }
                }
                Response::Error { request, message } => match request.strip_prefix("info ") {
                    Some(cp) => {
                        self.in_flight.remove(cp);
                        self.failed.insert(cp.to_owned(), message);
                    }
                    None => {
                        self.loading = false;
                        self.refreshing = false;
                        self.message = message;
                    }
                },
            }
        }
        if self.selected_at.elapsed() < INFO_DELAY {
            return changed;
        }
        if let Some(cp) = self.current_cp().map(str::to_owned) {
            if self.request(&cp) {
                // Shows "loading"
                return true;
            }
        }
        // Idle: load the neighbours, so moving one row shows them at once
        if self.in_flight.is_empty() {
            for index in [self.selected + 1, self.selected.wrapping_sub(1)] {
                if let Some(cp) = self.cp_at(index).map(str::to_owned) {
                    if self.request(&cp) {
                        break;
                    }
                }
            }
        }
        changed
    }

    fn in_scope(&self, p: &PkgEntry) -> bool {
        match self.scope {
            Scope::All => true,
            Scope::Installed => p.installed,
            Scope::World => self.world.contains(&p.cp),
            Scope::Changed => {
                self.queue.contains(&p.cp)
                    || self.remove.contains(&p.cp)
                    || self.pending.use_flags.contains_key(&p.cp)
                    || self.pending.keywords.contains(&p.cp)
                    || self.pending.licenses.contains_key(&p.cp)
                    || self.saved.use_flags.contains_key(&p.cp)
                    || self.saved.keywords.contains(&p.cp)
                    || self.pending.env.contains_key(&p.cp)
            }
            Scope::Overlay => !p.repos.is_empty(),
        }
    }

    /// The next scope: all, installed, world, changed
    fn cycle_scope(&mut self) {
        self.scope = match self.scope {
            Scope::All => Scope::Installed,
            Scope::Installed => Scope::World,
            Scope::World => Scope::Changed,
            Scope::Changed => Scope::Overlay,
            Scope::Overlay => Scope::All,
        };
        let keep = self.current_cp().map(str::to_owned);
        self.refilter(keep);
        self.message = format!("Showing {} packages", self.scope.label());
    }

    fn refilter(&mut self, keep: Option<String>) {
        let filter = Filter::parse(&self.query);
        let mut scored: Vec<(u8, usize)> = self
            .packages
            .iter()
            .enumerate()
            .filter(|(_, p)| self.in_scope(p))
            .filter(|(i, p)| filter.keeps(p, &self.haystack[*i]))
            .filter_map(|(i, p)| score(&p.cp, &self.haystack[i], &filter.words).map(|s| (s, i)))
            .collect();
        // Stable: equal scores stay in alphabetical order
        scored.sort_by_key(|&(s, _)| s);
        self.filtered = scored.into_iter().map(|(_, i)| i).collect();
        self.selected = keep
            .and_then(|cp| {
                self.filtered
                    .iter()
                    .position(|&i| self.packages[i].cp == cp)
            })
            .unwrap_or(0);
        self.selection_changed();
    }

    fn selection_changed(&mut self) {
        self.selected_at = Instant::now();
        self.flags.select(Some(0));
        self.versions.select(Some(0));
        if self.focus == Focus::Versions {
            self.focus = Focus::List;
        }
    }

    /// The package's versions, newest first, as the table shows them
    fn newest_first(info: &PkgInfo) -> Vec<&str> {
        info.versions
            .iter()
            .rev()
            .map(|v| v.version.as_str())
            .collect()
    }

    /// What emberge does to a version of `cp`
    pub fn version_mark(&self, cp: &str, info: &PkgInfo, version: &str) -> VersionMark {
        let order = Self::newest_first(info);
        let any = |set: &BTreeSet<String>| set.iter().any(|a| covers(a, cp, version, &order));
        let (masked, was_masked) = (any(&self.pending.mask), any(&self.saved.mask));
        let (unmasked, was_unmasked) = (any(&self.pending.unmask), any(&self.saved.unmask));
        match (masked, was_masked, unmasked, was_unmasked) {
            (true, false, _, _) => VersionMark::MaskStaged,
            (_, _, true, false) => VersionMark::UnmaskStaged,
            (false, true, _, _) | (_, _, false, true) => VersionMark::ResetStaged,
            (true, true, _, _) => VersionMark::Masked,
            (_, _, true, true) => VersionMark::Unmasked,
            _ => VersionMark::None,
        }
    }

    /// m: masks the highlighted version, or unmasks it if the repository
    /// masks it; on one emberge masks or unmasks, undoes that.
    /// M (`and_newer`): masks it and every newer version.
    fn toggle_version_mask(&mut self, and_newer: bool) {
        let Some(cp) = self.current_cp().map(str::to_owned) else {
            return;
        };
        let Some(info) = self.cache.get(&cp) else {
            return;
        };
        let order: Vec<String> = Self::newest_first(info)
            .iter()
            .map(|s| s.to_string())
            .collect();
        let Some(at) = self.versions.selected().filter(|&i| i < order.len()) else {
            return;
        };
        let version = order[at].clone();
        let masked_by_repo = info
            .versions
            .iter()
            .rev()
            .nth(at)
            .is_some_and(|v| v.masks.iter().any(|m| m == "package.mask"));
        let exact = format!("={cp}-{version}");
        let newer = format!(">={cp}-{version}");
        self.checkpoint();
        if and_newer {
            if self.pending.mask.remove(&newer) {
                self.message = format!("{cp}: versions from {version} up no longer masked");
            } else {
                self.pending.mask.insert(newer);
                self.message = format!(
                    "{cp}: {version} and newer masked, so emerge stays below {version} (A previews it)"
                );
            }
            return;
        }
        if self.pending.mask.remove(&exact) {
            self.message = format!("{cp}-{version} no longer masked");
        } else if self.pending.unmask.remove(&exact) {
            self.message = format!("{cp}-{version}: back to masked, as the repository has it");
        } else if masked_by_repo
            && !self.saved.mask.iter().any(|a| {
                covers(
                    a,
                    &cp,
                    &version,
                    &order.iter().map(String::as_str).collect::<Vec<_>>(),
                )
            })
        {
            self.pending.unmask.insert(exact);
            self.message = format!(
                "{cp}-{version} unmasked: it is masked for a reason, read why in the repository's package.mask"
            );
        } else {
            self.pending.mask.insert(exact);
            self.message = format!("{cp}-{version} masked: emerge will not install it");
        }
    }

    /// L: accepts the licenses the package's versions need, or stops accepting them
    fn toggle_licenses(&mut self, cp: &str) {
        if self.pending.licenses.contains_key(cp) {
            self.checkpoint();
            self.pending.licenses.remove(cp);
            self.message = format!("{cp}: its licenses are no longer accepted by emberge");
            return;
        }
        let Some(info) = self.cache.get(cp) else {
            return;
        };
        let needed: BTreeSet<String> = info
            .versions
            .iter()
            .flat_map(|v| missing_licenses(&v.masks))
            .collect();
        if needed.is_empty() {
            self.message = format!("{cp}: every version's license is already accepted");
            return;
        }
        self.checkpoint();
        let list = needed.iter().cloned().collect::<Vec<_>>().join(" ");
        self.pending.licenses.insert(cp.to_owned(), needed);
        self.message = format!("{cp}: accepting the {list} license (read it before installing)");
    }

    fn move_by(&mut self, delta: isize) {
        if self.filtered.is_empty() {
            return;
        }
        let last = self.filtered.len() as isize - 1;
        let new = (self.selected as isize + delta).clamp(0, last) as usize;
        if new != self.selected {
            self.selected = new;
            self.selection_changed();
        }
    }

    // ----- USE flags and binaries -----

    pub fn flag_state(&self, cp: &str, flag: &Flag) -> (bool, Mark) {
        let get = |o: &Overrides| o.use_flags.get(cp).and_then(|m| m.get(&flag.name)).copied();
        match (get(&self.pending), get(&self.saved)) {
            (Some(p), Some(s)) if p == s => (p, Mark::Saved),
            (Some(p), _) => (p, Mark::Staged),
            (None, Some(_)) => (flag.enabled, Mark::Removed),
            (None, None) => (flag.enabled, Mark::None),
        }
    }

    /// The flags that would be on, with the staged changes (and `flip` switched)
    pub fn flags_on(&self, cp: &str, info: &PkgInfo, flip: Option<&str>) -> BTreeSet<String> {
        info.flags
            .iter()
            .filter(|f| self.flag_state(cp, f).0 != (flip == Some(f.name.as_str())))
            .map(|f| f.name.clone())
            .collect()
    }

    fn set_flag(&mut self, cp: &str, flag: &Flag, value: bool) {
        let has_saved = self
            .saved
            .use_flags
            .get(cp)
            .is_some_and(|m| m.contains_key(&flag.name));
        let entry = self.pending.use_flags.entry(cp.to_owned()).or_default();
        // Back to what Portage does anyway: no line needed
        if !has_saved && value == flag.enabled {
            entry.remove(&flag.name);
        } else {
            entry.insert(flag.name.clone(), value);
        }
        if entry.is_empty() {
            self.pending.use_flags.remove(cp);
        }
    }

    fn selected_flag(&self) -> Option<(String, Flag)> {
        let cp = self.current_cp()?;
        let flag = self.cache.get(cp)?.flags.get(self.flags.selected()?)?;
        Some((cp.to_owned(), flag.clone()))
    }

    fn toggle_flag(&mut self) {
        let Some((cp, flag)) = self.selected_flag() else {
            return;
        };
        if flag.locked() {
            self.message = format!(
                "{} is {} by the profile; package.use cannot change it",
                flag.name,
                if flag.origin.contains("forced") {
                    "forced on"
                } else {
                    "masked"
                }
            );
            return;
        }
        self.checkpoint();
        let (now, _) = self.flag_state(&cp, &flag);
        self.set_flag(&cp, &flag, !now);
        if let Some(info) = self.cache.get(&cp) {
            self.message = match bin_status(info, &self.flags_on(&cp, info, None)) {
                BinStatus::Prebuilt => {
                    format!("{} {}: prebuilt", flag.name, if now { "off" } else { "on" })
                }
                BinStatus::Compiles(_) | BinStatus::NoBuild => {
                    format!(
                        "{} {}: {cp} will compile",
                        flag.name,
                        if now { "off" } else { "on" }
                    )
                }
                BinStatus::Upstream => format!(
                    "{} {}: an upstream binary, nothing compiles",
                    flag.name,
                    if now { "off" } else { "on" }
                ),
                BinStatus::Unused => String::new(),
            };
        }
    }

    fn drop_flag_override(&mut self) {
        let Some((cp, flag)) = self.selected_flag() else {
            return;
        };
        if !self
            .pending
            .use_flags
            .get(&cp)
            .is_some_and(|m| m.contains_key(&flag.name))
        {
            return;
        }
        self.checkpoint();
        if let Some(entry) = self.pending.use_flags.get_mut(&cp) {
            entry.remove(&flag.name);
            if entry.is_empty() {
                self.pending.use_flags.remove(&cp);
            }
        }
    }

    /// Sets the package's flags to the nearest binary build's
    fn match_binary(&mut self) {
        let Some(cp) = self.current_cp().map(str::to_owned) else {
            return;
        };
        let Some(info) = self.cache.get(&cp).cloned() else {
            return;
        };
        let on = self.flags_on(&cp, &info, None);
        let nearest = info.binaries.iter().min_by_key(|build| {
            let build: BTreeSet<&String> = build.iter().collect();
            on.iter().filter(|f| !build.contains(f)).count()
                + build.iter().filter(|f| !on.contains(**f)).count()
        });
        let Some(build) = nearest else {
            self.message = match &info.bin_alternative {
                Some(alt) => format!("No binary of {cp}; {alt} is a prebuilt alternative"),
                None => format!("The binhost has no build of {cp}"),
            };
            return;
        };
        let build: BTreeSet<&String> = build.iter().collect();
        let changes: Vec<(Flag, bool)> = info
            .flags
            .iter()
            .filter(|f| !f.locked())
            .map(|f| (f.clone(), build.contains(&f.name)))
            .filter(|(f, want)| on.contains(&f.name) != *want)
            .collect();
        if changes.is_empty() {
            self.message = "Already matches a binary build".into();
            return;
        }
        self.checkpoint();
        for (flag, want) in &changes {
            self.set_flag(&cp, flag, *want);
        }
        let list = |want: bool| -> String {
            changes
                .iter()
                .filter(|(_, w)| *w == want)
                .map(|(f, _)| f.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let (off, on) = (list(false), list(true));
        let mut parts = Vec::new();
        if !off.is_empty() {
            parts.push(format!("turned off {off}"));
        }
        if !on.is_empty() {
            parts.push(format!("turned on {on}"));
        }
        self.message = format!("Matches the binary now: {} (u undoes)", parts.join("; "));
    }

    // ----- pending changes and undo -----

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            pending: self.pending.clone(),
            queue: self.queue.clone(),
            remove: self.remove.clone(),
            update_world: self.update_world,
            depclean: self.depclean,
            make_conf: self.make_conf.clone(),
            profile_new: self.profile_new.clone(),
            repo_enable: self.repo_enable.clone(),
            repo_disable: self.repo_disable.clone(),
        }
    }

    fn restore(&mut self, s: Snapshot) {
        self.pending = s.pending;
        self.queue = s.queue;
        self.remove = s.remove;
        self.update_world = s.update_world;
        self.depclean = s.depclean;
        self.make_conf = s.make_conf;
        self.profile_new = s.profile_new;
        self.repo_enable = s.repo_enable;
        self.repo_disable = s.repo_disable;
    }

    fn checkpoint(&mut self) {
        self.history.push(self.snapshot());
        if self.history.len() > UNDO_LIMIT {
            self.history.remove(0);
        }
        // A new change: what was undone cannot be redone any more
        self.future.clear();
    }

    fn undo(&mut self) {
        match self.history.pop() {
            Some(s) => {
                self.future.push(self.snapshot());
                self.restore(s);
                let redo = self.keys.key(Ctx::Global, "redo");
                self.message = format!("Undone ({redo} redoes it)");
            }
            None => self.message = "Nothing to undo".into(),
        }
    }

    fn redo(&mut self) {
        match self.future.pop() {
            Some(s) => {
                self.history.push(self.snapshot());
                self.restore(s);
                self.message = "Redone".into();
            }
            None => self.message = "Nothing to redo".into(),
        }
    }

    pub fn pending_items(&self) -> Vec<PendingItem> {
        let mut items = Vec::new();
        items.extend(
            self.repo_enable
                .iter()
                .cloned()
                .map(PendingItem::RepoEnable),
        );
        items.extend(
            self.repo_disable
                .iter()
                .cloned()
                .map(PendingItem::RepoDisable),
        );
        items.extend(
            self.pending
                .mask
                .symmetric_difference(&self.saved.mask)
                .cloned()
                .map(PendingItem::Mask),
        );
        items.extend(
            self.pending
                .unmask
                .symmetric_difference(&self.saved.unmask)
                .cloned()
                .map(PendingItem::Unmask),
        );
        let lic: BTreeSet<&String> = self
            .pending
            .licenses
            .keys()
            .chain(self.saved.licenses.keys())
            .collect();
        items.extend(
            lic.into_iter()
                .filter(|cp| self.pending.licenses.get(*cp) != self.saved.licenses.get(*cp))
                .cloned()
                .map(PendingItem::License),
        );
        let env: BTreeSet<&String> = self
            .pending
            .env
            .keys()
            .chain(self.saved.env.keys())
            .collect();
        items.extend(
            env.into_iter()
                .filter(|cp| {
                    let empty = BTreeSet::new();
                    self.pending.env.get(*cp).unwrap_or(&empty)
                        != self.saved.env.get(*cp).unwrap_or(&empty)
                })
                .cloned()
                .map(PendingItem::Env),
        );
        if let Some(p) = &self.profile_new {
            items.push(PendingItem::Profile(p.clone()));
        }
        items.extend(
            MANAGED
                .iter()
                .filter(|v| {
                    settings::tokens(&self.make_conf, v)
                        != settings::tokens(&self.make_conf_saved, v)
                })
                .map(|v| PendingItem::Setting(v.to_string())),
        );
        if self.update_world {
            items.push(PendingItem::UpdateWorld);
        }
        if self.depclean {
            items.push(PendingItem::Depclean);
        }
        items.extend(self.queue.iter().cloned().map(PendingItem::Install));
        items.extend(self.remove.iter().cloned().map(PendingItem::Remove));
        let cps: BTreeSet<&String> = self
            .pending
            .use_flags
            .keys()
            .chain(self.saved.use_flags.keys())
            .collect();
        items.extend(
            cps.into_iter()
                .filter(|cp| self.pending.use_flags.get(*cp) != self.saved.use_flags.get(*cp))
                .cloned()
                .map(PendingItem::Use),
        );
        items.extend(
            self.pending
                .keywords
                .symmetric_difference(&self.saved.keywords)
                .cloned()
                .map(PendingItem::Keyword),
        );
        items
    }

    fn drop_pending(&mut self, item: &PendingItem) {
        self.checkpoint();
        match item {
            PendingItem::Profile(_) => self.profile_new = None,
            PendingItem::Setting(var) => {
                let saved = settings::tokens(&self.make_conf_saved, var).map(|t| t.join(" "));
                self.make_conf = settings::set(&self.make_conf, var, saved.as_deref());
                self.tidy_make_conf();
            }
            PendingItem::UpdateWorld => self.update_world = false,
            PendingItem::Depclean => self.depclean = false,
            PendingItem::Install(cp) => {
                self.queue.remove(cp);
            }
            PendingItem::Remove(cp) => {
                self.remove.remove(cp);
            }
            PendingItem::Use(cp) => match self.saved.use_flags.get(cp) {
                Some(flags) => {
                    self.pending.use_flags.insert(cp.clone(), flags.clone());
                }
                None => {
                    self.pending.use_flags.remove(cp);
                }
            },
            PendingItem::Keyword(cp) => {
                if self.saved.keywords.contains(cp) {
                    self.pending.keywords.insert(cp.clone());
                } else {
                    self.pending.keywords.remove(cp);
                }
            }
            PendingItem::RepoEnable(name) => {
                self.repo_enable.remove(name);
            }
            PendingItem::RepoDisable(name) => {
                self.repo_disable.remove(name);
            }
            PendingItem::Mask(atom) => {
                if self.saved.mask.contains(atom) {
                    self.pending.mask.insert(atom.clone());
                } else {
                    self.pending.mask.remove(atom);
                }
            }
            PendingItem::Unmask(atom) => {
                if self.saved.unmask.contains(atom) {
                    self.pending.unmask.insert(atom.clone());
                } else {
                    self.pending.unmask.remove(atom);
                }
            }
            PendingItem::License(cp) => match self.saved.licenses.get(cp) {
                Some(l) => {
                    self.pending.licenses.insert(cp.clone(), l.clone());
                }
                None => {
                    self.pending.licenses.remove(cp);
                }
            },
            PendingItem::Env(cp) => match self.saved.env.get(cp) {
                Some(e) => {
                    self.pending.env.insert(cp.clone(), e.clone());
                }
                None => {
                    self.pending.env.remove(cp);
                }
            },
        }
    }

    pub fn use_changes(&self) -> usize {
        self.pending_items()
            .iter()
            .filter(|i| matches!(i, PendingItem::Use(_)))
            .count()
    }

    pub fn keyword_changes(&self) -> usize {
        self.pending
            .keywords
            .symmetric_difference(&self.saved.keywords)
            .count()
    }

    fn has_changes(&self) -> bool {
        self.pending != self.saved
            || !self.queue.is_empty()
            || !self.remove.is_empty()
            || self.update_world
            || self.depclean
            || self.make_conf != self.make_conf_saved
            || self.profile_new.is_some()
            || !self.repo_enable.is_empty()
            || !self.repo_disable.is_empty()
    }

    fn build_plan(&self) -> Plan {
        // Installed packages whose flags, masks or licenses change: emerging
        // them again rebuilds, upgrades or downgrades them to match
        let rebuild: BTreeSet<String> = self
            .pending_items()
            .into_iter()
            .filter_map(|i| match i {
                PendingItem::Use(cp) | PendingItem::License(cp) => Some(cp),
                PendingItem::Mask(atom) | PendingItem::Unmask(atom) => Some(stage::atom_cp(&atom)),
                _ => None,
            })
            .filter(|cp| !self.queue.contains(cp) && self.is_installed(cp))
            .collect();
        let rebuild = rebuild.into_iter().collect();
        Plan {
            files: self.pending.files(&self.saved, &self.arch),
            install: self.queue.iter().cloned().collect(),
            rebuild,
            remove: self.remove.iter().cloned().collect(),
            update_world: self.update_world
                || self.profile_new.is_some()
                || settings::needs_update(&self.make_conf_saved, &self.make_conf),
            depclean: self.depclean,
            make_conf_old: self.make_conf_saved.clone(),
            make_conf_new: self.make_conf.clone(),
            profile: self.profile_new.clone(),
            repo_enable: self.repo_enable.iter().cloned().collect(),
            repo_disable: self.repo_disable.iter().cloned().collect(),
            legacy: stage::legacy_present()
                .into_iter()
                .map(String::from)
                .collect(),
        }
    }

    /// Shows the preview, worked out on a thread by emerge --pretend
    fn open_apply(&mut self) {
        if self.background.is_some() {
            let key = self.keys.key(Ctx::Global, "show-run");
            self.message = format!("emerge is still in its pane ({key}): finish that first");
            return;
        }
        if !self.has_changes() {
            self.message =
                "Nothing to apply: queue packages with +, switch flags with Space".into();
            return;
        }
        let plan = self.build_plan();
        let (tx, rx) = mpsc::channel();
        let for_thread = plan.clone();
        thread::spawn(move || {
            let _ = tx.send(preflight::run(&for_thread));
        });
        self.mode = Mode::Preview(Box::new(PreviewView {
            unread_news: self.unread_news(),
            plan,
            preview: None,
            rx: Some(rx),
            tab: 0,
            next_review: 0,
            started: Instant::now(),
            scroll: 0,
        }));
    }

    /// Starts the apply script in a pane
    fn start_run(&mut self) {
        let Mode::Preview(view) = &self.mode else {
            return;
        };
        let removable = view
            .preview
            .as_ref()
            .map(|p| p.removable.clone())
            .unwrap_or_default();
        let cleanup = view.preview.as_ref().is_some_and(|p| !p.cleanup.is_empty());
        self.applying_globals = view.plan.globals_rebuild();
        if !view.has_work() {
            self.close_preview();
            self.message = "Nothing to do".into();
            return;
        }
        match stage::script(&view.plan, &removable, cleanup, false) {
            Ok(script) => self.start_script(&script),
            Err(e) => {
                self.mode = Mode::Normal;
                self.message = format!("Could not apply: {e:#}");
            }
        }
    }

    /// Runs a script as root in the pane
    fn start_script(&mut self, script: &str) {
        if self.background.is_some() {
            let key = self.keys.key(Ctx::Global, "show-run");
            self.message = format!("emerge is still in its pane ({key}): finish that first");
            return;
        }
        self.build_times = History::load().ok();
        self.log_entry("ran as root", script);
        let started = stage::privilege_prefix().and_then(|prefix| {
            let (cols, rows) = ratatui::crossterm::terminal::size().unwrap_or((120, 40));
            Runner::start(
                script,
                prefix,
                rows.saturating_sub(7).max(5),
                cols.saturating_sub(2).max(20),
            )
        });
        match started {
            Ok(runner) => self.mode = Mode::Running(Box::new(runner)),
            Err(e) => {
                self.mode = Mode::Normal;
                self.message = format!("Could not apply: {e:#}");
            }
        }
    }

    /// Leaves the preview. A system update found to have nothing to do, and
    /// removals of packages that are all still needed, are dropped
    fn close_preview(&mut self) {
        if let Mode::Preview(view) = &self.mode {
            if let Some(p) = &view.preview {
                if view.plan.update_world && p.ok && p.entries.is_empty() {
                    self.update_world = false;
                }
                if view.plan.depclean && p.cleanup.is_empty() {
                    self.depclean = false;
                }
                for (pkg, _) in &p.kept {
                    self.remove.retain(|cp| !pkg.starts_with(&format!("{cp}-")));
                }
            }
        }
        self.mode = Mode::Normal;
    }

    /// Back from the pane: reload what changed on the system
    /// Stages the changes emerge asked for, then asks it again
    fn accept_suggestions(&mut self, suggestions: &[preflight::Suggestion]) {
        use preflight::Suggestion;
        self.checkpoint();
        for s in suggestions {
            match s {
                Suggestion::Use(atom, flags) => {
                    let cp = stage::atom_cp(atom);
                    let entry = self.pending.use_flags.entry(cp).or_default();
                    for flag in flags {
                        match flag.strip_prefix('-') {
                            Some(name) => entry.insert(name.to_owned(), false),
                            None => entry.insert(flag.to_owned(), true),
                        };
                    }
                }
                Suggestion::Keyword(atom) => {
                    self.pending.keywords.insert(stage::atom_cp(atom));
                }
                Suggestion::License(atom, licenses) => {
                    self.pending
                        .licenses
                        .entry(stage::atom_cp(atom))
                        .or_default()
                        .extend(licenses.iter().cloned());
                }
                Suggestion::Unmask(atom) => {
                    self.pending.mask.remove(atom);
                    self.pending.unmask.insert(atom.clone());
                }
            }
        }
        self.mode = Mode::Normal;
        self.open_apply();
        let undo = self.keys.key(Ctx::Global, "undo");
        self.message = format!(
            "Staged {} change(s) emerge asked for; checking again ({undo} takes them back)",
            suggestions.len()
        );
    }

    /// The root script stopped: log it, and tell the user who may be away
    fn script_ended(&mut self, ok: bool, took: Duration, tail: &str) {
        let secs = took.as_secs();
        let how_long = format!("{}m {:02}s", secs / 60, secs % 60);
        if ok {
            self.log_entry(&format!("finished in {how_long}"), "");
        } else {
            self.log_entry(&format!("stopped with an error after {how_long}"), tail);
        }
        if self.notify {
            // The bell marks the terminal tab; notify-send reaches the desktop
            use std::io::Write as _;
            let _ = std::io::stdout().write_all(b"\x07");
            let _ = std::io::stdout().flush();
            let (title, body) = if ok {
                ("emberge: done", format!("Finished in {how_long}"))
            } else {
                (
                    "emberge: stopped",
                    format!("Stopped with an error after {how_long}"),
                )
            };
            let _ = std::process::Command::new("notify-send")
                .args(["--app-name=emberge", title, &body])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
        }
    }

    fn finish_run(&mut self) -> Result<()> {
        let success = match &self.mode {
            Mode::Running(runner) => runner.finished.is_some_and(|(ok, _)| ok),
            _ => return Ok(()),
        };
        self.mode = Mode::Normal;
        // pending stays: once written it equals what is saved
        self.saved = Overrides::load();
        if success {
            self.queue.clear();
            self.remove.clear();
            self.repo_enable.clear();
            self.repo_disable.clear();
            self.update_world = false;
            self.depclean = false;
            self.history.clear();
        }
        // make.conf and the profile as they are now
        self.make_conf_saved = std::fs::read_to_string(settings::MAKE_CONF).unwrap_or_default();
        if success || self.make_conf == self.make_conf_saved {
            self.make_conf = self.make_conf_saved.clone();
        }
        if self.applying_globals {
            self.globals = None;
            self.globals_asked = false;
            if !success {
                // The settings may be written while the update stopped: it is still owed
                self.update_world = true;
            }
        }
        self.applying_globals = false;
        // The overlays may have changed (or been synced)
        self.repo_info = None;
        self.repo_asked = false;
        self.news = news::load(&self.repos);
        self.news_sel = self.news_sel.min(self.news.len().saturating_sub(1));
        self.check_security();
        // Portage caches what is installed, so start a fresh helper
        self.bridge = Bridge::spawn()?;
        self.cache.clear();
        self.failed.clear();
        self.in_flight.clear();
        self.refreshing = true;
        self.bridge.list();
        self.message = if success {
            "Applied.".into()
        } else {
            "Not finished: the changes that were not applied are still pending (c lists them)"
                .into()
        };
        Ok(())
    }

    /// `only`: this flag on and the rest of its group off; otherwise the
    /// whole group to the opposite of this flag's setting
    fn group_set(&mut self, only: bool) {
        let Some((cp, flag)) = self.selected_flag() else {
            return;
        };
        if flag.group.is_empty() {
            self.message =
                "o and * work on grouped flags, such as l10n_* or python_targets_*".into();
            return;
        }
        let Some(info) = self.cache.get(&cp).cloned() else {
            return;
        };
        let all = !self.flag_state(&cp, &flag).0;
        self.checkpoint();
        let mut changed = 0;
        for f in info
            .flags
            .iter()
            .filter(|f| f.group == flag.group && !f.locked())
        {
            let want = if only { f.name == flag.name } else { all };
            if self.flag_state(&cp, f).0 != want {
                self.set_flag(&cp, f, want);
                changed += 1;
            }
        }
        let group = flag.group.to_uppercase();
        self.message = if only {
            format!("Only {} in {group}: {changed} changed", flag.name)
        } else {
            format!(
                "All of {group} {}: {changed} changed",
                if all { "on" } else { "off" }
            )
        };
        if flag.group == "l10n" {
            self.message += ". Tip: L10N=\"en\" in make.conf does this for every package";
        }
    }

    // ----- keys -----

    fn on_mouse(&mut self, mouse: MouseEvent) {
        let (x, y) = (mouse.column, mouse.row);
        if let Mode::Running(runner) = &mut self.mode {
            match mouse.kind {
                MouseEventKind::ScrollUp => runner.scroll_by(3),
                MouseEventKind::ScrollDown => runner.scroll_by(-3),
                _ => {}
            }
            return;
        }
        if !matches!(self.mode, Mode::Normal) {
            return;
        }
        let in_list = contains(self.areas.list, x, y);
        let in_flags = contains(self.areas.flags, x, y);
        let flag_count = self
            .current_cp()
            .and_then(|cp| self.cache.get(cp))
            .map_or(0, |i| i.flags.len());
        match mouse.kind {
            MouseEventKind::ScrollUp if in_list => self.move_by(-3),
            MouseEventKind::ScrollDown if in_list => self.move_by(3),
            MouseEventKind::ScrollUp if in_flags => {
                let at = self.flags.selected().unwrap_or(0);
                self.flags.select(Some(at.saturating_sub(3)));
            }
            MouseEventKind::ScrollDown if in_flags => {
                let at = self.flags.selected().unwrap_or(0);
                self.flags
                    .select(Some((at + 3).min(flag_count.saturating_sub(1))));
            }
            MouseEventKind::Down(MouseButton::Left) if in_list => {
                // Row 0 is the border
                let row = y.saturating_sub(self.areas.list.y + 1) as usize;
                let index = self.offset + row;
                if y > self.areas.list.y && index < self.filtered.len() {
                    self.focus = Focus::List;
                    if index != self.selected {
                        self.selected = index;
                        self.selection_changed();
                    }
                }
            }
            MouseEventKind::Down(MouseButton::Left) if in_flags => {
                let row = y.saturating_sub(self.areas.flags.y + 1) as usize;
                let index = self.flags.offset() + row;
                if y > self.areas.flags.y && index < flag_count {
                    // A click on the highlighted flag switches it
                    if self.focus == Focus::Flags && self.flags.selected() == Some(index) {
                        self.toggle_flag();
                    } else {
                        self.focus = Focus::Flags;
                        self.flags.select(Some(index));
                    }
                }
            }
            _ => {}
        }
    }

    /// Pasted text goes into the input being typed in, never to commands:
    /// a paste of "Dq" must not depclean and quit
    fn on_paste(&mut self, text: &str) {
        if let Mode::Running(runner) = &mut self.mode {
            if runner.finished.is_none() {
                runner.send_paste(text);
            }
            return;
        }
        // One line, without control characters
        let line: String = text
            .lines()
            .next()
            .unwrap_or("")
            .chars()
            .filter(|c| !c.is_control())
            .collect();
        if matches!(self.mode, Mode::Overlays) && self.repo_typing {
            self.repo_filter.push_str(&line);
            self.repo_sel.select(Some(0));
        } else if matches!(self.mode, Mode::Settings) && self.settings_view.typing {
            self.settings_view.filter.push_str(&line);
            self.settings_view.options.select(Some(0));
        } else if matches!(self.mode, Mode::Normal) && self.focus == Focus::Search {
            self.query.push_str(&line);
            self.query_cursor = self.query.chars().count();
            self.refilter(None);
        } else {
            self.message = "Paste into the search (press / first)".into();
        }
    }

    fn on_key(&mut self, key: KeyEvent) -> Result<()> {
        // The pane gets every key while the script runs, Ctrl-C included,
        // but scrolling and zoom
        if let Mode::Running(runner) = &mut self.mode {
            let mapped = self.keys.translate(Ctx::Running, key);
            let ctrl_z = KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL);
            match mapped {
                Some(k) if k.code == KeyCode::PageUp => runner.scroll_by(10),
                Some(k) if k.code == KeyCode::PageDown => runner.scroll_by(-10),
                Some(k) if k == ctrl_z => self.zoomed = !self.zoomed,
                Some(k) if k == KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL) => {
                    self.jobs_view = !self.jobs_view
                }
                Some(k)
                    if k == KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL)
                        && runner.finished.is_none() =>
                {
                    self.message = if runner.toggle_stop_after() {
                        if runner.stop_after.is_some() {
                            "emerge stops once the packages building now are done".into()
                        } else {
                            "Stopping emerge now: nothing was being built".into()
                        }
                    } else {
                        "emerge goes on to the end".into()
                    };
                }
                Some(k)
                    if matches!(k.code, KeyCode::Char('r') | KeyCode::Char('s'))
                        && runner.finished.is_some_and(|(ok, _)| !ok) =>
                {
                    let skip = k.code == KeyCode::Char('s');
                    self.finish_run()?;
                    self.start_script(if skip {
                        "emerge --resume --skipfirst --verbose"
                    } else {
                        "emerge --resume --verbose"
                    });
                }
                Some(k)
                    if k == KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL)
                        && runner.finished.is_none() =>
                {
                    if let Mode::Running(r) = std::mem::replace(&mut self.mode, Mode::Normal) {
                        self.background = Some(r);
                    }
                    let key = self.keys.key(Ctx::Global, "show-run");
                    self.message = format!("emerge goes on in the background: {key} shows it");
                }
                Some(k) if k.code == KeyCode::Enter && runner.finished.is_some() => {
                    self.finish_run()?
                }
                _ if runner.finished.is_none() => runner.send_key(key),
                _ => {}
            }
            return Ok(());
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('c') {
            if self
                .background
                .as_ref()
                .is_some_and(|r| r.finished.is_none())
            {
                self.message = "emerge is still running: wait for it before quitting".into();
            } else {
                self.quit = true;
            }
            return Ok(());
        }
        self.message.clear();
        // Screens with their own typing
        match &mut self.mode {
            Mode::Help => {
                self.key_help(key);
                return Ok(());
            }
            Mode::Palette(_) => {
                self.key_palette(key)?;
                return Ok(());
            }
            Mode::Welcome(view) => {
                let last = WELCOME.len() - 1;
                match key.code {
                    KeyCode::Up | KeyCode::Char('k') => view.sel = view.sel.saturating_sub(1),
                    KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                        view.sel = (view.sel + 1).min(last)
                    }
                    KeyCode::Right | KeyCode::Char('l') | KeyCode::Char(' ') => {
                        let n = WELCOME[view.sel].1.len();
                        view.choice[view.sel] = (view.choice[view.sel] + 1) % n;
                    }
                    KeyCode::Left | KeyCode::Char('h') => {
                        let n = WELCOME[view.sel].1.len();
                        view.choice[view.sel] = (view.choice[view.sel] + n - 1) % n;
                    }
                    KeyCode::Enter => {
                        let choice = view.choice;
                        self.save_welcome(choice);
                    }
                    KeyCode::Esc | KeyCode::Char('q') => {
                        self.mode = Mode::Normal;
                        self.message = format!(
                            "Kept the defaults: {} changes them",
                            crate::config::path().display()
                        );
                    }
                    _ => {}
                }
                return Ok(());
            }
            Mode::Backups(view) => {
                let last = view.list.len().saturating_sub(1);
                match key.code {
                    KeyCode::Up | KeyCode::Char('k') if !view.confirm => {
                        view.sel = view.sel.saturating_sub(1)
                    }
                    KeyCode::Down | KeyCode::Char('j') if !view.confirm => {
                        view.sel = (view.sel + 1).min(last)
                    }
                    KeyCode::Enter if !view.confirm && !view.list.is_empty() => view.confirm = true,
                    KeyCode::Char('A') | KeyCode::Enter if view.confirm => {
                        let script = stage::restore_script(&view.list[view.sel]);
                        self.start_script(&script);
                    }
                    KeyCode::Esc | KeyCode::Char('q') if view.confirm => view.confirm = false,
                    KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('B') => {
                        self.mode = Mode::Normal
                    }
                    _ => {}
                }
                return Ok(());
            }
            Mode::WhichKey(_) => {
                self.mode = Mode::Normal;
                // Esc or the leader again: only closes. Any other key runs
                // as if pressed in the list
                if key.code != KeyCode::Esc && key.code != KeyCode::Char(' ') {
                    return self.on_key(key);
                }
                return Ok(());
            }
            _ => {}
        }
        let typing = (matches!(self.mode, Mode::Normal) && self.focus == Focus::Search)
            || (matches!(self.mode, Mode::Overlays) && self.repo_typing)
            || (matches!(self.mode, Mode::Settings) && self.settings_view.typing);
        // The palette opens from the search too, with Ctrl-P
        let palette = KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL);
        if typing && key == palette && matches!(self.mode, Mode::Normal) {
            self.open_palette();
            return Ok(());
        }
        let key = match self.key_ctx() {
            Some(ctx) if !typing => match self.keys.translate(ctx, key) {
                Some(k) => k,
                None => return Ok(()),
            },
            _ => key,
        };
        match &mut self.mode {
            Mode::Log => {
                self.key_log(key);
                return Ok(());
            }
            Mode::Why(_) => {
                self.key_why(key);
                return Ok(());
            }
            Mode::Env(view) => {
                let last = stage::PRESETS.len() - 1;
                match key.code {
                    KeyCode::Up | KeyCode::Char('k') => view.sel = view.sel.saturating_sub(1),
                    KeyCode::Down | KeyCode::Char('j') => view.sel = (view.sel + 1).min(last),
                    KeyCode::Char(' ') | KeyCode::Enter => {
                        let cp = view.cp.clone();
                        let preset = stage::PRESETS[view.sel].name.to_owned();
                        self.checkpoint();
                        let set = self.pending.env.entry(cp.clone()).or_default();
                        if !set.remove(&preset) {
                            set.insert(preset);
                        }
                        if set.is_empty() {
                            self.pending.env.remove(&cp);
                        }
                    }
                    KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('E') => {
                        self.mode = Mode::Normal
                    }
                    _ => {}
                }
                return Ok(());
            }
            Mode::Ebuild(view) => {
                match key.code {
                    KeyCode::Up | KeyCode::Char('k') => view.scroll = view.scroll.saturating_sub(1),
                    KeyCode::Down | KeyCode::Char('j') => {
                        view.scroll = view.scroll.saturating_add(1)
                    }
                    KeyCode::PageUp => view.scroll = view.scroll.saturating_sub(20),
                    KeyCode::PageDown | KeyCode::Char(' ') => {
                        view.scroll = view.scroll.saturating_add(20)
                    }
                    KeyCode::Home | KeyCode::Char('g') => view.scroll = 0,
                    KeyCode::Char('d') | KeyCode::Tab => {
                        view.diff = !view.diff;
                        view.scroll = 0;
                    }
                    KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('e') => {
                        self.mode = match view.back.take() {
                            Some(back) => *back,
                            None => Mode::Normal,
                        }
                    }
                    _ => {}
                }
                return Ok(());
            }
            Mode::Preview(view) => {
                match key.code {
                    // A again commits, as aptitude's g does: the preview is
                    // always seen first
                    KeyCode::Char('y') | KeyCode::Enter | KeyCode::Char('A') => match &view.preview {
                        Some(p) if p.ok && !view.has_work() => {
                            self.close_preview();
                            self.message = "Nothing to do".into();
                        }
                        Some(p) if p.ok => self.start_run(),
                        Some(_) => {
                            self.message = "emerge cannot do this as it stands: see its messages, change the plan, try again".into()
                        }
                        None => self.message = "Still asking emerge…".into(),
                    },
                    KeyCode::Down | KeyCode::Char('j') => view.scroll = view.scroll.saturating_add(1),
                    KeyCode::Up | KeyCode::Char('k') => view.scroll = view.scroll.saturating_sub(1),
                    KeyCode::PageDown => view.scroll = view.scroll.saturating_add(10),
                    KeyCode::PageUp => view.scroll = view.scroll.saturating_sub(10),
                    KeyCode::Tab => {
                        view.tab = (view.tab + 1) % PREVIEW_TABS.len() as u8;
                        view.scroll = 0;
                    }
                    KeyCode::BackTab => {
                        let n = PREVIEW_TABS.len() as u8;
                        view.tab = (view.tab + n - 1) % n;
                        view.scroll = 0;
                    }
                    KeyCode::Char('a') => {
                        let suggestions = view
                            .preview
                            .as_ref()
                            .map(|p| p.suggestions.clone())
                            .unwrap_or_default();
                        if suggestions.is_empty() {
                            self.message = "emerge asks for no changes".into();
                        } else {
                            self.accept_suggestions(&suggestions);
                        }
                    }
                    KeyCode::Char('e') => {
                        let overlays: Vec<(String, String)> = view
                            .preview
                            .iter()
                            .flat_map(|p| p.entries.iter())
                            .filter_map(|e| e.overlay_build())
                            .map(|(cpv, repo)| (cpv.to_owned(), repo.to_owned()))
                            .collect();
                        if overlays.is_empty() {
                            let listed = view.preview.as_ref().is_some_and(|p| !p.entries.is_empty());
                            self.message = if listed {
                                "Nothing here is built from an overlay".into()
                            } else {
                                "emerge listed nothing to build yet".into()
                            };
                        } else {
                            let (cpv, repo) = overlays[view.next_review % overlays.len()].clone();
                            view.next_review += 1;
                            self.message = format!(
                                "{} of {} from overlays: Esc goes back, e there opens the next",
                                (view.next_review - 1) % overlays.len() + 1,
                                overlays.len()
                            );
                            self.bridge.ebuild(&cpv, &repo);
                            let back = std::mem::replace(&mut self.mode, Mode::Normal);
                            self.mode = Mode::Ebuild(Box::new(EbuildView {
                                cpv,
                                answer: None,
                                diff: false,
                                scroll: 0,
                                back: Some(Box::new(back)),
                            }));
                        }
                    }
                    KeyCode::Esc => self.close_preview(),
                    _ => {}
                }
                return Ok(());
            }
            Mode::Pending => {
                self.key_pending(key);
                return Ok(());
            }
            Mode::News => {
                self.key_news(key);
                return Ok(());
            }
            Mode::Security => {
                self.key_security(key);
                return Ok(());
            }
            Mode::Settings => {
                self.key_settings(key);
                return Ok(());
            }
            Mode::Overlays => {
                self.key_overlays(key);
                return Ok(());
            }
            Mode::Running(_)
            | Mode::Normal
            | Mode::Help
            | Mode::Palette(_)
            | Mode::WhichKey(_)
            | Mode::Welcome(_)
            | Mode::Backups(_) => {}
        }
        match self.focus {
            Focus::Search => self.key_search(key),
            Focus::List => {
                if !self.key_common(key) {
                    self.key_list(key);
                }
            }
            Focus::Flags => {
                if !self.key_common(key) {
                    self.key_flags(key);
                }
            }
            Focus::Versions => {
                if !self.key_common(key) {
                    self.key_versions(key);
                }
            }
        }
        Ok(())
    }

    /// Space on an overlay: stage enabling or disabling it, or undo that
    fn toggle_overlay(&mut self) {
        let Some(info) = &self.repo_info else { return };
        let rows = info.rows(&self.repo_filter);
        let Some(row) = self.repo_sel.selected().and_then(|i| rows.get(i)) else {
            return;
        };
        let name = row.name.clone();
        if self.repo_enable.contains(&name) || self.repo_disable.contains(&name) {
            self.checkpoint();
            self.repo_enable.remove(&name);
            self.repo_disable.remove(&name);
            self.message = format!("{name}: left as it is");
            return;
        }
        match &row.enabled {
            None => {
                self.checkpoint();
                self.repo_enable.insert(name.clone());
                let caution = if row.official {
                    ""
                } else {
                    " Its ebuilds are not reviewed by Gentoo: check who maintains it."
                };
                self.message = format!("{name} staged: A enables and syncs it.{caution}");
            }
            Some(_) if name == "gentoo" => {
                self.message = "The Gentoo repository cannot be disabled here".into()
            }
            Some(e) if !e.managed => {
                self.message = format!(
                    "{name} was not added with eselect repository: edit /etc/portage/repos.conf to disable it"
                )
            }
            Some(e) => {
                let installed = e.installed;
                self.checkpoint();
                self.repo_disable.insert(name.clone());
                self.message = if installed > 0 {
                    format!(
                        "{name} staged for disabling: {installed} installed packages come from it and would no longer get updates"
                    )
                } else {
                    format!("{name} staged for disabling (its files stay in {})", e.location)
                };
            }
        }
    }

    fn key_overlays(&mut self, key: KeyEvent) {
        if self.repo_typing {
            match key.code {
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.repo_filter.push(c)
                }
                KeyCode::Backspace => {
                    self.repo_filter.pop();
                }
                KeyCode::Esc => {
                    self.repo_filter.clear();
                    self.repo_typing = false;
                }
                KeyCode::Enter | KeyCode::Down | KeyCode::Tab => self.repo_typing = false,
                _ => {}
            }
            self.repo_sel.select(Some(0));
            return;
        }
        let count = self
            .repo_info
            .as_ref()
            .map_or(0, |i| i.rows(&self.repo_filter).len());
        let at = self.repo_sel.selected().unwrap_or(0) as i64;
        let mut go = |d: i64| {
            let to = (at + d).clamp(0, count.saturating_sub(1) as i64) as usize;
            self.repo_sel.select(Some(to));
        };
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => go(-1),
            KeyCode::Down | KeyCode::Char('j') => go(1),
            KeyCode::PageUp => go(-10),
            KeyCode::PageDown => go(10),
            KeyCode::Home | KeyCode::Char('g') => go(i64::MIN / 2),
            KeyCode::End | KeyCode::Char('G') => go(i64::MAX / 2),
            KeyCode::Char('/') => {
                self.repo_typing = true;
                self.repo_filter.clear();
            }
            KeyCode::Char(' ') | KeyCode::Enter => self.toggle_overlay(),
            KeyCode::Char('s') => {
                self.start_script("emaint sync --auto\n");
            }
            KeyCode::Char('u') => self.undo(),
            KeyCode::Char('c') => {
                self.pending_sel = 0;
                self.mode = Mode::Pending;
            }
            KeyCode::Char('A') => self.open_apply(),
            KeyCode::Esc if !self.repo_filter.is_empty() => self.repo_filter.clear(),
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('O') => self.mode = Mode::Normal,
            _ => {}
        }
    }

    /// A key, as if typed (for tests)
    #[cfg(test)]
    pub fn press(&mut self, key: KeyEvent) {
        self.on_key(key).unwrap();
    }

    /// An app with fixed packages and no system state, for screen tests
    #[cfg(test)]
    pub fn for_tests() -> Self {
        let mut app = App::new(Bridge::offline());
        app.advisories_rx = None;
        app.advisories = Some(Ok(Vec::new()));
        app.news.clear();
        app.saved = Overrides::default();
        app.pending = Overrides::default();
        app.world = ["app-editors/neovim".to_owned()].into();
        app.message.clear();
        app.make_conf.clear();
        app.make_conf_saved.clear();
        let entry = |cp: &str, installed: bool, desc: &str| PkgEntry {
            cp: cp.into(),
            installed,
            desc: desc.into(),
            repos: Vec::new(),
        };
        app.set_packages(vec![
            entry(
                "app-editors/neovim",
                true,
                "Vim-fork focused on extensibility and agility",
            ),
            entry(
                "app-editors/vim",
                false,
                "Vim, an improved vi-style text editor",
            ),
            entry("app-editors/vim-core", false, "vim and gvim shared files"),
            entry(
                "app-vim/gentoo-syntax",
                true,
                "Gentoo and portage related syntax highlighting",
            ),
        ]);
        let info: PkgInfo = serde_json::from_str(
            r#"{"cp": "app-editors/neovim", "target": "0.11.5", "visible": true,
                "description": "Vim-fork focused on extensibility and agility",
                "homepage": "https://neovim.io", "license": "Apache-2.0 vim",
                "versions": [
                  {"version": "0.11.5", "slot": "0", "repo": "gentoo", "masks": [], "installed": true},
                  {"version": "9999", "slot": "0", "repo": "gentoo", "masks": ["missing keyword"], "installed": false}],
                "installed": ["0.11.5"],
                "flags": [
                  {"name": "lua_single_target_luajit", "enabled": true, "default": true, "installed": true,
                   "desc": "Build for LuaJIT", "origin": "profile", "group": "lua_single_target"},
                  {"name": "nvimpager", "enabled": false, "default": false, "installed": false,
                   "desc": "Install nvimpager symlink", "origin": "off by default", "group": ""},
                  {"name": "test", "enabled": false, "default": false, "installed": false,
                   "desc": "Enable dependencies and/or preparations necessary to run tests",
                   "origin": "profile (masked)", "group": ""}],
                "binhost": true,
                "binaries": [["lua_single_target_luajit"]],
                "bin_alternative": null}"#,
        )
        .expect("test package info");
        app.cache.insert(info.cp.clone(), info);
        app.loading = false;
        app.refreshing = false;
        app.query.clear();
        app.refilter(None);
        // Never ask for more: the bridge is offline
        app.selected_at = Instant::now() - Duration::from_secs(60);
        app
    }

    /// Where the keys are now, for the keymap; None while typing in a
    /// screen without its own keys
    pub fn key_ctx(&self) -> Option<Ctx> {
        Some(match &self.mode {
            Mode::Normal => match self.focus {
                Focus::Search => return None,
                Focus::List => Ctx::List,
                Focus::Flags => Ctx::Flags,
                Focus::Versions => Ctx::Versions,
            },
            Mode::Preview(_) => Ctx::Preview,
            Mode::Running(_) => Ctx::Running,
            Mode::Pending => Ctx::Pending,
            Mode::News => Ctx::News,
            Mode::Security => Ctx::Security,
            Mode::Settings => Ctx::Settings,
            Mode::Overlays => Ctx::Overlays,
            Mode::Help
            | Mode::Palette(_)
            | Mode::Log
            | Mode::Why(_)
            | Mode::Ebuild(_)
            | Mode::Env(_)
            | Mode::WhichKey(_)
            | Mode::Welcome(_)
            | Mode::Backups(_) => return None,
        })
    }

    fn open_palette(&mut self) {
        let ctx = self.key_ctx().or(match self.mode {
            Mode::Normal => Some(Ctx::List),
            _ => None,
        });
        self.mode = Mode::Palette(PaletteView {
            query: String::new(),
            cursor: 0,
            sel: 0,
            ctx,
        });
    }

    /// The actions the palette offers from where it was opened, matching
    /// its query: (index in BINDINGS)
    pub fn palette_items(&self) -> Vec<usize> {
        let Mode::Palette(view) = &self.mode else {
            return Vec::new();
        };
        let chain: &[Ctx] = view.ctx.map_or(&[], |c| c.chain());
        let query = view.query.to_lowercase();
        let mut found: Vec<(usize, usize)> = keys::BINDINGS
            .iter()
            .enumerate()
            .filter(|(_, b)| chain.contains(&b.ctx))
            // Moving around is not worth a command
            .filter(|(_, b)| {
                !matches!(
                    b.action,
                    "up" | "down" | "page-up" | "page-down" | "top" | "bottom" | "palette"
                )
            })
            .filter_map(|(i, b)| {
                let text = format!("{} {}", b.action.replace('-', " "), b.desc).to_lowercase();
                fuzzy_score(&text, &query).map(|s| (s, i))
            })
            .collect();
        found.sort_by_key(|&(s, i)| (s, i));
        found.into_iter().map(|(_, i)| i).collect()
    }

    fn key_palette(&mut self, key: KeyEvent) -> Result<()> {
        let items = self.palette_items();
        let Mode::Palette(view) = &mut self.mode else {
            return Ok(());
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => self.mode = Mode::Normal,
            KeyCode::Up => view.sel = view.sel.saturating_sub(1),
            KeyCode::Char('p') | KeyCode::Char('k') if ctrl => {
                view.sel = view.sel.saturating_sub(1)
            }
            KeyCode::Down => view.sel = (view.sel + 1).min(items.len().saturating_sub(1)),
            KeyCode::Char('n') | KeyCode::Char('j') if ctrl => {
                view.sel = (view.sel + 1).min(items.len().saturating_sub(1))
            }
            _ if edit_line(&mut view.query, &mut view.cursor, key) => view.sel = 0,
            KeyCode::Enter => {
                let Some(&index) = items.get(view.sel) else {
                    return Ok(());
                };
                let ctx = keys::BINDINGS[index].ctx;
                let event = self.keys.event_for(index);
                // Back where it was opened, then as if the key was pressed
                self.mode = match ctx {
                    Ctx::Global | Ctx::List | Ctx::Flags | Ctx::Versions => Mode::Normal,
                    Ctx::Preview | Ctx::Running => return Ok(()),
                    Ctx::Pending => Mode::Pending,
                    Ctx::News => Mode::News,
                    Ctx::Security => Mode::Security,
                    Ctx::Settings => Mode::Settings,
                    Ctx::Overlays => Mode::Overlays,
                };
                if self.focus == Focus::Search {
                    self.focus = Focus::List;
                }
                self.dispatch(event)?;
            }
            _ => {}
        }
        Ok(())
    }

    /// Runs the handler for a key that is already the canonical one
    fn dispatch(&mut self, key: KeyEvent) -> Result<()> {
        match &self.mode {
            Mode::Pending => self.key_pending(key),
            Mode::News => self.key_news(key),
            Mode::Security => self.key_security(key),
            Mode::Settings => self.key_settings(key),
            Mode::Overlays => self.key_overlays(key),
            Mode::Normal => match self.focus {
                Focus::Search | Focus::List => {
                    if !self.key_common(key) {
                        self.key_list(key);
                    }
                }
                Focus::Flags => {
                    if !self.key_common(key) {
                        self.key_flags(key);
                    }
                }
                Focus::Versions => {
                    if !self.key_common(key) {
                        self.key_versions(key);
                    }
                }
            },
            _ => {}
        }
        Ok(())
    }

    fn key_help(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc if !self.help_filter.is_empty() => {
                self.help_filter.clear();
                self.help_scroll = 0;
            }
            KeyCode::Esc | KeyCode::Char('?') => self.mode = Mode::Normal,
            KeyCode::Char('q') if self.help_filter.is_empty() => self.mode = Mode::Normal,
            KeyCode::Up => self.help_scroll = self.help_scroll.saturating_sub(1),
            KeyCode::Down => self.help_scroll = self.help_scroll.saturating_add(1),
            KeyCode::PageUp => self.help_scroll = self.help_scroll.saturating_sub(10),
            KeyCode::PageDown | KeyCode::Char(' ') => {
                self.help_scroll = self.help_scroll.saturating_add(10)
            }
            KeyCode::Backspace => {
                self.help_filter.pop();
                self.help_scroll = 0;
            }
            KeyCode::Char('u') if ctrl => self.help_filter.clear(),
            KeyCode::Char(c) if !ctrl => {
                self.help_filter.push(c);
                self.help_scroll = 0;
            }
            _ => {}
        }
    }

    fn key_log(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => self.log_scroll = self.log_scroll.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => {
                self.log_scroll = self.log_scroll.saturating_add(1)
            }
            KeyCode::PageUp => self.log_scroll = self.log_scroll.saturating_sub(10),
            KeyCode::PageDown | KeyCode::Char(' ') => {
                self.log_scroll = self.log_scroll.saturating_add(10)
            }
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('!') => self.mode = Mode::Normal,
            _ => {}
        }
    }

    fn open_why(&mut self, cp: &str) {
        if !self.is_installed(cp) {
            self.message = format!("{cp} is not installed: nothing needs it yet");
            return;
        }
        self.bridge.why(cp);
        self.mode = Mode::Why(Box::new(WhyView {
            cp: cp.to_owned(),
            answer: None,
            scroll: 0,
        }));
    }

    fn key_why(&mut self, key: KeyEvent) {
        let Mode::Why(view) = &mut self.mode else {
            return;
        };
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => view.scroll = view.scroll.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => view.scroll = view.scroll.saturating_add(1),
            KeyCode::PageUp => view.scroll = view.scroll.saturating_sub(10),
            KeyCode::PageDown | KeyCode::Char(' ') => view.scroll = view.scroll.saturating_add(10),
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('w') => self.mode = Mode::Normal,
            _ => {}
        }
    }

    fn toggle_mouse(&mut self) {
        self.mouse = !self.mouse;
        let _ = if self.mouse {
            execute!(std::io::stdout(), EnableMouseCapture)
        } else {
            execute!(std::io::stdout(), DisableMouseCapture)
        };
        let key = self.keys.key(Ctx::Global, "mouse");
        self.message = if self.mouse {
            format!("Mouse on: click and scroll here ({key} gives it back to the terminal)")
        } else {
            format!("Mouse off: the terminal selects and copies text ({key} takes it back)")
        };
    }

    /// Copies text to the clipboard through the terminal (OSC 52), which
    /// works over SSH too; terminals that do not support it ignore it
    fn copy(&mut self, text: &str) {
        self.osc = Some(format!("\x1b]52;c;{}\x07", base64(text.as_bytes())));
        self.message = format!("Copied {text} (if the terminal allows OSC 52)");
    }

    /// Writes the queued packages as a Portage set file, in emberge's state
    /// folder: copied to /etc/portage/sets, emerge @emberge installs them
    fn export_set(&mut self) {
        if self.queue.is_empty() {
            self.message = "Nothing is queued for installation".into();
            return;
        }
        let path = crate::config::state_dir().join("emberge.set");
        let mut text = String::from("# Packages queued in emberge\n");
        for cp in &self.queue {
            text.push_str(cp);
            text.push('\n');
        }
        let written = std::fs::create_dir_all(crate::config::state_dir())
            .and_then(|_| std::fs::write(&path, text));
        self.message = match written {
            Ok(()) => format!(
                "Saved {} package(s) in {}: copy it to /etc/portage/sets/emberge, then emerge @emberge",
                self.queue.len(),
                path.display()
            ),
            Err(e) => format!("Could not write {}: {e}", path.display()),
        };
    }

    /// Writes the first start's choices to the config file; what can change
    /// now does
    fn save_welcome(&mut self, choice: [usize; 6]) {
        self.mode = Mode::Normal;
        let value = |i: usize| WELCOME[i].1[choice[i]];
        let text = format!(
            "# emberge's settings: emberge --dump-config shows every one\n[ui]\ntheme = \"{}\"\nmouse = {}\nmarks = \"{}\"\nnotify = {}\nscreen_reader = {}\n",
            value(0),
            value(1),
            value(2),
            value(3),
            value(4)
        ) + &keys::preset(value(5));
        let path = crate::config::path();
        let written = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|_| std::fs::write(&path, text));
        if let Err(e) = written {
            self.message = format!("Could not write {}: {e}", path.display());
            return;
        }
        if (value(1) == "true") != self.mouse {
            self.toggle_mouse();
        }
        self.notify = value(3) == "true";
        self.screen_reader = value(4) == "true";
        // The keys at once: the file just written, read back
        if let Ok(text) = std::fs::read_to_string(&path) {
            let (config, _) = crate::config::parse(&text);
            self.keys = Keymap::new(&config.keys).0;
        }
        self.message = format!(
            "Saved in {} (colours and symbols from the next start) · ? lists every key",
            path.display()
        );
    }

    /// What in the config could not be used: the first in the status bar,
    /// all of them in the log (!)
    pub fn config_problems(&mut self, problems: &[String]) {
        let Some(first) = problems.first() else {
            return;
        };
        self.log.push(LogEntry {
            when: timestamp(),
            what: format!("config: {}", crate::config::path().display()),
            detail: problems.join("\n"),
        });
        let more = match problems.len() {
            1 => String::new(),
            n => format!(" (and {} more: ! lists them)", n - 1),
        };
        self.message = format!("Config: {first}{more}");
    }

    /// Records a command run as root, or a result, in the log (also kept in
    /// $XDG_STATE_HOME/emberge/log)
    fn log_entry(&mut self, what: &str, detail: &str) {
        let when = timestamp();
        let entry = LogEntry {
            when: when.clone(),
            what: what.to_owned(),
            detail: detail.to_owned(),
        };
        let dir = crate::config::state_dir();
        if std::fs::create_dir_all(&dir).is_ok() {
            use std::io::Write as _;
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join("log"))
            {
                let _ = writeln!(f, "# {when} {what}\n{}", detail.trim_end());
            }
        }
        self.log.push(entry);
    }

    fn key_versions(&mut self, key: KeyEvent) {
        let count = self
            .current_cp()
            .and_then(|cp| self.cache.get(cp))
            .map_or(0, |i| i.versions.len());
        let at = self.versions.selected().unwrap_or(0);
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => self.versions.select(Some(at.saturating_sub(1))),
            KeyCode::Down | KeyCode::Char('j') => self
                .versions
                .select(Some((at + 1).min(count.saturating_sub(1)))),
            KeyCode::Char('m') => self.toggle_version_mask(false),
            KeyCode::Char('e') => {
                let chosen = self
                    .current_cp()
                    .and_then(|cp| self.cache.get(cp))
                    .and_then(|info| {
                        // The table shows the newest first
                        info.versions
                            .iter()
                            .rev()
                            .nth(at)
                            .map(|v| (format!("{}-{}", info.cp, v.version), v.repo.clone()))
                    });
                if let Some((cpv, repo)) = chosen {
                    self.bridge.ebuild(&cpv, &repo);
                    self.mode = Mode::Ebuild(Box::new(EbuildView {
                        cpv,
                        answer: None,
                        diff: false,
                        scroll: 0,
                        back: None,
                    }));
                }
            }
            KeyCode::Char('M') => self.toggle_version_mask(true),
            KeyCode::Esc
            | KeyCode::Tab
            | KeyCode::Left
            | KeyCode::Char('h')
            | KeyCode::Char('v') => self.focus = Focus::List,
            _ => {}
        }
    }

    fn enter_flags(&mut self) {
        let has_flags = self
            .current_cp()
            .and_then(|cp| self.cache.get(cp))
            .is_some_and(|i| !i.flags.is_empty());
        if has_flags {
            self.focus = Focus::Flags;
        } else {
            self.focus = Focus::List;
        }
    }

    fn key_search(&mut self, key: KeyEvent) {
        let page = self.page.max(1) as isize;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            // Readline editing: arrows, Home/End, Ctrl-A/E/U/K/W, Alt-B/F
            KeyCode::Char(_)
                if ctrl
                    && !matches!(
                        key.code,
                        KeyCode::Char('a' | 'e' | 'u' | 'k' | 'w' | 'b' | 'f' | 'h' | 'y')
                    ) => {}
            _ if edit_line(&mut self.query, &mut self.query_cursor, key) => self.refilter(None),
            KeyCode::Up => self.move_by(-1),
            KeyCode::Down => self.move_by(1),
            KeyCode::PageUp => self.move_by(-page),
            KeyCode::PageDown => self.move_by(page),
            KeyCode::Enter => self.enter_flags(),
            KeyCode::Esc | KeyCode::Tab => self.focus = Focus::List,
            _ => {}
        }
    }

    /// Keys that work in the package list and the flag list
    fn key_common(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Char('/') => {
                // A new search, as in vim and less
                if !self.query.is_empty() {
                    self.query.clear();
                    self.refilter(None);
                }
                self.focus = Focus::Search;
                return true;
            }
            KeyCode::Char('?') => {
                self.help_filter.clear();
                self.help_scroll = 0;
                self.mode = Mode::Help;
                return true;
            }
            KeyCode::Char(':') => {
                self.open_palette();
                return true;
            }
            // Panes by number, as their titles show
            KeyCode::Char('1') => {
                self.focus = Focus::Search;
                return true;
            }
            KeyCode::Char('2') => {
                self.focus = Focus::List;
                return true;
            }
            KeyCode::Char('3') => {
                self.enter_flags();
                if self.focus != Focus::Flags {
                    self.message = "This package has no USE flags (or is still loading)".into();
                }
                return true;
            }
            KeyCode::Char('!') => {
                self.log_scroll = 0;
                self.mode = Mode::Log;
                return true;
            }
            KeyCode::Char('r') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.redo();
                return true;
            }
            KeyCode::Char('m') if key.modifiers.contains(KeyModifiers::ALT) => {
                self.toggle_mouse();
                return true;
            }
            KeyCode::Char('c') => {
                self.pending_sel = 0;
                self.mode = Mode::Pending;
                return true;
            }
            KeyCode::Char('u') => {
                self.undo();
                return true;
            }
            KeyCode::Char('A') => {
                self.open_apply();
                return true;
            }
            KeyCode::Char('U') => {
                if !self.update_world {
                    self.checkpoint();
                    self.update_world = true;
                }
                self.open_apply();
                return true;
            }
            KeyCode::Char('D') => {
                if !self.depclean {
                    self.checkpoint();
                    self.depclean = true;
                }
                self.open_apply();
                return true;
            }
            KeyCode::Char('G') => {
                self.open_settings();
                return true;
            }
            KeyCode::Char('B') => {
                self.mode = Mode::Backups(BackupsView {
                    list: stage::backups(std::path::Path::new(stage::BACKUP_DIR)),
                    sel: 0,
                    confirm: false,
                });
                return true;
            }
            KeyCode::F(1) => {
                self.mode = Mode::Welcome(WelcomeView::default());
                return true;
            }
            KeyCode::Char('O') => {
                if !self.repo_asked {
                    self.bridge.repos();
                    self.repo_asked = true;
                }
                self.mode = Mode::Overlays;
                return true;
            }
            KeyCode::Char('S') => {
                self.sec_scroll = 0;
                self.mode = Mode::Security;
                return true;
            }
            KeyCode::Char('N') => {
                if self.news.is_empty() {
                    self.message = "No news items".into();
                } else {
                    self.news_scroll = 0;
                    self.mode = Mode::News;
                }
                return true;
            }
            KeyCode::Char('b') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                match self.background.take() {
                    Some(r) => self.mode = Mode::Running(r),
                    None => self.message = "Nothing runs in the background".into(),
                }
                return true;
            }
            KeyCode::Char('q') | KeyCode::Char('Q')
                if self
                    .background
                    .as_ref()
                    .is_some_and(|r| r.finished.is_none()) =>
            {
                let key = self.keys.key(Ctx::Global, "show-run");
                self.message = format!(
                    "emerge is still running ({key} shows it): wait for it before quitting"
                );
                return true;
            }
            KeyCode::Char('q') if self.has_changes() => {
                self.message =
                    "Changes not applied yet: A applies them, c shows them, Q quits without them"
                        .into();
                return true;
            }
            KeyCode::Char('q') | KeyCode::Char('Q') => {
                self.quit = true;
                return true;
            }
            _ => {}
        }
        let Some(cp) = self.current_cp().map(str::to_owned) else {
            return false;
        };
        match key.code {
            KeyCode::Char('+') | KeyCode::Char('i') => {
                self.checkpoint();
                self.remove.remove(&cp);
                if key.code == KeyCode::Char('i') && self.queue.contains(&cp) {
                    self.queue.remove(&cp);
                } else {
                    self.queue.insert(cp);
                }
            }
            // Unqueues a queued package, else marks an installed one for removal
            KeyCode::Char('-') => {
                if self.queue.contains(&cp) {
                    self.checkpoint();
                    self.queue.remove(&cp);
                } else if self.remove.contains(&cp) {
                    self.checkpoint();
                    self.remove.remove(&cp);
                } else if self.is_installed(&cp) {
                    self.checkpoint();
                    self.remove.insert(cp.clone());
                    self.message = format!(
                        "{cp} marked for removal: the preview (A) shows whether anything needs it"
                    );
                } else {
                    self.message = format!("{cp} is not installed");
                }
            }

            KeyCode::Char('v') | KeyCode::Char('4') => {
                let has = self.cache.get(&cp).is_some_and(|i| !i.versions.is_empty());
                if has {
                    self.focus = Focus::Versions;
                } else {
                    self.message = "No versions to show (or still loading)".into();
                }
            }
            KeyCode::Char('L') => self.toggle_licenses(&cp),
            KeyCode::Char('t') => {
                self.checkpoint();
                if self.pending.keywords.remove(&cp) {
                    self.message = format!("{cp}: back to stable versions only");
                } else {
                    self.message = format!(
                        "{cp}: testing versions accepted. The binhost builds stable only, so expect it to compile"
                    );
                    self.pending.keywords.insert(cp);
                }
            }
            KeyCode::Char('b') => self.match_binary(),
            KeyCode::Char('w') => self.open_why(&cp),
            KeyCode::Char('E') => self.mode = Mode::Env(EnvView { cp, sel: 0 }),
            KeyCode::Char('y') => self.copy(&cp),
            KeyCode::Char('I') => {
                self.scope = if self.scope == Scope::Installed {
                    Scope::All
                } else {
                    Scope::Installed
                };
                self.refilter(Some(cp));
            }
            _ => return false,
        }
        true
    }

    fn key_list(&mut self, key: KeyEvent) {
        let page = self.page.max(1) as isize;
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => self.move_by(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_by(1),
            KeyCode::Char('s') => self.cycle_scope(),
            KeyCode::Char(' ') => self.mode = Mode::WhichKey(Ctx::List),
            KeyCode::PageUp => self.move_by(-page),
            KeyCode::PageDown => self.move_by(page),
            KeyCode::Home | KeyCode::Char('g') => self.move_by(isize::MIN / 2),
            KeyCode::End | KeyCode::Char('G') => self.move_by(isize::MAX / 2),
            KeyCode::Enter | KeyCode::Tab | KeyCode::Right | KeyCode::Char('l') => {
                self.enter_flags();
                if self.focus != Focus::Flags {
                    self.message = "This package has no USE flags (or is still loading)".into();
                }
            }
            KeyCode::Esc if !self.query.is_empty() => {
                let keep = self.current_cp().map(str::to_owned);
                self.query.clear();
                self.refilter(keep);
            }
            _ => {}
        }
    }

    fn key_flags(&mut self, key: KeyEvent) {
        let count = self
            .current_cp()
            .and_then(|cp| self.cache.get(cp))
            .map_or(0, |i| i.flags.len());
        let at = self.flags.selected().unwrap_or(0);
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => self.flags.select(Some(at.saturating_sub(1))),
            KeyCode::Down | KeyCode::Char('j') => self
                .flags
                .select(Some((at + 1).min(count.saturating_sub(1)))),
            KeyCode::PageUp => self.flags.select(Some(at.saturating_sub(10))),
            KeyCode::PageDown => self
                .flags
                .select(Some((at + 10).min(count.saturating_sub(1)))),
            KeyCode::Char(' ') | KeyCode::Enter => self.toggle_flag(),
            KeyCode::Char('d') => self.drop_flag_override(),
            KeyCode::Char('o') => self.group_set(true),
            KeyCode::Char('*') => self.group_set(false),
            KeyCode::Esc | KeyCode::Tab | KeyCode::Left | KeyCode::Char('h') => {
                self.focus = Focus::List
            }
            _ => {}
        }
    }

    pub fn unread_news(&self) -> usize {
        self.news.iter().filter(|n| n.unread).count()
    }

    fn key_security(&mut self, key: KeyEvent) {
        let count = self.affecting();
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.sec_sel = self.sec_sel.saturating_sub(1);
                self.sec_scroll = 0;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.sec_sel = (self.sec_sel + 1).min(count.saturating_sub(1));
                self.sec_scroll = 0;
            }
            KeyCode::PageDown | KeyCode::Char(' ') => {
                self.sec_scroll = self.sec_scroll.saturating_add(10)
            }
            KeyCode::PageUp => self.sec_scroll = self.sec_scroll.saturating_sub(10),
            KeyCode::Char('f') => match &self.advisories {
                Some(Ok(list)) if !list.is_empty() => {
                    let script = security::fix_script(list);
                    self.start_script(&script);
                }
                _ => self.message = "Nothing to fix".into(),
            },
            KeyCode::Char('r') if self.advisories_rx.is_none() => self.check_security(),
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('S') => self.mode = Mode::Normal,
            _ => {}
        }
    }

    /// The news items shown (all, or the unread ones): indices into news
    pub fn news_visible(&self) -> Vec<usize> {
        (0..self.news.len())
            .filter(|&i| !self.news_unread_only || self.news[i].unread)
            .collect()
    }

    fn key_news(&mut self, key: KeyEvent) {
        let last = self.news_visible().len().saturating_sub(1);
        match key.code {
            KeyCode::Char('f') => {
                self.news_unread_only = !self.news_unread_only;
                self.news_sel = 0;
                self.news_scroll = 0;
                if self.news_unread_only && self.news_visible().is_empty() {
                    self.message = "Every news item is read: f shows them all".into();
                }
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.news_sel = self.news_sel.saturating_sub(1);
                self.news_scroll = 0;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.news_sel = (self.news_sel + 1).min(last);
                self.news_scroll = 0;
            }
            KeyCode::PageDown | KeyCode::Char(' ') => {
                self.news_scroll = self.news_scroll.saturating_add(10)
            }
            KeyCode::PageUp => self.news_scroll = self.news_scroll.saturating_sub(10),
            KeyCode::Char('m') => {
                if self.unread_news() == 0 {
                    self.message = "Every news item is already read".into();
                } else {
                    // Only root can change the news state files
                    self.start_script("eselect news read all >/dev/null && echo '>>> All news items marked as read'\n");
                }
            }
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('N') => self.mode = Mode::Normal,
            _ => {}
        }
    }

    fn key_pending(&mut self, key: KeyEvent) {
        let items = self.pending_items();
        let last = items.len().saturating_sub(1);
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.pending_sel = self.pending_sel.saturating_sub(1)
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.pending_sel = (self.pending_sel + 1).min(last)
            }
            KeyCode::Char('x') | KeyCode::Char('-') | KeyCode::Delete | KeyCode::Backspace => {
                if let Some(item) = items.get(self.pending_sel) {
                    self.drop_pending(item);
                    self.pending_sel = self.pending_sel.min(last.saturating_sub(1));
                }
            }
            KeyCode::Char('X') => {
                if !items.is_empty() {
                    self.checkpoint();
                    self.pending = self.saved.clone();
                    self.queue.clear();
                    self.message = "All pending changes dropped (u undoes)".into();
                }
            }
            KeyCode::Char('u') => self.undo(),
            KeyCode::Char('A') => self.open_apply(),
            KeyCode::Char('e') => self.export_set(),
            KeyCode::Esc | KeyCode::Char('c') | KeyCode::Char('q') => self.mode = Mode::Normal,
            _ => {}
        }
    }
}

/// Scores text against a query for the command palette: every word of the
/// query must appear in order as a subsequence of the text; lower is better
/// (words found whole and early rank first). None when it does not match
/// How well `text` matches `query` (nucleo, as in helix's pickers): lower is
/// better, None when it does not match
pub fn fuzzy_score(text: &str, query: &str) -> Option<usize> {
    use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
    use nucleo_matcher::{Config, Matcher, Utf32Str};
    if query.trim().is_empty() {
        return Some(0);
    }
    let mut matcher = Matcher::new(Config::DEFAULT);
    let pattern = Pattern::parse(query, CaseMatching::Ignore, Normalization::Smart);
    let mut buf = Vec::new();
    let score = pattern.score(Utf32Str::new(text, &mut buf), &mut matcher)?;
    // Letters scattered across the whole text match anything
    let min = query.split_whitespace().count() as u32 * 16 * 2;
    (score >= min).then(|| (u32::MAX - score) as usize)
}

/// A short tip at start, a different one each day
fn tip_of_the_day() -> &'static str {
    const TIPS: &[&str] = &[
        "Tip: Space in the list shows the keys that work there",
        "Tip: : or Ctrl-P finds any command by name",
        "Tip: w tells why a package is installed",
        "Tip: s cycles all, installed, world, changed and overlay packages",
        "Tip: search with cat:www, ::guru, desc:word or !bin",
        "Tip: E sets build options for one package (jobs, LTO, compiler)",
        "Tip: Ctrl-X while emerge runs stops it after the current package",
        "Tip: ! shows every command emberge ran as root",
        "Tip: B puts back the files an apply replaced",
        "Tip: y copies the package's name, over SSH too",
    ];
    let day = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() / 86_400);
    TIPS[day as usize % TIPS.len()]
}

/// Edits a one-line text with a key (tui-input's readline keys). Returns
/// whether the text changed.
pub fn edit_line(text: &mut String, cursor: &mut usize, key: KeyEvent) -> bool {
    use tui_input::backend::crossterm::to_input_request;
    let Some(req) = to_input_request(&Event::Key(key)) else {
        return false;
    };
    let at = (*cursor).min(text.chars().count());
    let mut input = tui_input::Input::new(std::mem::take(text)).with_cursor(at);
    let changed = input.handle(req).is_some_and(|c| c.value);
    *cursor = input.cursor();
    *text = input.value().to_owned();
    changed
}

/// Standard base64, for OSC 52
pub fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().fold(0u32, |n, &b| n << 8 | b as u32) << (8 * (3 - chunk.len()));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ABC[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The local time, as date prints it, for the log
fn timestamp() -> String {
    std::process::Command::new("date")
        .arg("+%Y-%m-%d %H:%M:%S")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_owned())
        .unwrap_or_default()
}

/// The packages in the world file: installed on purpose
fn read_world() -> BTreeSet<String> {
    std::fs::read_to_string("/var/lib/portage/world")
        .unwrap_or_default()
        .lines()
        .map(|l| crate::stage::atom_cp(l.trim().split(':').next().unwrap_or("")))
        .filter(|cp| cp.contains('/'))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_filters() {
        let pkg = |cp: &str, repos: &[&str]| PkgEntry {
            cp: cp.into(),
            installed: false,
            desc: String::new(),
            repos: repos.iter().map(|r| r.to_string()).collect(),
        };
        let f = Filter::parse("cat:www browser !bin");
        assert_eq!(f.words, "browser");
        assert!(f.keeps(
            &pkg("www-client/firefox", &[]),
            "www-client/firefox firefox web browser"
        ));
        assert!(!f.keeps(
            &pkg("www-client/firefox-bin", &[]),
            "www-client/firefox-bin firefox web browser"
        ));
        assert!(!f.keeps(&pkg("net-misc/curl", &[]), "net-misc/curl browser"));
        assert_eq!(Filter::parse("cat: !").words, "");
        // ::repo and desc:
        let f = Filter::parse("::guru desc:portage");
        assert_eq!(f.words, "");
        let haystack = "app-portage/carnage tui front-end for portage";
        assert!(f.keeps(&pkg("app-portage/carnage", &["guru"]), haystack));
        assert!(!f.keeps(&pkg("app-portage/carnage", &[]), haystack));
        assert!(!f.keeps(&pkg("app-misc/foo", &["guru"]), "app-misc/foo other"));
        let gentoo_only = Filter::parse("::gentoo");
        assert!(gentoo_only.keeps(&pkg("app-misc/foo", &[]), ""));
        assert!(!gentoo_only.keeps(&pkg("app-misc/foo", &["guru"]), ""));
    }

    #[test]
    fn palette_matching() {
        assert!(fuzzy_score("mouse mouse on or off", "mouse").is_some());
        assert!(fuzzy_score("versions go to the versions", "mouse").is_none());
        assert!(fuzzy_score("update world update the whole system", "upd wor").is_some());
        assert_eq!(base64(b"hi"), "aGk=");
        assert_eq!(base64(b"emberge"), "ZW1iZXJnZQ==");
    }

    #[test]
    fn exact_name_beats_prefix_beats_substring() {
        let s = |cp| score(cp, cp, "vim");
        assert!(s("app-editors/vim") < s("app-editors/vim-core"));
        assert!(s("app-editors/vim-core") < s("dev-util/neovim-qt"));
        assert!(s("dev-util/neovim-qt") < s("app-vim/gentoo-syntax"));
        assert_eq!(s("x/y"), None);
    }

    #[test]
    fn service_accounts_come_last() {
        let s = |cp| score(cp, cp, "transmission");
        assert!(s("net-p2p/transmission") < s("acct-group/transmission"));
        assert!(s("acct-user/transmission") < s("net-p2p/transmission-remote-gtk"));
    }

    #[test]
    fn mask_atoms_cover_versions() {
        let order = ["162.0.1", "162.0", "161.0", "153.9.0"];
        let cp = "www-client/firefox";
        assert!(covers("=www-client/firefox-162.0", cp, "162.0", &order));
        assert!(!covers("=www-client/firefox-162.0", cp, "162.0.1", &order));
        assert!(covers(">=www-client/firefox-162.0", cp, "162.0.1", &order));
        assert!(covers(">=www-client/firefox-162.0", cp, "162.0", &order));
        assert!(!covers(">=www-client/firefox-162.0", cp, "161.0", &order));
        assert!(!covers(
            ">=www-client/firefox-bin-162.0",
            cp,
            "162.0",
            &order
        ));
    }

    #[test]
    fn reads_missing_licenses() {
        let masks = vec![
            "~amd64 keyword".to_owned(),
            "google-chrome Foo-EULA license(s)".to_owned(),
        ];
        assert_eq!(missing_licenses(&masks), vec!["google-chrome", "Foo-EULA"]);
        assert!(missing_licenses(&["package.mask".to_owned()]).is_empty());
    }

    #[test]
    fn searches_descriptions_after_names() {
        let hay = "net-p2p/transmission a fast, easy, and free bittorrent client";
        assert_eq!(
            score("net-p2p/transmission", hay, "bittorrent client"),
            Some(8)
        );
        assert_eq!(
            score("net-p2p/transmission", hay, "client torrent"),
            Some(8),
            "words in any order"
        );
        assert_eq!(score("net-p2p/transmission", hay, "video"), None);
        assert!(
            score("net-p2p/transmission", hay, "trans")
                < score("net-p2p/transmission", hay, "torrent")
        );
    }

    fn info(binaries: &[&[&str]]) -> PkgInfo {
        PkgInfo {
            cp: "a/b".into(),
            target: Some("1".into()),
            visible: true,
            description: String::new(),
            homepage: String::new(),
            license: String::new(),
            versions: vec![],
            installed: vec![],
            flags: vec![],
            binhost: true,
            binaries: binaries
                .iter()
                .map(|b| b.iter().map(|s| s.to_string()).collect())
                .collect(),
            bin_alternative: None,
            maintainers: None,
            last_rites: String::new(),
        }
    }

    fn set(flags: &[&str]) -> BTreeSet<String> {
        flags.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn binary_status() {
        let i = info(&[&["nls"], &["nls", "gtk"]]);
        assert!(matches!(
            bin_status(&i, &set(&["nls", "gtk"])),
            BinStatus::Prebuilt
        ));
        match bin_status(&i, &set(&["nls", "gtk", "qt6"])) {
            BinStatus::Compiles(diff) => assert_eq!(diff, vec!["+qt6"]),
            _ => panic!("expected Compiles"),
        }
        assert!(matches!(
            bin_status(&info(&[]), &set(&[])),
            BinStatus::NoBuild
        ));
        let mut none = info(&[]);
        none.binhost = false;
        assert!(matches!(bin_status(&none, &set(&[])), BinStatus::Unused));
    }
}
