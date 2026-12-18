//! System-wide settings in make.conf: reading and rewriting single variables
//! without touching anything else, and working out what each switch is.
//!
//! Two kinds of variable, as Portage treats them (checked with portageq):
//! - USE, FEATURES and ACCEPT_KEYWORDS add to the profile's value: `USE="-x"`
//!   turns off only x.
//! - USE_EXPAND variables (VIDEO_CARDS, INPUT_DEVICES, L10N) replace it:
//!   `VIDEO_CARDS="nvidia"` is just nvidia. Switching one card writes the
//!   whole list, and going back to the profile's list removes the line.
//!
//! Within make.conf the last assignment wins, so edits go to that one.

use serde::Deserialize;

pub const MAKE_CONF: &str = "/etc/portage/make.conf";

#[derive(Debug, Clone, Deserialize)]
pub struct Opt {
    pub name: String,
    #[serde(default)]
    pub desc: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Variable {
    pub name: String,
    pub options: Vec<Opt>,
    /// The profile's value
    pub defaults: Vec<String>,
    pub forced: Vec<String>,
    pub masked: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Profile {
    pub name: String,
    /// stable, dev or exp
    pub status: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Globals {
    pub profiles: Vec<Profile>,
    pub current_profile: String,
    pub variables: Vec<Variable>,
    pub cpus: u64,
    pub memory_gib: u64,
}

/// The variables that change what packages are built with: changing them
/// needs a whole-system update (MAKEOPTS and FEATURES only change how)
pub const REBUILDING: [&str; 5] = [
    "USE",
    "VIDEO_CARDS",
    "INPUT_DEVICES",
    "L10N",
    "ACCEPT_KEYWORDS",
];

/// Whether going from make.conf `old` to `new` changes what is built
pub fn needs_update(old: &str, new: &str) -> bool {
    REBUILDING.iter().any(|v| tokens(old, v) != tokens(new, v))
}

pub fn replaces_profile(var: &str) -> bool {
    !matches!(var, "USE" | "FEATURES" | "ACCEPT_KEYWORDS")
}

/// Where the last assignment of `var` is: (start byte, end byte, value)
fn find(text: &str, var: &str) -> Option<(usize, usize, String)> {
    let mut found = None;
    let mut offset = 0;
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let start = offset;
        offset += line.len();
        i += 1;
        let trimmed = line.trim_start();
        let trimmed = trimmed
            .strip_prefix("export ")
            .map_or(trimmed, str::trim_start);
        let Some(rest) = trimmed.strip_prefix(var).and_then(|r| r.strip_prefix('=')) else {
            continue;
        };
        let rest = rest.trim_end_matches(['\n', '\r']);
        let value = if let Some(quote @ ('"' | '\'')) = rest.chars().next() {
            // A quoted value may run over several lines
            let mut value = rest[1..].to_owned();
            while !value.contains(quote) && i < lines.len() {
                value.push(' ');
                value.push_str(lines[i].trim_end_matches(['\n', '\r']));
                offset += lines[i].len();
                i += 1;
            }
            value.split(quote).next().unwrap_or("").to_owned()
        } else {
            rest.split('#').next().unwrap_or("").trim().to_owned()
        };
        found = Some((start, offset, value));
    }
    found
}

/// The tokens of the last assignment of `var`, or None if make.conf does not set it
pub fn tokens(text: &str, var: &str) -> Option<Vec<String>> {
    find(text, var).map(|(_, _, v)| v.split_whitespace().map(str::to_owned).collect())
}

/// Rewrites the last assignment of `var` (None removes it), or adds one at the end
pub fn set(text: &str, var: &str, value: Option<&str>) -> String {
    let line = value.map(|v| format!("{var}=\"{v}\"\n"));
    match (find(text, var), line) {
        (Some((start, end, _)), line) => {
            format!(
                "{}{}{}",
                &text[..start],
                line.unwrap_or_default(),
                &text[end..]
            )
        }
        (None, Some(line)) => {
            let sep = if text.is_empty() || text.ends_with('\n') {
                ""
            } else {
                "\n"
            };
            format!("{text}{sep}{line}")
        }
        (None, None) => text.to_owned(),
    }
}

/// Applies tokens in order: -* clears, -x removes
pub fn incremental<'a>(tokens: impl IntoIterator<Item = &'a String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in tokens {
        if t == "-*" {
            out.clear();
        } else if let Some(name) = t.strip_prefix('-') {
            out.retain(|x| x != name);
        } else if !out.contains(t) {
            out.push(t.clone());
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Source {
    Profile,
    MakeConf,
    Forced,
    Masked,
}

impl Variable {
    /// The value in effect with make.conf `text`
    pub fn effective(&self, text: &str) -> Vec<String> {
        match tokens(text, &self.name) {
            Some(own) if replaces_profile(&self.name) => incremental(&own),
            Some(own) => incremental(self.defaults.iter().chain(&own)),
            None => self.defaults.clone(),
        }
    }

    /// Whether `opt` is on, and why
    pub fn state(&self, text: &str, opt: &str) -> (bool, Source) {
        if self.masked.iter().any(|m| m == opt) {
            return (false, Source::Masked);
        }
        if self.forced.iter().any(|m| m == opt) {
            return (true, Source::Forced);
        }
        let on = self.effective(text).iter().any(|t| t == opt);
        let source = match tokens(text, &self.name) {
            Some(own) if replaces_profile(&self.name) => {
                if incremental(&own) == self.defaults {
                    Source::Profile
                } else {
                    Source::MakeConf
                }
            }
            Some(own)
                if own
                    .iter()
                    .any(|t| t == opt || t.strip_prefix('-') == Some(opt)) =>
            {
                Source::MakeConf
            }
            _ => Source::Profile,
        };
        (on, source)
    }

    /// make.conf with `opt` switched; unchanged for forced or masked values
    pub fn toggle(&self, text: &str, opt: &str) -> String {
        let (on, source) = self.state(text, opt);
        if matches!(source, Source::Forced | Source::Masked) {
            return text.to_owned();
        }
        let own = tokens(text, &self.name);
        if replaces_profile(&self.name) {
            let mut list = self.effective(text);
            if on {
                list.retain(|t| t != opt);
            } else {
                list.push(opt.to_owned());
            }
            let same = {
                let (mut a, mut b) = (list.clone(), self.defaults.clone());
                a.sort();
                b.sort();
                a == b
            };
            let value = (!same).then(|| list.join(" "));
            return set(text, &self.name, value.as_deref());
        }
        // Drop what make.conf says about it, then say only what differs from the profile
        let mut own: Vec<String> = own
            .unwrap_or_default()
            .into_iter()
            .filter(|t| t != opt && t.strip_prefix('-') != Some(opt))
            .collect();
        let profile_on = incremental(self.defaults.iter().chain(&own))
            .iter()
            .any(|t| t == opt);
        if profile_on == on {
            own.push(if on {
                format!("-{opt}")
            } else {
                opt.to_owned()
            });
        }
        let value = (!own.is_empty()).then(|| own.join(" "));
        set(text, &self.name, value.as_deref())
    }

    /// make.conf with this variable back to the profile's value
    pub fn reset(&self, text: &str) -> String {
        set(text, &self.name, None)
    }
}

/// The -j of MAKEOPTS
pub fn jobs(text: &str) -> Option<u64> {
    tokens(text, "MAKEOPTS")?.iter().find_map(|t| {
        t.strip_prefix("--jobs=")
            .or_else(|| t.strip_prefix("-j"))
            .and_then(|n| n.parse().ok())
    })
}

/// make.conf with MAKEOPTS' -j set to `n`, keeping its other options
pub fn set_jobs(text: &str, n: u64) -> String {
    let mut own = tokens(text, "MAKEOPTS").unwrap_or_default();
    let new = format!("-j{n}");
    match own
        .iter()
        .position(|t| t.starts_with("-j") || t.starts_with("--jobs"))
    {
        Some(i) => own[i] = new,
        None => own.insert(0, new),
    }
    set(text, "MAKEOPTS", Some(&own.join(" ")))
}

/// Portage's advice: a job per 2 GiB of memory, at most one per CPU thread
pub fn suggested_jobs(cpus: u64, memory_gib: u64) -> u64 {
    (memory_gib / 2).clamp(1, cpus.max(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONF: &str = "# Written by gentooinstall\nCOMMON_FLAGS=\"-O2 -pipe\"\nMAKEOPTS=\"-j7 -l16\"\nFEATURES=\"parallel-install getbinpkg\"\nLC_MESSAGES=C.utf8\n";

    fn var(name: &str, defaults: &[&str]) -> Variable {
        Variable {
            name: name.into(),
            options: Vec::new(),
            defaults: defaults.iter().map(|s| s.to_string()).collect(),
            forced: vec!["policykit".into()],
            masked: vec!["split-usr".into()],
        }
    }

    #[test]
    fn reads_and_writes_one_variable() {
        assert_eq!(
            tokens(CONF, "FEATURES").unwrap(),
            vec!["parallel-install", "getbinpkg"]
        );
        assert_eq!(tokens(CONF, "LC_MESSAGES").unwrap(), vec!["C.utf8"]);
        assert!(tokens(CONF, "USE").is_none());
        assert!(tokens(CONF, "FLAGS").is_none(), "COMMON_FLAGS is not FLAGS");
        let t = set(CONF, "FEATURES", Some("getbinpkg"));
        assert_eq!(t, CONF.replace("parallel-install getbinpkg", "getbinpkg"));
        let t = set(CONF, "USE", Some("-wayland"));
        assert!(t.ends_with("LC_MESSAGES=C.utf8\nUSE=\"-wayland\"\n"));
        assert_eq!(set(&t, "USE", None), CONF);
    }

    #[test]
    fn last_assignment_and_multiline() {
        let t = "USE=\"a\"\nUSE=\"b\n  c\"\nX=1\n";
        assert_eq!(tokens(t, "USE").unwrap(), vec!["b", "c"]);
        assert_eq!(set(t, "USE", Some("d")), "USE=\"a\"\nUSE=\"d\"\nX=1\n");
    }

    #[test]
    fn use_flags_add_to_the_profile() {
        let v = var("USE", &["wayland", "X"]);
        let t = v.toggle(CONF, "wayland");
        assert_eq!(tokens(&t, "USE").unwrap(), vec!["-wayland"]);
        assert_eq!(v.state(&t, "wayland"), (false, Source::MakeConf));
        assert_eq!(v.state(&t, "X"), (true, Source::Profile));
        // Back to the profile's value: the line goes
        assert_eq!(v.toggle(&t, "wayland"), CONF);
        assert_eq!(v.toggle(CONF, "policykit"), CONF, "forced");
        assert_eq!(v.state(CONF, "split-usr"), (false, Source::Masked));
        let t = v.toggle(CONF, "bluetooth");
        assert_eq!(v.state(&t, "bluetooth"), (true, Source::MakeConf));
    }

    #[test]
    fn video_cards_replace_the_profile() {
        let v = var("VIDEO_CARDS", &["amdgpu", "intel", "radeonsi"]);
        let t = v.toggle(CONF, "intel");
        assert_eq!(
            tokens(&t, "VIDEO_CARDS").unwrap(),
            vec!["amdgpu", "radeonsi"]
        );
        assert_eq!(v.state(&t, "amdgpu"), (true, Source::MakeConf));
        assert_eq!(
            v.toggle(&t, "intel"),
            CONF,
            "the same list as the profile: no line"
        );
    }

    #[test]
    fn only_some_variables_need_an_update() {
        assert!(!needs_update(CONF, &set_jobs(CONF, 3)));
        assert!(!needs_update(
            CONF,
            &set(CONF, "FEATURES", Some("getbinpkg"))
        ));
        assert!(needs_update(CONF, &set(CONF, "USE", Some("-wayland"))));
    }

    #[test]
    fn makeopts_jobs() {
        assert_eq!(jobs(CONF), Some(7));
        let t = set_jobs(CONF, 4);
        assert_eq!(tokens(&t, "MAKEOPTS").unwrap(), vec!["-j4", "-l16"]);
        assert_eq!(suggested_jobs(16, 14), 7);
    }
}
