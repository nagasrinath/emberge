//! Application state and key handling.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;
use ratatui::crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
    MouseEventKind,
};
use ratatui::layout::{Position, Rect};
use ratatui::widgets::{ListState, TableState};
use ratatui::DefaultTerminal;
use serde::{Deserialize, Serialize};

use crate::history::History;
use crate::news::{self, NewsItem};
use crate::portage::{Bridge, Flag, PkgEntry, PkgInfo, Response};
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

pub struct PreviewView {
    pub plan: Plan,
    pub preview: Option<Preview>,
    rx: Option<Receiver<Preview>>,
    pub started: Instant,
    pub scroll: u16,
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
    pub installed_only: bool,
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
            installed_only: false,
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
        self.advisories = None;
        self.advisories_rx = Some(rx);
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
        while !self.quit {
            self.tick();
            terminal.draw(|f| ui::draw(f, self))?;
            if event::poll(Duration::from_millis(40))? {
                match event::read()? {
                    Event::Key(key) if key.kind == KeyEventKind::Press => self.on_key(key)?,
                    Event::Mouse(mouse) => self.on_mouse(mouse),
                    _ => {}
                }
            }
        }
        Ok(())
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

    fn tick(&mut self) {
        match &mut self.mode {
            Mode::Preview(view) => {
                if let Some(preview) = view.rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
                    view.preview = Some(preview);
                    view.rx = None;
                }
            }
            Mode::Running(runner) => runner.poll(),
            _ => {}
        }
        if let Some(result) = self
            .advisories_rx
            .as_ref()
            .and_then(|rx| rx.try_recv().ok())
        {
            self.advisories = Some(result);
            self.advisories_rx = None;
            self.sec_sel = self.sec_sel.min(self.affecting().saturating_sub(1));
        }
        while let Ok(response) = self.bridge.responses.try_recv() {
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
                Response::Info(info) => {
                    self.in_flight.remove(&info.cp);
                    self.cache.insert(info.cp.clone(), info);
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
            return;
        }
        if let Some(cp) = self.current_cp().map(str::to_owned) {
            if self.request(&cp) {
                return;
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
    }

    fn refilter(&mut self, keep: Option<String>) {
        let query = self.query.to_lowercase();
        let mut scored: Vec<(u8, usize)> = self
            .packages
            .iter()
            .enumerate()
            .filter(|(_, p)| !self.installed_only || p.installed)
            .filter_map(|(i, p)| score(&p.cp, &self.haystack[i], &query).map(|s| (s, i)))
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

    fn checkpoint(&mut self) {
        self.history.push(Snapshot {
            pending: self.pending.clone(),
            queue: self.queue.clone(),
            remove: self.remove.clone(),
            update_world: self.update_world,
            depclean: self.depclean,
            make_conf: self.make_conf.clone(),
            profile_new: self.profile_new.clone(),
            repo_enable: self.repo_enable.clone(),
            repo_disable: self.repo_disable.clone(),
        });
        if self.history.len() > UNDO_LIMIT {
            self.history.remove(0);
        }
    }

    fn undo(&mut self) {
        match self.history.pop() {
            Some(s) => {
                self.pending = s.pending;
                self.queue = s.queue;
                self.remove = s.remove;
                self.update_world = s.update_world;
                self.depclean = s.depclean;
                self.make_conf = s.make_conf;
                self.profile_new = s.profile_new;
                self.repo_enable = s.repo_enable;
                self.repo_disable = s.repo_disable;
                self.message = "Undone".into();
            }
            None => self.message = "Nothing to undo".into(),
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
            plan,
            preview: None,
            rx: Some(rx),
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
        self.build_times = History::load().ok();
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

    fn on_key(&mut self, key: KeyEvent) -> Result<()> {
        // The pane gets every key while the script runs, Ctrl-C included
        if let Mode::Running(runner) = &mut self.mode {
            match key.code {
                KeyCode::PageUp => runner.scroll_by(10),
                KeyCode::PageDown => runner.scroll_by(-10),
                KeyCode::Enter | KeyCode::Esc | KeyCode::Char('q') if runner.finished.is_some() => {
                    self.finish_run()?
                }
                _ if runner.finished.is_none() => runner.send_key(key),
                _ => {}
            }
            return Ok(());
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('c') {
            self.quit = true;
            return Ok(());
        }
        self.message.clear();
        match &mut self.mode {
            Mode::Help => {
                self.mode = Mode::Normal;
                return Ok(());
            }
            Mode::Preview(view) => {
                match key.code {
                    KeyCode::Char('y') | KeyCode::Enter => match &view.preview {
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
                    KeyCode::Char('n') | KeyCode::Char('q') | KeyCode::Esc => self.close_preview(),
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
            Mode::Running(_) | Mode::Normal => {}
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
            // Readline: Ctrl-U clears the line, Ctrl-W deletes the last word
            KeyCode::Char('u') if ctrl => {
                self.query.clear();
                self.refilter(None);
            }
            KeyCode::Char('w') if ctrl => {
                let kept = self.query.trim_end().rfind(' ').map_or(0, |i| i + 1);
                self.query.truncate(kept);
                self.refilter(None);
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.query.push(c);
                self.refilter(None);
            }
            KeyCode::Backspace => {
                self.query.pop();
                self.refilter(None);
            }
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
                self.mode = Mode::Help;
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

            KeyCode::Char('v') => {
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
            KeyCode::Char('I') => {
                self.installed_only = !self.installed_only;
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

    fn key_news(&mut self, key: KeyEvent) {
        let last = self.news.len().saturating_sub(1);
        match key.code {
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
            KeyCode::Esc | KeyCode::Char('c') | KeyCode::Char('q') => self.mode = Mode::Normal,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
