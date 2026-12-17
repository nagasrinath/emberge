//! Staged changes, the two config files gentoo-tui owns, and applying them.
//!
//! gentoo-tui only ever writes its own files. Their names start with "zz-" so
//! Portage reads them last and they win over the other files in the directory.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

pub const USE_FILE: &str = "/etc/portage/package.use/zz-gentoo-tui";
pub const KW_FILE: &str = "/etc/portage/package.accept_keywords/zz-gentoo-tui";
const HEADER: &str = "# Managed by gentoo-tui: changes made here are kept, comments are not.\n";

/// The USE flags and testing keywords set by gentoo-tui
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Overrides {
    /// package -> flag -> on/off
    pub use_flags: BTreeMap<String, BTreeMap<String, bool>>,
    /// packages accepted in testing (~arch)
    pub keywords: BTreeSet<String>,
}

impl Overrides {
    pub fn load() -> Self {
        let read = |path| fs::read_to_string(path).unwrap_or_default();
        Self {
            use_flags: parse_use(&read(USE_FILE)),
            keywords: parse_keywords(&read(KW_FILE)),
        }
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
            // "VIDEO_CARDS: ..." syntax is not written by gentoo-tui
            if token.ends_with(':') {
                break;
            }
            let (name, on) = match token.strip_prefix('-') {
                Some(name) => (name, false),
                None => (token, true),
            };
            map.entry(atom.to_owned()).or_default().insert(name.to_owned(), on);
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

/// What "apply" does: rewrite gentoo-tui's files, then run emerge
#[derive(Debug, Clone)]
pub struct Plan {
    pub use_old: String,
    pub use_new: String,
    pub kw_old: String,
    pub kw_new: String,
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
    fs::metadata("/proc/self").map(|m| m.uid() == 0).unwrap_or(false)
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
    bail!("neither sudo nor doas was found; run gentoo-tui as root")
}

/// Single-quoted for sh
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// A private directory for this run (staged files, the preview's config)
pub fn work_dir() -> Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("gentoo-tui-{}", std::process::id()));
    fs::create_dir_all(&dir).with_context(|| format!("could not create {}", dir.display()))?;
    Ok(dir)
}

/// The shell script that applies a plan as root: install gentoo-tui's files,
/// run emerge, then remove `removable` (the packages the preview found that
/// nothing needs), then, with `cleanup`, run a full depclean. `ask` keeps
/// emerge's own question.
pub fn script(plan: &Plan, removable: &[String], cleanup: bool, ask: bool) -> Result<String> {
    let dir = work_dir()?;
    let mut lines = vec!["set -e".to_owned()];
    for (dest, old, new, name) in [
        (USE_FILE, &plan.use_old, &plan.use_new, "use"),
        (KW_FILE, &plan.kw_old, &plan.kw_new, "keywords"),
    ] {
        if old == new {
            continue;
        }
        let parent = Path::new(dest).parent().context("bad path")?;
        if parent.exists() && !parent.is_dir() {
            bail!(
                "{} is a file. gentoo-tui needs it to be a directory: move the file to {}/main and try again",
                parent.display(),
                parent.display()
            );
        }
        let staged = dir.join(name);
        fs::write(&staged, new).with_context(|| format!("could not write {}", staged.display()))?;
        lines.push(format!(
            "install -D -m 0644 {} {}",
            sh_quote(&staged.to_string_lossy()),
            sh_quote(dest)
        ));
        lines.push(format!("echo {}", sh_quote(&format!(">>> Wrote {dest}"))));
    }
    let ask = if ask { " --ask" } else { "" };
    let quoted = |atoms: &[String]| atoms.iter().map(|a| sh_quote(a)).collect::<Vec<_>>().join(" ");
    if plan.update_world {
        let mut args = vec!["--update".to_owned(), "--deep".into(), "--newuse".into(), "@world".into()];
        args.extend(plan.install.iter().cloned());
        lines.push(format!("emerge --verbose{ask} {}", quoted(&args)));
    } else {
        if !plan.install.is_empty() {
            lines.push(format!("emerge --verbose{ask} {}", quoted(&plan.install)));
        }
        if !plan.rebuild.is_empty() {
            lines.push(format!("emerge --verbose --oneshot{ask} {}", quoted(&plan.rebuild)));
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
        Plan {
            use_old: HEADER.into(),
            use_new: HEADER.into(),
            kw_old: HEADER.into(),
            kw_new: HEADER.into(),
            install: vec!["app-editors/neovim".into()],
            rebuild: vec!["net-p2p/transmission".into()],
            remove: vec!["sys-process/htop".into()],
            update_world: false,
            depclean: false,
        }
    }

    #[test]
    fn script_installs_rebuilds_and_removes() {
        let s = script(&plan(), &["sys-process/htop".to_owned()], false, false).unwrap();
        assert!(s.contains("emerge --verbose 'app-editors/neovim'\n"));
        assert!(s.contains("emerge --verbose --oneshot 'net-p2p/transmission'\n"));
        assert!(s.contains("emerge --deselect 'sys-process/htop'\nemerge --depclean 'sys-process/htop'\n"));
        assert!(!s.contains("install -D"), "no file changes, no files written");
    }

    #[test]
    fn world_update_replaces_the_separate_steps() {
        let mut p = plan();
        p.update_world = true;
        let s = script(&p, &[], false, false).unwrap();
        assert!(s.contains("emerge --verbose '--update' '--deep' '--newuse' '@world' 'app-editors/neovim'"));
        assert!(!s.contains("--oneshot") && !s.contains("depclean"));
        assert_eq!(install_args(&p).unwrap().len(), 5);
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
