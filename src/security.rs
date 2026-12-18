//! Gentoo security advisories (GLSA) that affect this system, via
//! glsa-check from app-portage/gentoolkit.

use std::process::Command;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Advisory {
    /// "202301-02"
    pub id: String,
    pub title: String,
    pub packages: String,
    /// glsa-check's full description
    pub details: String,
}

fn glsa_check(args: &[&str]) -> Result<String, String> {
    let output = Command::new("glsa-check")
        .arg("--nocolor")
        .args(args)
        .current_dir("/")
        .output()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "glsa-check is missing: install app-portage/gentoolkit".to_owned()
            } else {
                format!("Could not run glsa-check: {e}")
            }
        })?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!("glsa-check failed: {}", err.trim()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The advisory IDs in `glsa-check --test` output
pub fn parse_ids(output: &str) -> Vec<String> {
    output
        .split_whitespace()
        .filter(|w| {
            let b = w.as_bytes();
            b.len() == 9 && b[6] == b'-' && w.chars().filter(|c| c.is_ascii_digit()).count() == 8
        })
        .map(str::to_owned)
        .collect()
}

/// One `glsa-check --list` line: "202301-02 [N] Title ( pkg pkg )"
pub fn parse_list_line(line: &str) -> Option<(String, String, String)> {
    let (id, rest) = line.trim().split_once(' ')?;
    let rest = rest.trim_start();
    let rest = rest
        .strip_prefix('[')
        .and_then(|r| r.split_once(']'))
        .map_or(rest, |(_, r)| r)
        .trim();
    let (title, packages) = match rest.rsplit_once(" ( ") {
        Some((title, pkgs)) => (title, pkgs.trim_end_matches(')').trim()),
        None => (rest, ""),
    };
    Some((id.to_owned(), title.trim().to_owned(), packages.to_owned()))
}

/// The advisories that affect this system. Takes seconds: run it on a thread.
pub fn check() -> Result<Vec<Advisory>, String> {
    let ids = parse_ids(&glsa_check(&["--test", "all"])?);
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    let list = glsa_check(&[&["--list"], refs.as_slice()].concat())?;
    let mut advisories = Vec::new();
    for line in list.lines() {
        let Some((id, title, packages)) = parse_list_line(line) else {
            continue;
        };
        if !ids.contains(&id) {
            continue;
        }
        let details = glsa_check(&["--dump", &id]).unwrap_or_default();
        advisories.push(Advisory {
            id,
            title,
            packages,
            details: strip_heading(&details),
        });
    }
    Ok(advisories)
}

/// Drops the "GLSA ID:", title and ==== lines that start a dump (the screen
/// shows them already)
fn strip_heading(dump: &str) -> String {
    let lines: Vec<&str> = dump.lines().collect();
    let start = lines
        .iter()
        .position(|l| l.starts_with("===="))
        .map_or(0, |i| i + 1);
    lines[start..].join("\n").trim().to_owned()
}

/// The root script that fixes the given advisories
pub fn fix_script(advisories: &[Advisory]) -> String {
    let ids: Vec<&str> = advisories.iter().map(|a| a.id.as_str()).collect();
    format!("glsa-check --nocolor --fix {}\n", ids.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_the_dump_heading() {
        let dump =
            "GLSA 202301-02: \n    Twisted: Multiple Vulnerabilities\n=====\nSynopsis:  bad\n";
        assert_eq!(strip_heading(dump), "Synopsis:  bad");
    }

    #[test]
    fn parses_test_output() {
        assert_eq!(
            parse_ids("202301-02\n202405-01\n"),
            vec!["202301-02", "202405-01"]
        );
        assert!(parse_ids("This system is not affected by any of the listed GLSAs").is_empty());
    }

    #[test]
    fn parses_list_lines() {
        let line = "202405-01 [N] Python, PyPy3: Multiple Vulnerabilities ( dev-lang/python  dev-python/pypy3 ... )";
        let (id, title, pkgs) = parse_list_line(line).unwrap();
        assert_eq!(id, "202405-01");
        assert_eq!(title, "Python, PyPy3: Multiple Vulnerabilities");
        assert_eq!(pkgs, "dev-lang/python  dev-python/pypy3 ...");
        let adv = Advisory {
            id,
            title,
            packages: pkgs,
            details: String::new(),
        };
        assert_eq!(fix_script(&[adv]), "glsa-check --nocolor --fix 202405-01\n");
    }
}

/// The last check's result, kept so the screen has something at once and
/// offline: (advisories, when it was checked)
#[derive(Serialize, Deserialize)]
struct Cache {
    when: String,
    advisories: Vec<Advisory>,
}

fn cache_path() -> std::path::PathBuf {
    crate::config::state_dir().join("glsa.json")
}

pub fn save_cache(advisories: &[Advisory], when: &str) {
    let cache = Cache {
        when: when.to_owned(),
        advisories: advisories.to_vec(),
    };
    if let Ok(text) = serde_json::to_string(&cache) {
        let _ = std::fs::create_dir_all(crate::config::state_dir());
        let _ = std::fs::write(cache_path(), text);
    }
}

pub fn load_cache() -> Option<(Vec<Advisory>, String)> {
    let text = std::fs::read_to_string(cache_path()).ok()?;
    let cache: Cache = serde_json::from_str(&text).ok()?;
    Some((cache.advisories, cache.when))
}
