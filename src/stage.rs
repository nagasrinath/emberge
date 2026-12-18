//! Staged changes, the config files emberge owns, and applying them.
//!
//! emberge only ever writes its own files. Their names start with "zz-" so
//! Portage reads them last and they win over the other files in the directory.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

/// The name of emberge's file in each package.* directory
pub const OWN_NAME: &str = "zz-emberge";
/// The package.* directories emberge keeps a file in
pub const DIRS: [&str; 6] = [
    "package.use",
    "package.accept_keywords",
    "package.mask",
    "package.unmask",
    "package.license",
    "package.env",
];

/// A per-package build setting: an env file emberge writes in
/// /etc/portage/env, named emberge-<name>.conf, and lists in package.env
pub struct Preset {
    pub name: &'static str,
    pub label: &'static str,
    pub desc: &'static str,
    pub text: &'static str,
}

pub const PRESETS: &[Preset] = &[
    Preset {
        name: "jobs-2",
        label: "2 build jobs",
        desc: "for big packages that run out of memory with the usual number of jobs",
        text: "MAKEOPTS=\"-j2\"\n",
    },
    Preset {
        name: "no-lto",
        label: "no link-time optimisation",
        desc: "for packages that fail to build or misbehave with -flto",
        text: "CFLAGS=\"${CFLAGS} -fno-lto\"\nCXXFLAGS=\"${CXXFLAGS} -fno-lto\"\nFCFLAGS=\"${FCFLAGS} -fno-lto\"\nFFLAGS=\"${FFLAGS} -fno-lto\"\nLDFLAGS=\"${LDFLAGS} -fno-lto\"\n",
    },
    Preset {
        name: "clang",
        label: "build with Clang",
        desc: "CC=clang and the LLVM tools (needs llvm-core/clang)",
        text: "CC=\"clang\"\nCXX=\"clang++\"\nAR=\"llvm-ar\"\nNM=\"llvm-nm\"\nRANLIB=\"llvm-ranlib\"\n",
    },
    Preset {
        name: "gcc",
        label: "build with GCC",
        desc: "for packages that fail with Clang when it is the default",
        text: "CC=\"gcc\"\nCXX=\"g++\"\nAR=\"gcc-ar\"\nNM=\"gcc-nm\"\nRANLIB=\"gcc-ranlib\"\n",
    },
    Preset {
        name: "debug",
        label: "debugging symbols",
        desc: "-ggdb3, kept apart in /usr/lib/debug (for backtraces and gdb)",
        text: "CFLAGS=\"${CFLAGS} -ggdb3\"\nCXXFLAGS=\"${CXXFLAGS} -ggdb3\"\nFEATURES=\"${FEATURES} splitdebug compressdebug\"\n",
    },
    Preset {
        name: "on-disk",
        label: "build on disk",
        desc: "in /var/tmp/notmpfs instead of a tmpfs, for builds too big for memory",
        text: "PORTAGE_TMPDIR=\"/var/tmp/notmpfs\"\n",
    },
];

/// The env file of a preset
pub fn preset_file(name: &str) -> String {
    format!("emberge-{name}.conf")
}
pub const USE_FILE: &str = "/etc/portage/package.use/zz-emberge";
/// The same files under the project's first name: read, and replaced by the
/// new ones at the next apply
pub const LEGACY_FILES: [&str; 2] = [
    "/etc/portage/package.use/zz-gentoo-tui",
    "/etc/portage/package.accept_keywords/zz-gentoo-tui",
];

/// The old-name files still on the system
pub fn legacy_present() -> Vec<&'static str> {
    LEGACY_FILES
        .into_iter()
        .filter(|p| Path::new(p).exists())
        .collect()
}
const HEADER: &str = "# Managed by emberge: changes made here are kept, comments are not.\n";

/// emberge's file in a package.* directory
pub fn own_path(dir: &str) -> String {
    format!("/etc/portage/{dir}/{OWN_NAME}")
}

/// What emberge sets in its files
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Overrides {
    /// package -> flag -> on/off
    pub use_flags: BTreeMap<String, BTreeMap<String, bool>>,
    /// packages accepted in testing (~arch)
    pub keywords: BTreeSet<String>,
    /// Masked atoms: "=cat/pkg-1.2" or ">=cat/pkg-1.2"
    pub mask: BTreeSet<String>,
    /// Unmasked atoms (versions masked by a repository or the profile)
    pub unmask: BTreeSet<String>,
    /// package -> licenses accepted for it
    pub licenses: BTreeMap<String, BTreeSet<String>>,
    /// package -> build presets (package.env)
    pub env: BTreeMap<String, BTreeSet<String>>,
}

/// One of emberge's files, as it is and as it would be written
#[derive(Debug, Clone)]
pub struct OwnFile {
    pub dir: &'static str,
    /// zz-emberge, or an env file's name
    pub name: String,
    pub old: String,
    pub new: String,
}

impl OwnFile {
    pub fn path(&self) -> String {
        format!("/etc/portage/{}/{}", self.dir, self.name)
    }
}

/// cat/pkg of an atom such as ">=cat/pkg-1.2" or "cat/pkg"
pub fn atom_cp(atom: &str) -> String {
    let bare = atom.trim_start_matches(['<', '>', '=', '~']);
    crate::history::cp_of(bare).unwrap_or(bare).to_owned()
}

impl Overrides {
    pub fn load() -> Self {
        let read = |path: &str| fs::read_to_string(path).unwrap_or_default();
        // The old files first: what the new ones say about a flag wins
        let mut use_flags = parse_use(&read(LEGACY_FILES[0]));
        for (atom, flags) in parse_use(&read(USE_FILE)) {
            use_flags.entry(atom).or_default().extend(flags);
        }
        let mut keywords = parse_keywords(&read(LEGACY_FILES[1]));
        keywords.extend(parse_keywords(&read(&own_path("package.accept_keywords"))));
        Self {
            use_flags,
            keywords,
            mask: parse_keywords(&read(&own_path("package.mask"))),
            unmask: parse_keywords(&read(&own_path("package.unmask"))),
            licenses: parse_licenses(&read(&own_path("package.license"))),
            env: parse_env(&read(&own_path("package.env"))),
        }
    }

    /// The text of emberge's file in `dir`
    pub fn text(&self, dir: &str, arch: &str) -> String {
        match dir {
            "package.use" => self.use_text(),
            "package.accept_keywords" => self.keywords_text(arch),
            "package.mask" => lines(self.mask.iter().cloned()),
            "package.unmask" => lines(self.unmask.iter().cloned()),
            "package.env" => lines(self.env.iter().filter(|(_, p)| !p.is_empty()).map(
                |(cp, p)| {
                    let files: Vec<String> = p.iter().map(|n| preset_file(n)).collect();
                    format!("{cp} {}", files.join(" "))
                },
            )),
            "package.license" => lines(self.licenses.iter().filter(|(_, l)| !l.is_empty()).map(
                |(cp, l)| format!("{cp} {}", l.iter().cloned().collect::<Vec<_>>().join(" ")),
            )),
            _ => String::from(HEADER),
        }
    }

    /// Every file of emberge's, from `saved` to `self`
    pub fn files(&self, saved: &Overrides, arch: &str) -> Vec<OwnFile> {
        let mut files: Vec<OwnFile> = DIRS
            .iter()
            .map(|&dir| OwnFile {
                dir,
                name: OWN_NAME.to_owned(),
                old: saved.text(dir, arch),
                new: self.text(dir, arch),
            })
            .collect();
        // The env file of every preset in use, as emberge writes it (one
        // edited by hand is put back); unused ones stay as they are
        let used: BTreeSet<&str> = self.env.values().flatten().map(String::as_str).collect();
        for preset in PRESETS.iter().filter(|p| used.contains(p.name)) {
            let name = preset_file(preset.name);
            let old = fs::read_to_string(format!("/etc/portage/env/{name}")).unwrap_or_default();
            files.push(OwnFile {
                dir: "env",
                name,
                old,
                new: format!("{HEADER}{}", preset.text),
            });
        }
        files
    }

    pub fn use_text(&self) -> String {
        let mut s = String::from(HEADER);
        for (atom, flags) in &self.use_flags {
            if flags.is_empty() {
                continue;
            }
            s.push_str(atom);
            for (flag, on) in flags {
                s.push(' ');
                if !on {
                    s.push('-');
                }
                s.push_str(flag);
            }
            s.push('\n');
        }
        s
    }

    pub fn keywords_text(&self, arch: &str) -> String {
        let mut s = String::from(HEADER);
        for atom in &self.keywords {
            s.push_str(&format!("{atom} ~{arch}\n"));
        }
        s
    }
}

fn lines(entries: impl Iterator<Item = String>) -> String {
    let mut s = String::from(HEADER);
    for e in entries {
        s.push_str(&e);
        s.push('\n');
    }
    s
}

/// package.env lines naming emberge's env files: cat/pkg emberge-x.conf ...
fn parse_env(text: &str) -> BTreeMap<String, BTreeSet<String>> {
    let mut map: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for line in content_lines(text) {
        let mut tokens = line.split_whitespace();
        let Some(atom) = tokens.next() else { continue };
        for file in tokens {
            if let Some(name) = file
                .strip_prefix("emberge-")
                .and_then(|n| n.strip_suffix(".conf"))
            {
                map.entry(atom.to_owned())
                    .or_default()
                    .insert(name.to_owned());
            }
        }
    }
    map
}

fn parse_licenses(text: &str) -> BTreeMap<String, BTreeSet<String>> {
    let mut map: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for line in content_lines(text) {
        let mut tokens = line.split_whitespace();
        let Some(atom) = tokens.next() else { continue };
        map.entry(atom.to_owned())
            .or_default()
            .extend(tokens.map(str::to_owned));
    }
    map
}

fn content_lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .map(|l| l.split('#').next().unwrap_or("").trim())
        .filter(|l| !l.is_empty())
}

fn parse_use(text: &str) -> BTreeMap<String, BTreeMap<String, bool>> {
    let mut map: BTreeMap<String, BTreeMap<String, bool>> = BTreeMap::new();
    for line in content_lines(text) {
        let mut tokens = line.split_whitespace();
        let Some(atom) = tokens.next() else { continue };
        for token in tokens {
            // "VIDEO_CARDS: ..." syntax is not written by emberge
            if token.ends_with(':') {
                break;
            }
            let (name, on) = match token.strip_prefix('-') {
                Some(name) => (name, false),
                None => (token, true),
            };
            map.entry(atom.to_owned())
                .or_default()
                .insert(name.to_owned(), on);
        }
    }
    map
}

fn parse_keywords(text: &str) -> BTreeSet<String> {
    content_lines(text)
        .filter_map(|l| l.split_whitespace().next())
        .map(str::to_owned)
        .collect()
}

/// What "apply" does: rewrite emberge's files, then run emerge
#[derive(Debug, Clone)]
pub struct Plan {
    /// emberge's files in the package.* directories
    pub files: Vec<OwnFile>,
    /// Installed and added to the world set
    pub install: Vec<String>,
    /// Installed packages whose USE flags changed, rebuilt with --oneshot
    pub rebuild: Vec<String>,
    /// Removed from the world set and uninstalled, if nothing needs them
    pub remove: Vec<String>,
    /// Update the whole system: emerge --update --deep --newuse @world
    pub update_world: bool,
    /// Remove every package nothing needs: emerge --depclean
    pub depclean: bool,
    /// make.conf as read, and as it would be written
    pub make_conf_old: String,
    pub make_conf_new: String,
    /// The profile to switch to (as eselect profile names it)
    pub profile: Option<String>,
    /// Old-name files to replace with the new ones
    pub legacy: Vec<String>,
    /// Overlays to enable with eselect repository (and sync), and to disable
    pub repo_enable: Vec<String>,
    pub repo_disable: Vec<String>,
}

impl Plan {
    /// Whether any of emberge's package.* files change
    pub fn files_change(&self) -> bool {
        self.files.iter().any(|f| f.old != f.new)
    }

    /// Whether make.conf or the profile change
    pub fn globals_change(&self) -> bool {
        self.make_conf_old != self.make_conf_new || self.profile.is_some()
    }

    /// Whether those changes alter what packages are built with
    pub fn globals_rebuild(&self) -> bool {
        self.profile.is_some()
            || crate::settings::needs_update(&self.make_conf_old, &self.make_conf_new)
    }
}

/// The arguments of the install step (preview and real run), if there is one
pub fn install_args(plan: &Plan) -> Option<Vec<String>> {
    let mut args = Vec::new();
    if plan.update_world {
        // --newuse also rebuilds the installed packages whose flags changed
        args.extend(["--update", "--deep", "--newuse", "@world"].map(String::from));
        args.extend(plan.install.iter().cloned());
    } else if !plan.install.is_empty() || !plan.rebuild.is_empty() {
        args.extend(plan.install.iter().cloned());
        args.extend(plan.rebuild.iter().cloned());
    } else {
        return None;
    }
    Some(args)
}

fn in_path(tool: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|dir| dir.join(tool).is_file()))
        .unwrap_or(false)
}

fn is_root() -> bool {
    fs::metadata("/proc/self")
        .map(|m| m.uid() == 0)
        .unwrap_or(false)
}

/// The command that runs things as root: none when already root
pub fn privilege_prefix() -> Result<Option<&'static str>> {
    if is_root() {
        return Ok(None);
    }
    for tool in ["sudo", "doas"] {
        if in_path(tool) {
            return Ok(Some(tool));
        }
    }
    bail!("neither sudo nor doas was found; run emberge as root")
}

/// Single-quoted for sh
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// A private directory for this run (staged files, the preview's config)
pub fn work_dir() -> Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("emberge-{}", std::process::id()));
    fs::create_dir_all(&dir).with_context(|| format!("could not create {}", dir.display()))?;
    Ok(dir)
}

/// The shell script that applies a plan as root: install emberge's files,
/// run emerge, then remove `removable` (the packages the preview found that
/// nothing needs), then, with `cleanup`, run a full depclean. `ask` keeps
/// emerge's own question.
/// Where the files emberge replaces are kept, one folder per apply
pub const BACKUP_DIR: &str = "/var/lib/emberge/backup";

/// One backup: the files of /etc kept before an apply replaced them
#[derive(Debug, Clone)]
pub struct Backup {
    /// The folder's name: the date and time of the apply
    pub name: String,
    /// The files, as their paths on the system (/etc/portage/...)
    pub files: Vec<String>,
}

/// The backups, newest first
pub fn backups(root: &Path) -> Vec<Backup> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(base, &path, out);
            } else if let Ok(rel) = path.strip_prefix(base) {
                out.push(format!("/{}", rel.display()));
            }
        }
    }
    let mut list: Vec<Backup> = fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| {
            let mut files = Vec::new();
            walk(&e.path(), &e.path(), &mut files);
            files.sort();
            Backup {
                name: e.file_name().to_string_lossy().into_owned(),
                files,
            }
        })
        .filter(|b| !b.files.is_empty())
        .collect();
    list.sort_by(|a, b| b.name.cmp(&a.name));
    list
}

/// Puts a backup's files back, keeping the ones they replace in a new
/// backup first (so a restore can be undone too)
pub fn restore_script(backup: &Backup) -> String {
    let from = format!("{BACKUP_DIR}/{}", backup.name);
    let mut lines = vec![
        "set -e".to_owned(),
        format!("B={}/$(date +%Y%m%d-%H%M%S)", sh_quote(BACKUP_DIR)),
        "echo \">>> The files it replaces are kept in $B\"".to_owned(),
    ];
    for file in &backup.files {
        let q = sh_quote(file);
        let src = sh_quote(&format!("{from}{file}"));
        lines.push(format!(
            "if [ -e {q} ]; then mkdir -p \"$B$(dirname {q})\" && cp -a {q} \"$B\"{q}; fi"
        ));
        lines.push(format!("mkdir -p \"$(dirname {q})\" && cp -a {src} {q}"));
        lines.push(format!(
            "echo {}",
            sh_quote(&format!(">>> Restored {file}"))
        ));
    }
    lines.join("\n")
}

pub fn script(plan: &Plan, removable: &[String], cleanup: bool, ask: bool) -> Result<String> {
    let dir = work_dir()?;
    let mut lines = vec!["set -e".to_owned()];
    // Every file is copied here before it is replaced, so any apply can be
    // undone by hand
    let mut backed_up = false;
    let mut backup = |lines: &mut Vec<String>, dest: &str| {
        if !backed_up {
            lines.push(format!("B={}/$(date +%Y%m%d-%H%M%S)", sh_quote(BACKUP_DIR)));
            lines.push("echo \">>> The files it replaces are kept in $B\"".to_owned());
            backed_up = true;
        }
        let q = sh_quote(dest);
        lines.push(format!(
            "if [ -e {q} ]; then mkdir -p \"$B$(dirname {q})\" && cp -a {q} \"$B\"{q}; fi"
        ));
    };
    for file in &plan.files {
        // Moving from the old-name files writes the new ones in any case
        let migrating = !plan.legacy.is_empty()
            && matches!(file.dir, "package.use" | "package.accept_keywords");
        if file.old == file.new && !migrating {
            continue;
        }
        let dest = file.path();
        let new = &file.new;
        let name = format!("{}-{}", file.dir, file.name);
        let parent = Path::new(&dest).parent().context("bad path")?;
        if parent.exists() && !parent.is_dir() {
            bail!(
                "{} is a file. emberge needs it to be a directory: move the file to {}/main and try again",
                parent.display(),
                parent.display()
            );
        }
        let staged = dir.join(name);
        fs::write(&staged, new).with_context(|| format!("could not write {}", staged.display()))?;
        backup(&mut lines, &dest);
        lines.push(format!(
            "install -D -m 0644 {} {}",
            sh_quote(&staged.to_string_lossy()),
            sh_quote(&dest)
        ));
        lines.push(format!("echo {}", sh_quote(&format!(">>> Wrote {dest}"))));
        if file.name == preset_file("on-disk") {
            // Where that preset builds
            lines.push("install -d -m 0775 -o portage -g portage /var/tmp/notmpfs".to_owned());
        }
    }
    if !plan.legacy.is_empty() {
        let files: Vec<String> = plan.legacy.iter().map(|p| sh_quote(p)).collect();
        lines.push(format!("rm -f {}", files.join(" ")));
        lines.push("echo '>>> Moved the settings of zz-gentoo-tui to zz-emberge'".to_owned());
    }
    if plan.make_conf_old != plan.make_conf_new {
        let real = Path::new(crate::settings::MAKE_CONF);
        if real.is_dir() {
            bail!(
                "{} is a directory: emberge only edits a make.conf file",
                real.display()
            );
        }
        let now = fs::read_to_string(real).unwrap_or_default();
        if now != plan.make_conf_old {
            bail!(
                "{} changed since emberge read it: restart emberge and make the change again",
                real.display()
            );
        }
        let staged = dir.join("make.conf");
        fs::write(&staged, &plan.make_conf_new)
            .with_context(|| format!("could not write {}", staged.display()))?;
        backup(&mut lines, crate::settings::MAKE_CONF);
        let dest = sh_quote(crate::settings::MAKE_CONF);
        let bak = sh_quote(&format!("{}.emberge.bak", crate::settings::MAKE_CONF));
        lines.push(format!("cp -a {dest} {bak}"));
        lines.push(format!(
            "install -m 0644 {} {dest}",
            sh_quote(&staged.to_string_lossy())
        ));
        lines.push(format!(
            "echo {}",
            sh_quote(&format!(
                ">>> Wrote {} (the old one is {}.emberge.bak)",
                crate::settings::MAKE_CONF,
                crate::settings::MAKE_CONF
            ))
        ));
    }
    if let Some(profile) = &plan.profile {
        lines.push(format!("eselect profile set {}", sh_quote(profile)));
        lines.push(format!(
            "echo {}",
            sh_quote(&format!(">>> Profile set to {profile}"))
        ));
    }
    let ask = if ask { " --ask" } else { "" };
    let quoted = |atoms: &[String]| {
        atoms
            .iter()
            .map(|a| sh_quote(a))
            .collect::<Vec<_>>()
            .join(" ")
    };
    // New overlays first, synced, so what is installed next can come from them
    if !plan.repo_enable.is_empty() {
        lines.push(format!(
            "eselect repository enable {}",
            quoted(&plan.repo_enable)
        ));
        for repo in &plan.repo_enable {
            lines.push(format!("emaint sync --repo {}", sh_quote(repo)));
        }
    }
    if plan.update_world {
        let mut args = vec![
            "--update".to_owned(),
            "--deep".into(),
            "--newuse".into(),
            "@world".into(),
        ];
        args.extend(plan.install.iter().cloned());
        lines.push(format!("emerge --verbose{ask} {}", quoted(&args)));
    } else {
        if !plan.install.is_empty() {
            lines.push(format!("emerge --verbose{ask} {}", quoted(&plan.install)));
        }
        if !plan.rebuild.is_empty() {
            lines.push(format!(
                "emerge --verbose --oneshot{ask} {}",
                quoted(&plan.rebuild)
            ));
        }
    }
    if !removable.is_empty() {
        // Out of the world set first, or depclean keeps them
        lines.push(format!("emerge --deselect {}", quoted(removable)));
        lines.push(format!("emerge --depclean{ask} {}", quoted(removable)));
    }
    if cleanup {
        lines.push(format!("emerge --depclean{ask}"));
    }
    if !plan.repo_disable.is_empty() {
        // Its files stay in place: eselect repository remove would delete them
        lines.push(format!(
            "eselect repository disable {}",
            quoted(&plan.repo_disable)
        ));
    }
    Ok(lines.join("\n") + "\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn use_file_round_trips() {
        let text = "# comment\napp-misc/foo bar -baz # trailing\nmedia-video/obs-studio  -jack\n";
        let mut o = Overrides {
            use_flags: parse_use(text),
            ..Default::default()
        };
        assert!(o.use_flags["app-misc/foo"]["bar"]);
        assert!(!o.use_flags["app-misc/foo"]["baz"]);
        o.use_flags.insert("x/empty".into(), BTreeMap::new());
        let again = parse_use(&o.use_text());
        assert_eq!(again, parse_use(text));
    }

    #[test]
    fn expand_syntax_is_ignored() {
        let map = parse_use("x/y CPU_FLAGS_X86: avx sse\n");
        assert!(map.is_empty());
    }

    fn plan() -> Plan {
        let none = Overrides::default();
        Plan {
            files: none.files(&none, "amd64"),
            install: vec!["app-editors/neovim".into()],
            rebuild: vec!["net-p2p/transmission".into()],
            remove: vec!["sys-process/htop".into()],
            update_world: false,
            depclean: false,
            make_conf_old: String::new(),
            make_conf_new: String::new(),
            profile: None,
            legacy: Vec::new(),
            repo_enable: Vec::new(),
            repo_disable: Vec::new(),
        }
    }

    #[test]
    fn script_installs_rebuilds_and_removes() {
        let s = script(&plan(), &["sys-process/htop".to_owned()], false, false).unwrap();
        assert!(s.contains("emerge --verbose 'app-editors/neovim'\n"));
        assert!(s.contains("emerge --verbose --oneshot 'net-p2p/transmission'\n"));
        assert!(s.contains(
            "emerge --deselect 'sys-process/htop'\nemerge --depclean 'sys-process/htop'\n"
        ));
        assert!(
            !s.contains("install -D"),
            "no file changes, no files written"
        );
    }

    #[test]
    fn world_update_replaces_the_separate_steps() {
        let mut p = plan();
        p.update_world = true;
        let s = script(&p, &[], false, false).unwrap();
        assert!(s.contains(
            "emerge --verbose '--update' '--deep' '--newuse' '@world' 'app-editors/neovim'"
        ));
        assert!(!s.contains("--oneshot") && !s.contains("depclean"));
        assert_eq!(install_args(&p).unwrap().len(), 5);
    }

    #[test]
    fn profile_switch() {
        let mut p = plan();
        p.profile = Some("default/linux/amd64/23.0/desktop/plasma".into());
        p.update_world = true;
        let s = script(&p, &[], false, false).unwrap();
        let set = s
            .find("eselect profile set 'default/linux/amd64/23.0/desktop/plasma'")
            .unwrap();
        assert!(
            set < s.find("@world").unwrap(),
            "the profile changes before the update"
        );
    }

    #[test]
    fn moves_old_files() {
        let mut p = plan();
        p.legacy = LEGACY_FILES.map(String::from).to_vec();
        let s = script(&p, &[], false, false).unwrap();
        let write = s.find("package.use/zz-emberge").unwrap();
        let remove = s
            .find("rm -f '/etc/portage/package.use/zz-gentoo-tui'")
            .unwrap();
        assert!(write < remove, "the new files exist before the old ones go");
        assert!(s.contains("package.accept_keywords/zz-emberge"));
    }

    #[test]
    fn masks_unmasks_and_licenses() {
        let saved = Overrides::default();
        let mut o = saved.clone();
        o.mask.insert(">=www-client/firefox-162.0".into());
        o.unmask.insert("=dev-python/seaborn-0.13.2".into());
        o.licenses.insert(
            "www-client/google-chrome".into(),
            ["google-chrome".to_owned()].into(),
        );
        let files = o.files(&saved, "amd64");
        let mask = files.iter().find(|f| f.dir == "package.mask").unwrap();
        assert!(mask.new.ends_with(">=www-client/firefox-162.0\n"));
        assert_eq!(parse_keywords(&mask.new), o.mask);
        let lic = files.iter().find(|f| f.dir == "package.license").unwrap();
        assert!(lic.new.contains("www-client/google-chrome google-chrome\n"));
        assert_eq!(parse_licenses(&lic.new), o.licenses);
        let mut p = plan();
        p.files = files;
        let s = script(&p, &[], false, false).unwrap();
        assert!(s.contains("'/etc/portage/package.mask/zz-emberge'"));
        assert!(s.contains("'/etc/portage/package.license/zz-emberge'"));
        assert!(
            !s.contains("package.use/zz-emberge"),
            "unchanged files are not written"
        );
        assert_eq!(atom_cp(">=www-client/firefox-162.0"), "www-client/firefox");
        assert_eq!(atom_cp("=dev-python/seaborn-0.13.2"), "dev-python/seaborn");
    }

    #[test]
    fn overlays_are_enabled_first_and_disabled_last() {
        let mut p = plan();
        p.repo_enable = vec!["guru".into()];
        p.repo_disable = vec!["kde".into()];
        let s = script(&p, &[], false, false).unwrap();
        let enable = s
            .find("eselect repository enable 'guru'\nemaint sync --repo 'guru'")
            .unwrap();
        let disable = s.find("eselect repository disable 'kde'").unwrap();
        let emerge = s.find("emerge --verbose 'app-editors/neovim'").unwrap();
        assert!(enable < emerge && emerge < disable);
    }

    #[test]
    fn restores_a_backup() {
        let root = std::env::temp_dir().join(format!("emberge-test-{}", std::process::id()));
        let dir = root.join("20261218-090000/etc/portage/package.use");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("zz-emberge"), "a/b x\n").unwrap();
        fs::create_dir_all(root.join("20261217-080000")).unwrap();
        let list = backups(&root);
        fs::remove_dir_all(&root).unwrap();
        // The empty one is left out
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].files, ["/etc/portage/package.use/zz-emberge"]);
        let s = restore_script(&list[0]);
        assert!(s.contains(
            "cp -a '/var/lib/emberge/backup/20261218-090000/etc/portage/package.use/zz-emberge' '/etc/portage/package.use/zz-emberge'"
        ));
        // What is there now is kept first
        let keep = s
            .find("cp -a '/etc/portage/package.use/zz-emberge' \"$B\"")
            .unwrap();
        assert!(keep < s.find(">>> Restored").unwrap());
        let check = std::process::Command::new("sh")
            .args(["-n", "-c", &s])
            .status()
            .unwrap();
        assert!(check.success());
    }

    #[test]
    fn package_env_presets() {
        let mut o = Overrides::default();
        o.env
            .entry("www-client/chromium".into())
            .or_default()
            .extend(["jobs-2".to_owned(), "on-disk".to_owned()]);
        let text = o.text("package.env", "amd64");
        assert!(text.contains("www-client/chromium emberge-jobs-2.conf emberge-on-disk.conf"));
        assert_eq!(parse_env(&text), o.env);
        let files = o.files(&Overrides::default(), "amd64");
        let env: Vec<String> = files
            .iter()
            .filter(|f| f.dir == "env")
            .map(|f| f.path())
            .collect();
        assert_eq!(
            env,
            [
                "/etc/portage/env/emberge-jobs-2.conf",
                "/etc/portage/env/emberge-on-disk.conf"
            ]
        );
        let mut p = plan();
        p.files = files;
        let s = script(&p, &[], false, false).unwrap();
        assert!(s.contains("install -d -m 0775 -o portage -g portage /var/tmp/notmpfs"));
        assert!(s.contains("'/etc/portage/package.env/zz-emberge'"));
    }

    #[test]
    fn backs_up_before_writing() {
        let mut p = plan();
        p.files = vec![OwnFile {
            dir: "package.use",
            name: OWN_NAME.to_owned(),
            old: String::new(),
            new: "app-editors/neovim lua\n".into(),
        }];
        let s = script(&p, &[], false, false).unwrap();
        let backup = s
            .find("cp -a '/etc/portage/package.use/zz-emberge'")
            .unwrap();
        let write = s.find("install -D -m 0644").unwrap();
        assert!(s.contains("B='/var/lib/emberge/backup'/$(date"));
        assert!(backup < write);
        // It is valid shell
        let ok = std::process::Command::new("sh")
            .args(["-n", "-c", &s])
            .status()
            .unwrap()
            .success();
        assert!(ok, "{s}");
    }

    #[test]
    fn quoting() {
        assert_eq!(sh_quote("it's"), r"'it'\''s'");
    }

    #[test]
    fn keywords_round_trip() {
        let o = Overrides {
            keywords: ["a/b".to_owned(), "c/d".to_owned()].into(),
            ..Default::default()
        };
        assert_eq!(parse_keywords(&o.keywords_text("amd64")), o.keywords);
        assert!(o.keywords_text("amd64").contains("a/b ~amd64\n"));
    }
}
