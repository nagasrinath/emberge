//! Past build times from /var/log/emerge.log (readable by the portage
//! group). The log says whether each merge was a binary or compiled, so
//! compile estimates are not watered down by quick binary installs.

use std::collections::HashMap;
use std::time::Duration;

pub const LOG: &str = "/var/log/emerge.log";

#[derive(Debug, Default, Clone)]
pub struct History {
    /// cat/pkg -> compile durations in seconds, oldest first
    compiles: HashMap<String, Vec<u64>>,
}

/// Whether `s` is a Gentoo version: 1.2.3b_rc4_p5-r6
fn is_version(s: &str) -> bool {
    let (main, revision) = match s.rsplit_once("-r") {
        Some((main, rev)) if !rev.is_empty() && rev.chars().all(|c| c.is_ascii_digit()) => {
            (main, true)
        }
        _ => (s, false),
    };
    if revision && main.contains('-') {
        return false;
    }
    let mut parts = main.split('_');
    let Some(numbers) = parts.next() else {
        return false;
    };
    let numbers = numbers
        .strip_suffix(|c: char| c.is_ascii_lowercase())
        .unwrap_or(numbers);
    if numbers.is_empty()
        || !numbers
            .split('.')
            .all(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
    {
        return false;
    }
    parts.all(|suffix| {
        ["alpha", "beta", "pre", "rc", "p"].iter().any(|k| {
            suffix
                .strip_prefix(k)
                .is_some_and(|n| n.chars().all(|c| c.is_ascii_digit()))
        })
    })
}

/// cat/pkg-1.2-r3 -> cat/pkg (also takes "::repo" and ":slot" suffixes)
pub fn cp_of(cpv: &str) -> Option<&str> {
    let cpv = cpv.split("::").next()?;
    let cpv = cpv.split(':').next()?;
    let slash = cpv.find('/')?;
    let mut search = slash;
    while let Some(dash) = cpv[search + 1..].find('-').map(|i| i + search + 1) {
        if is_version(&cpv[dash + 1..]) {
            return Some(&cpv[..dash]);
        }
        search = dash;
    }
    None
}

impl History {
    pub fn load() -> Result<Self, String> {
        match std::fs::read(LOG) {
            Ok(bytes) => Ok(Self::parse(&String::from_utf8_lossy(&bytes))),
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => Err(
                "Build-time estimates need read access to /var/log/emerge.log: \
                 be in the portage group, and log in again after joining it"
                    .into(),
            ),
            Err(e) => Err(format!("No build history: {e}")),
        }
    }

    pub fn parse(log: &str) -> Self {
        // cpv -> (start, compiled); jobs in parallel interleave their lines
        let mut running: HashMap<&str, (u64, bool)> = HashMap::new();
        let mut history = Self::default();
        for line in log.lines() {
            let Some((time, text)) = line.split_once(':') else {
                continue;
            };
            let Ok(time) = time.trim().parse::<u64>() else {
                continue;
            };
            let text = text.trim();
            if let Some(rest) = text.strip_prefix(">>> emerge (") {
                if let Some(cpv) = rest.split_once(") ").and_then(|(_, r)| r.split(' ').next()) {
                    running.insert(cpv, (time, false));
                }
            } else if let Some(rest) = text.strip_prefix("=== (") {
                if let Some((_, what)) = rest.split_once(") ") {
                    if let Some(target) = what.strip_prefix("Compiling/Merging (") {
                        let cpv = target.split("::").next().unwrap_or("");
                        if let Some(entry) = running.get_mut(cpv) {
                            entry.1 = true;
                        }
                    }
                }
            } else if let Some(rest) = text.strip_prefix("::: completed emerge (") {
                if let Some(cpv) = rest.split_once(") ").and_then(|(_, r)| r.split(' ').next()) {
                    if let Some((start, true)) = running.remove(cpv) {
                        if let Some(cp) = cp_of(cpv) {
                            history
                                .compiles
                                .entry(cp.to_owned())
                                .or_default()
                                .push(time.saturating_sub(start));
                        }
                    }
                }
            }
        }
        history
    }

    /// The usual compile time: the median of the last three builds
    pub fn estimate(&self, cp: &str) -> Option<Duration> {
        let times = self.compiles.get(cp)?;
        let mut last: Vec<u64> = times.iter().rev().take(3).copied().collect();
        last.sort_unstable();
        Some(Duration::from_secs(last[last.len() / 2]))
    }
}

/// Predicted merge times from emlop (app-portage/emlop), given emerge's
/// --pretend output: package-version (as emerge writes it) -> seconds, or
/// None where emlop has no history and only guesses. None when emlop is not
/// installed; an error when it ran and failed (often: emerge.log is not
/// readable).
pub fn emlop_predict(pretend: &str) -> Option<Result<HashMap<String, Option<Duration>>, String>> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut child = Command::new("emlop")
        .args([
            "predict",
            "--show",
            "m",
            "--output",
            "tab",
            "--duration",
            "s",
            "--color",
            "n",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(pretend.as_bytes());
    }
    let output = match child.wait_with_output() {
        Ok(o) => o,
        Err(e) => return Some(Err(format!("emlop: {e}"))),
    };
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        let line = err.lines().next().unwrap_or("failed").trim();
        return Some(Err(line.trim_start_matches("[ERROR emlop] ").to_owned()));
    }
    Some(Ok(parse_emlop(&String::from_utf8_lossy(&output.stdout))))
}

/// "cat/pkg-1.0\t64" (known) and "cat/pkg-1.0\t30?" (a guess)
fn parse_emlop(text: &str) -> HashMap<String, Option<Duration>> {
    text.lines()
        .filter_map(|l| {
            let (pkg, secs) = l.split_once('\t')?;
            let secs = secs.split('\t').next()?.trim();
            let known = !secs.ends_with('?');
            let n: u64 = secs.trim_end_matches('?').parse().ok()?;
            Some((pkg.trim().to_owned(), known.then(|| Duration::from_secs(n))))
        })
        .collect()
}

/// "45s", "12m", "1h 05m"
pub fn short(d: Duration) -> String {
    let s = d.as_secs();
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m", (s + 30) / 60)
    } else {
        let m = (s + 30) / 60;
        format!("{}h {:02}m", m / 60, m % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_emlop_predictions() {
        // As emlop 0.9 writes it: --output tab --duration s
        let out = "app-portage/emlop-0.1.0_p20180221\t64\nsys-devel/gcc-14.2.0-1\t10?\napp-misc/never-seen-1.0\t30?\n";
        let map = parse_emlop(out);
        assert_eq!(
            map["app-portage/emlop-0.1.0_p20180221"],
            Some(Duration::from_secs(64))
        );
        assert_eq!(map["app-misc/never-seen-1.0"], None);
        assert_eq!(map.len(), 3);
    }

    #[test]
    fn splits_versions() {
        assert_eq!(cp_of("dev-lang/go-1.27.4"), Some("dev-lang/go"));
        assert_eq!(
            cp_of("media-fonts/font-adobe-100dpi-1.0.4-r1"),
            Some("media-fonts/font-adobe-100dpi")
        );
        assert_eq!(
            cp_of("app-editors/neovim-0.12.6::gentoo"),
            Some("app-editors/neovim")
        );
        assert_eq!(
            cp_of("dev-lang/python-3.13.2_p1:3.13"),
            Some("dev-lang/python")
        );
        assert_eq!(cp_of("app-misc/foo-9999"), Some("app-misc/foo"));
        assert_eq!(cp_of("sys-libs/glibc-2.42-r5"), Some("sys-libs/glibc"));
        assert_eq!(cp_of("app-misc/foo"), None);
    }

    #[test]
    fn counts_compiles_only() {
        let log = "\
1000:  >>> emerge (1 of 2) dev-lang/go-1.27.4 to /
1006:  === (1 of 2) Merging Binary (dev-lang/go-1.27.4::/var/cache/binhost/go-1.27.4-1.gpkg.tar)
1025:  ::: completed emerge (1 of 2) dev-lang/go-1.27.4 to /
1025:  >>> emerge (2 of 2) app-misc/onefetch-2.26.1 to /
1052:  === (2 of 2) Compiling/Merging (app-misc/onefetch-2.26.1::/var/db/repos/guru/app-misc/onefetch/onefetch-2.26.1.ebuild)
1625:  ::: completed emerge (2 of 2) app-misc/onefetch-2.26.1 to /
";
        let h = History::parse(log);
        assert_eq!(
            h.estimate("dev-lang/go"),
            None,
            "binary installs say nothing about compiling"
        );
        assert_eq!(
            h.estimate("app-misc/onefetch"),
            Some(Duration::from_secs(600))
        );
        assert_eq!(short(Duration::from_secs(600)), "10m");
        assert_eq!(short(Duration::from_secs(3900)), "1h 05m");
    }
}
