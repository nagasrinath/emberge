//! The preview before applying: what emerge would do with the staged changes.
//!
//! emerge --pretend runs as the user against a private copy of the
//! configuration: /etc/portage is linked entry by entry, and emberge's two
//! files are replaced by the staged versions. Nothing on the system changes.

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result};

use crate::stage::{self, Plan};

const OWN_FILE: &str = stage::OWN_NAME;
/// The project's first name: its files are replaced by the staged ones
const LEGACY_FILE: &str = "zz-gentoo-tui";

/// One line of emerge's plan: "[binary  N    ] cat/pkg-1.0::gentoo  USE=..."
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// "ebuild" (compiled), "binary" (prebuilt), "blocks", "uninstall", ...
    pub kind: String,
    /// emerge's letters: N new, S new slot, U upgrade, D downgrade, R reinstall
    pub letters: String,
    pub package: String,
    /// The version it replaces, for upgrades and downgrades
    pub replaces: Option<String>,
    /// USE="..." and the like, as emerge shows them (* = changed)
    pub details: String,
    pub size: String,
}

impl Entry {
    /// (cat/pkg-1.0, repository) when it is compiled from an ebuild of an
    /// overlay, which Gentoo's developers have not reviewed
    pub fn overlay_build(&self) -> Option<(&str, &str)> {
        if self.kind != "ebuild" {
            return None;
        }
        let (cpv, repo) = self.package.split_once("::")?;
        (repo != "gentoo").then_some((cpv, repo))
    }

    pub fn action(&self) -> &'static str {
        let l = &self.letters;
        if self.kind == "blocks" {
            "blocker"
        } else if self.kind == "uninstall" {
            "remove"
        } else if l.contains('N') && l.contains('S') {
            "new slot"
        } else if l.contains('N') {
            "new"
        } else if l.contains('D') {
            // emerge marks a downgrade "UD"
            "downgrade"
        } else if l.contains('U') {
            "upgrade"
        } else if l.contains('R') || l.contains('r') {
            "reinstall"
        } else {
            ""
        }
    }

    /// The package without what rarely matters: the gentoo repository, slot
    /// 0 and subslots, binary build numbers
    pub fn short_name(&self) -> String {
        let (base, repo) = self.package.split_once("::").unwrap_or((&self.package, ""));
        let (cpv, slot) = base.split_once(':').unwrap_or((base, ""));
        let slot = slot.split('/').next().unwrap_or("");
        let mut name = cpv.to_owned();
        // A binary's build number: a last "-N" that is not a revision ("-rN")
        if self.prebuilt() {
            if let Some((rest, build)) = name.rsplit_once('-') {
                if !build.is_empty() && build.chars().all(|c| c.is_ascii_digit()) {
                    name = rest.to_owned();
                }
            }
        }
        if !slot.is_empty() && slot != "0" {
            name += &format!(":{slot}");
        }
        if !repo.is_empty() && repo != "gentoo" {
            name += &format!("::{repo}");
        }
        name
    }

    /// Whether emerge marked a flag as changed (* or %)
    pub fn use_changed(&self) -> bool {
        self.details.contains('*') || self.details.contains('%')
    }

    /// A -bin package: its ebuild installs the upstream build, nothing compiles
    pub fn upstream(&self) -> bool {
        self.kind == "ebuild"
            && crate::history::cp_of(&self.package).is_some_and(|cp| cp.ends_with("-bin"))
    }

    pub fn compiles(&self) -> bool {
        self.kind == "ebuild" && !self.upstream()
    }

    pub fn prebuilt(&self) -> bool {
        self.kind == "binary"
    }
}

#[derive(Debug, Clone, Default)]
pub struct Preview {
    pub entries: Vec<Entry>,
    /// "Total: 20 packages (18 new, ...), Size of downloads: 15,212 KiB"
    pub summary: String,
    /// emerge's warnings and errors ("!!! ..." and what follows them)
    pub notes: Vec<String>,
    /// emerge accepted the request
    pub ok: bool,
    /// Packages to remove that nothing needs (as cat/pkg)
    pub removable: Vec<String>,
    /// Packages to remove that stay: (package, what needs it)
    pub kept: Vec<(String, Vec<String>)>,
    /// What a full depclean would remove (cat/pkg-version)
    pub cleanup: Vec<String>,
    /// The usual compile time of each entry that compiles, from the log
    pub times: Vec<Option<std::time::Duration>>,
    /// Why there are no estimates, if there are none
    pub history_note: Option<String>,
    /// Where the estimates come from: "emlop" or emberge's own reading of
    /// emerge.log
    pub times_from: &'static str,
    /// Changes emerge says it needs (autounmask), which a key can stage
    pub suggestions: Vec<Suggestion>,
}

/// A change emerge asks for before it can go on
#[derive(Debug, Clone, PartialEq)]
pub enum Suggestion {
    /// Atom, then flags such as "postproc" or "-wayland"
    Use(String, Vec<String>),
    /// Accept testing keywords for an atom
    Keyword(String),
    /// Accept licenses for an atom
    License(String, Vec<String>),
    /// Unmask an atom
    Unmask(String),
}

impl Suggestion {
    pub fn describe(&self) -> String {
        match self {
            Suggestion::Use(atom, flags) => format!("USE  {atom}  {}", flags.join(" ")),
            Suggestion::Keyword(atom) => format!("accept testing  {atom}"),
            Suggestion::License(atom, l) => format!("accept license  {atom}  {}", l.join(" ")),
            Suggestion::Unmask(atom) => format!("unmask  {atom}"),
        }
    }
}

/// Reads emerge's "The following USE changes are necessary to proceed:"
/// blocks (and the keyword, license and mask ones)
pub fn parse_suggestions(output: &str) -> Vec<Suggestion> {
    #[derive(Clone, Copy)]
    enum Kind {
        Use,
        Keyword,
        License,
        Mask,
    }
    let mut out = Vec::new();
    let mut kind = None;
    // "- www-client/google-chrome-159.0::gentoo (masked by: google-chrome
    // license(s))": the newest masked version of what was asked for comes
    // first; what it needs to be installable
    let mut masked_seen = BTreeSet::new();
    for line in output.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("- ") {
            if let Some((cpv, reason)) = rest.split_once(" (masked by: ") {
                let cpv = cpv.split("::").next().unwrap_or(cpv);
                let reason = reason.strip_suffix(')').unwrap_or(reason);
                let cp = crate::history::cp_of(cpv).unwrap_or(cpv).to_owned();
                if masked_seen.insert(cp) {
                    let atom = format!("={cpv}");
                    for why in reason.split(", ") {
                        let s = if let Some(l) = why.strip_suffix(" license(s)") {
                            Suggestion::License(
                                atom.clone(),
                                l.split_whitespace()
                                    .filter(|w| !matches!(*w, "||" | "(" | ")"))
                                    .map(str::to_owned)
                                    .collect(),
                            )
                        } else if why.ends_with(" keyword") {
                            Suggestion::Keyword(atom.clone())
                        } else if why == "package.mask" {
                            Suggestion::Unmask(atom.clone())
                        } else {
                            // missing keyword, EAPI, ...: nothing to stage
                            continue;
                        };
                        if !out.contains(&s) {
                            out.push(s);
                        }
                    }
                }
                continue;
            }
        }
        if t.starts_with("The following ") && t.ends_with("necessary to proceed:") {
            kind = if t.contains(" USE ") {
                Some(Kind::Use)
            } else if t.contains("keyword") {
                Some(Kind::Keyword)
            } else if t.contains("license") {
                Some(Kind::License)
            } else if t.contains("mask") {
                Some(Kind::Mask)
            } else {
                None
            };
            continue;
        }
        let Some(k) = kind else { continue };
        if t.is_empty() {
            // Blocks end at a blank line after their entries
            if out.last().is_some() {
                kind = None;
            }
            continue;
        }
        if t.starts_with('(') || t.starts_with('#') {
            continue;
        }
        let mut words = t.split_whitespace();
        let Some(atom) = words.next() else { continue };
        if !atom.contains('/') {
            kind = None;
            continue;
        }
        let rest: Vec<String> = words.map(str::to_owned).collect();
        let s = match k {
            Kind::Use => Suggestion::Use(atom.to_owned(), rest),
            Kind::Keyword => Suggestion::Keyword(atom.to_owned()),
            Kind::License => Suggestion::License(atom.to_owned(), rest),
            Kind::Mask => Suggestion::Unmask(atom.to_owned()),
        };
        if !out.contains(&s) {
            out.push(s);
        }
    }
    out
}

impl Preview {
    /// (sum of the known compile times, how many compiles have no history)
    pub fn compile_time(&self) -> (std::time::Duration, usize) {
        let mut total = std::time::Duration::ZERO;
        let mut unknown = 0;
        for (e, t) in self.entries.iter().zip(&self.times) {
            if e.compiles() {
                match t {
                    Some(t) => total += *t,
                    None => unknown += 1,
                }
            }
        }
        (total, unknown)
    }
}

/// The packages a full `emerge --pretend --depclean` selects
pub fn parse_cleanup(output: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|l| l.trim().strip_prefix("All selected packages:"))
        .flat_map(|list| list.split_whitespace())
        .map(|cpv| cpv.trim_start_matches('=').to_owned())
        .collect()
}

/// Parses `emerge --pretend --depclean --verbose ATOMS`: which of `asked`
/// would go, and what keeps the others
pub fn parse_depclean(output: &str, asked: &[String]) -> (Vec<String>, Vec<(String, Vec<String>)>) {
    let mut removable = Vec::new();
    let mut kept: Vec<(String, Vec<String>)> = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(list) = trimmed.strip_prefix("All selected packages:") {
            for cpv in list.split_whitespace() {
                let cpv = cpv.trim_start_matches('=');
                if let Some(cp) = asked.iter().find(|cp| cpv.starts_with(&format!("{cp}-"))) {
                    removable.push(cp.clone());
                }
            }
        } else if let Some(pkg) = trimmed.strip_suffix("pulled in by:") {
            kept.push((pkg.trim().to_owned(), Vec::new()));
        } else if line.starts_with("    ") && trimmed.contains(" requires ") {
            if let Some((_, by)) = kept.last_mut() {
                by.push(
                    trimmed
                        .split(" requires ")
                        .next()
                        .unwrap_or(trimmed)
                        .to_owned(),
                );
            }
        }
    }
    (removable, kept)
}

/// Parses `emerge --pretend --verbose --color=n` output
pub fn parse(output: &str) -> (Vec<Entry>, String, Vec<String>) {
    let mut entries = Vec::new();
    let mut summary = String::new();
    let mut notes = Vec::new();
    let mut in_note = false;
    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(entry) = parse_entry(line) {
            entries.push(entry);
            in_note = false;
        } else if trimmed.starts_with("Total:") {
            summary = trimmed.to_owned();
            in_note = false;
        } else if trimmed.starts_with("!!!") {
            notes.push(trimmed.to_owned());
            in_note = true;
        } else if trimmed.is_empty() {
            // A note's details follow it after a blank line, indented
        } else if in_note && (line.starts_with(char::is_whitespace) || trimmed.starts_with("- ")) {
            notes.push(format!("  {trimmed}"));
        } else {
            in_note = false;
        }
    }
    (entries, summary, notes)
}

fn parse_entry(line: &str) -> Option<Entry> {
    let rest = line.strip_prefix('[')?;
    let (inside, after) = rest.split_once(']')?;
    let mut words = inside.split_whitespace();
    let kind = words.next()?.to_owned();
    if !matches!(
        kind.as_str(),
        "ebuild" | "binary" | "blocks" | "uninstall" | "nomerge"
    ) {
        return None;
    }
    let letters: String = words.collect();
    let after = after.trim();
    let (package, mut tail) = after.split_once(char::is_whitespace).unwrap_or((after, ""));
    tail = tail.trim();
    let mut replaces = None;
    if let Some(r) = tail.strip_prefix('[') {
        if let Some((old, more)) = r.split_once(']') {
            replaces = Some(old.to_owned());
            tail = more.trim();
        }
    }
    let mut size = String::new();
    if let Some(details) = tail.strip_suffix("KiB") {
        if let Some((d, n)) = details.trim_end().rsplit_once(' ') {
            size = format!("{n} KiB");
            tail = d.trim_end();
        } else {
            size = format!("{} KiB", details.trim());
            tail = "";
        }
    }
    Some(Entry {
        kind,
        letters,
        package: package.to_owned(),
        replaces,
        details: tail.to_owned(),
        size,
    })
}

/// Links every entry of `from` into `to`, except emberge's own file
fn link_entries(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to)?;
    if from.is_file() {
        symlink(from, to.join("00-main"))?;
        return Ok(());
    }
    if let Ok(entries) = fs::read_dir(from) {
        for entry in entries.flatten() {
            if entry.file_name() != OWN_FILE && entry.file_name() != LEGACY_FILE {
                symlink(entry.path(), to.join(entry.file_name()))?;
            }
        }
    }
    Ok(())
}

/// A copy of /etc/portage, made of links, with the staged files in it.
/// Returns the directory to use as PORTAGE_CONFIGROOT.
fn config_root(plan: &Plan) -> Result<std::path::PathBuf> {
    let root = stage::work_dir()?.join("root");
    if root.exists() {
        fs::remove_dir_all(&root)?;
    }
    let portage = root.join("etc/portage");
    fs::create_dir_all(&portage)?;
    let real = Path::new("/etc/portage");
    for entry in fs::read_dir(real)
        .context("could not read /etc/portage")?
        .flatten()
    {
        let name = entry.file_name();
        let path = entry.path();
        match name.to_str() {
            Some(dir) if stage::DIRS.contains(&dir) || dir == "env" => {
                link_entries(&path, &portage.join(&name))?
            }
            // A relative link would point nowhere from the copy
            Some("make.profile") => {
                let current = fs::canonicalize(&path)?;
                let target = match &plan.profile {
                    // .../profiles/<current> -> .../profiles/<new>
                    Some(new) => {
                        let text = current.to_string_lossy();
                        let base = text
                            .find("/profiles/")
                            .map(|i| &text[..i + "/profiles/".len()]);
                        base.map(|b| Path::new(b).join(new))
                            .context("the profile is not in a repository's profiles directory")?
                    }
                    None => current,
                };
                symlink(target, portage.join(&name))?
            }
            Some("make.conf") if plan.make_conf_old != plan.make_conf_new => {
                fs::write(portage.join(&name), &plan.make_conf_new)?
            }
            _ => symlink(&path, portage.join(&name))?,
        }
    }
    for file in &plan.files {
        fs::create_dir_all(portage.join(file.dir))?;
        let target = portage.join(file.dir).join(&file.name);
        // A link to the real file may be there: replace the link, never
        // write through it
        if target.symlink_metadata().is_ok() {
            fs::remove_file(&target)?;
        }
        fs::write(&target, &file.new)?;
    }
    Ok(root)
}

fn emerge_output(args: &[String], root: &Path) -> std::io::Result<(bool, String)> {
    let output = Command::new("emerge")
        .args(["--color=n", "--nospinner"])
        .args(args)
        .env("PORTAGE_CONFIGROOT", root)
        .env("NOCOLOR", "true")
        .output()?;
    let text = String::from_utf8_lossy(&output.stdout).into_owned()
        + &String::from_utf8_lossy(&output.stderr);
    Ok((output.status.success(), text))
}

/// Asks emerge what it would do. Slow (seconds): run it on a thread.
pub fn run(plan: &Plan) -> Preview {
    let install = stage::install_args(plan);
    let mut preview = Preview {
        ok: true,
        ..Default::default()
    };
    if install.is_none() && plan.remove.is_empty() && !plan.depclean {
        // Only file changes for packages that are not installed
        return preview;
    }
    let fail = |message: String| Preview {
        notes: vec![message],
        ..Default::default()
    };
    let root = match config_root(plan) {
        Ok(root) => root,
        Err(e) => return fail(format!("Could not prepare the preview: {e:#}")),
    };

    if let Some(args) = install {
        let mut full = vec!["--pretend".to_owned(), "--verbose".to_owned()];
        full.extend(args);
        let (ok, text) = match emerge_output(&full, &root) {
            Ok(r) => r,
            Err(e) => return fail(format!("Could not run emerge: {e}")),
        };
        let (entries, summary, mut notes) = parse(&text);
        preview.suggestions = parse_suggestions(&text);
        if !ok && notes.is_empty() {
            // Show the end of what emerge said, whatever its form
            let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
            notes = lines[lines.len().saturating_sub(25)..]
                .iter()
                .map(|l| l.to_string())
                .collect();
        }
        // emlop's predictions when it is installed; else emberge's own
        let emlop = entries
            .iter()
            .any(Entry::compiles)
            .then(|| crate::history::emlop_predict(&text))
            .flatten();
        if let Some(Ok(predicted)) = &emlop {
            preview.times = entries
                .iter()
                .map(|e| {
                    // cat/pkg-1.0:slot/sub::repo -> cat/pkg-1.0, as emlop names it
                    let name = e.package.split("::").next().unwrap_or(&e.package);
                    let name = name.split(':').next().unwrap_or(name);
                    e.compiles()
                        .then(|| predicted.get(name).copied().flatten())
                        .flatten()
                })
                .collect();
            preview.times_from = "emlop";
        } else if entries.iter().any(Entry::compiles) {
            match crate::history::History::load() {
                Ok(history) => {
                    // emlop failed where emberge could read the log: say so
                    if let Some(Err(e)) = &emlop {
                        notes.push(format!(
                            "emlop could not predict build times ({e}); using emerge.log directly"
                        ));
                    }
                    preview.times = entries
                        .iter()
                        .map(|e| {
                            e.compiles()
                                .then(|| crate::history::cp_of(&e.package))
                                .flatten()
                                .and_then(|cp| history.estimate(cp))
                        })
                        .collect();
                }
                Err(note) => preview.history_note = Some(note),
            }
        }
        preview.entries = entries;
        preview.summary = summary;
        preview.notes = notes;
        preview.ok = ok;
    }

    if !plan.remove.is_empty() {
        let mut full = vec![
            "--pretend".to_owned(),
            "--depclean".to_owned(),
            "--verbose".to_owned(),
        ];
        full.extend(plan.remove.iter().cloned());
        match emerge_output(&full, &root) {
            Ok((_, text)) => {
                let (removable, kept) = parse_depclean(&text, &plan.remove);
                preview.removable = removable;
                preview.kept = kept;
            }
            Err(e) => {
                preview.ok = false;
                preview
                    .notes
                    .push(format!("Could not run emerge --depclean: {e}"));
            }
        }
    }
    if plan.depclean {
        let full = vec!["--pretend".to_owned(), "--depclean".to_owned()];
        match emerge_output(&full, &root) {
            Ok((_, text)) => preview.cleanup = parse_cleanup(&text),
            Err(e) => {
                preview.ok = false;
                preview
                    .notes
                    .push(format!("Could not run emerge --depclean: {e}"));
            }
        }
    }
    let _ = fs::remove_dir_all(&root);
    preview
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
These are the packages that would be merged, in order:

Calculating dependencies... done!
[binary  N g   ] dev-libs/tree-sitter-0.26.12-1:0/0.26.12::gentoo  140 KiB
[binary  NSg   ] dev-lang/lua-5.1.5-r200-5:5.1::gentoo [5.4.8:5.4::gentoo] USE=\"deprecated readline\" 190 KiB
[ebuild  N     ] app-editors/neovim-0.12.6::gentoo  USE=\"nvimpager -test\" 13,402 KiB
[ebuild   R    ] net-p2p/transmission-4.1.4::gentoo  USE=\"cli* -gtk*\" 0 KiB

Total: 4 packages (3 new, 1 reinstall, 2 binaries), Size of downloads: 13,732 KiB

!!! The following binary packages have been ignored due to non matching USE:

    =net-p2p/transmission-4.1.4 -gtk -qt6 -systemd

NOTE: The --binpkg-respect-use=n option will prevent emerge
";

    #[test]
    fn reads_what_emerge_needs() {
        let out = "\
The following USE changes are necessary to proceed:
 (see \"package.use\" in the portage(5) man page for more details)
# required by media-video/ffmpeg-8.1:0/60::gentoo
# required by @world (argument)
>=media-libs/libvpx-1.15.0 postproc -foo

The following keyword changes are necessary to proceed:
 (see \"package.accept_keywords\" in the portage(5) man page for more details)
# required by www-client/x (argument)
=dev-libs/y-2.0 ~amd64

The following license changes are necessary to proceed:
 (see \"package.license\" in the portage(5) man page for more details)
# required by www-client/google-chrome (argument)
>=www-client/google-chrome-159.0 google-chrome

The following mask changes are necessary to proceed:
 (see \"package.unmask\" in the portage(5) man page for more details)
# required by z (argument)
# /var/db/repos/gentoo/profiles/package.mask:
=dev-python/seaborn-0.13.2

Use --autounmask-write to write changes to config files.
";
        let s = parse_suggestions(out);
        assert_eq!(
            s,
            [
                Suggestion::Use(
                    ">=media-libs/libvpx-1.15.0".into(),
                    vec!["postproc".into(), "-foo".into()]
                ),
                Suggestion::Keyword("=dev-libs/y-2.0".into()),
                Suggestion::License(
                    ">=www-client/google-chrome-159.0".into(),
                    vec!["google-chrome".into()]
                ),
                Suggestion::Unmask("=dev-python/seaborn-0.13.2".into()),
            ]
        );
    }

    #[test]
    fn overlay_builds_are_flagged() {
        let entry = |kind: &str, package: &str| Entry {
            kind: kind.into(),
            letters: "N".into(),
            package: package.into(),
            replaces: None,
            details: String::new(),
            size: String::new(),
        };
        assert_eq!(
            entry("ebuild", "app-portage/foo-1::guru").overlay_build(),
            Some(("app-portage/foo-1", "guru"))
        );
        assert_eq!(
            entry("ebuild", "app-misc/bar-2::gentoo").overlay_build(),
            None
        );
        assert_eq!(
            entry("binary", "app-misc/baz-3::guru").overlay_build(),
            None
        );
    }

    #[test]
    fn masked_targets_suggest_their_fix() {
        let out = "\
!!! All ebuilds that could satisfy \"www-client/google-chrome\" have been masked.
!!! One of the following masked packages is required to complete your request:
- www-client/google-chrome-159.0.8154.58::gentoo (masked by: google-chrome license(s))
A copy of the 'google-chrome' license is located at '/var/db/repos/gentoo/licenses/google-chrome'.

- www-client/google-chrome-158.0.8127.107::gentoo (masked by: google-chrome license(s))
- dev-python/seaborn-0.13.2::gentoo (masked by: package.mask, ~amd64 keyword)
";
        assert_eq!(
            parse_suggestions(out),
            [
                Suggestion::License(
                    "=www-client/google-chrome-159.0.8154.58".into(),
                    vec!["google-chrome".into()]
                ),
                Suggestion::Unmask("=dev-python/seaborn-0.13.2".into()),
                Suggestion::Keyword("=dev-python/seaborn-0.13.2".into()),
            ]
        );
        let (_, _, notes) = parse(out);
        assert!(notes.iter().any(|n| n.contains("masked by: google-chrome")));
    }

    #[test]
    fn downgrades_and_upstream_binaries() {
        let out = "[ebuild     UD ] www-client/firefox-bin-162.0:rapid::gentoo [162.0.1:rapid::gentoo] USE=\"wayland\" 90,402 KiB\n";
        let (entries, _, _) = parse(out);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].action(), "downgrade");
        assert!(entries[0].upstream() && !entries[0].compiles());
    }

    #[test]
    fn parses_full_cleanup() {
        let out = "All selected packages: =dev-lang/lua-5.4.8 =dev-libs/foo-1-r1\n\nNumber to remove:     2\n";
        assert_eq!(
            parse_cleanup(out),
            vec!["dev-lang/lua-5.4.8", "dev-libs/foo-1-r1"]
        );
        assert!(parse_cleanup(">>> No packages selected for removal by depclean").is_empty());
    }

    #[test]
    fn parses_depclean() {
        let out = "\
Calculating dependencies ... done!
  dev-libs/libuv-1.52.1 pulled in by:
    dev-build/cmake-4.3.6 requires >=dev-libs/libuv-1.51.0-r1:0/1=
    dev-util/other-1 requires dev-libs/libuv

All selected packages: =sys-process/htop-3.5.3

>>> 'Selected' packages are slated for removal.
";
        let asked = vec!["sys-process/htop".to_owned(), "dev-libs/libuv".to_owned()];
        let (removable, kept) = parse_depclean(out, &asked);
        assert_eq!(removable, vec!["sys-process/htop"]);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].0, "dev-libs/libuv-1.52.1");
        assert_eq!(kept[0].1, vec!["dev-build/cmake-4.3.6", "dev-util/other-1"]);
    }

    #[test]
    fn parses_pretend_output() {
        let (entries, summary, notes) = parse(SAMPLE);
        assert_eq!(entries.len(), 4);
        assert!(entries[0].prebuilt());
        assert_eq!(entries[0].action(), "new");
        assert_eq!(entries[0].size, "140 KiB");
        assert_eq!(entries[1].action(), "new slot");
        assert_eq!(entries[1].replaces.as_deref(), Some("5.4.8:5.4::gentoo"));
        assert_eq!(entries[1].details, "USE=\"deprecated readline\"");
        assert!(entries[2].compiles());
        assert_eq!(entries[2].size, "13,402 KiB");
        assert_eq!(entries[3].action(), "reinstall");
        assert_eq!(entries[3].package, "net-p2p/transmission-4.1.4::gentoo");
        assert_eq!(entries[0].short_name(), "dev-libs/tree-sitter-0.26.12");
        assert_eq!(entries[1].short_name(), "dev-lang/lua-5.1.5-r200:5.1");
        assert_eq!(entries[3].short_name(), "net-p2p/transmission-4.1.4");
        assert!(entries[3].use_changed() && !entries[2].use_changed());
        assert!(summary.starts_with("Total: 4 packages"));
        assert_eq!(notes.len(), 2);
        assert!(notes[1].contains("=net-p2p/transmission-4.1.4"));
    }
}
