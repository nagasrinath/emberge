//! Talks to Portage through a long-running Python helper (helper.py), so that
//! masks, keywords and USE flags are worked out by Portage itself.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

const HELPER: &str = include_str!("helper.py");

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PkgEntry {
    pub cp: String,
    pub installed: bool,
    #[serde(default)]
    pub desc: String,
    /// The overlays it is in (not Gentoo's repository)
    #[serde(default)]
    pub repos: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Version {
    pub version: String,
    pub slot: String,
    pub repo: String,
    /// Why Portage will not install it ("~amd64 keyword", "package.mask", ...)
    pub masks: Vec<String>,
    pub installed: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Flag {
    pub name: String,
    /// What Portage would use now, with every config file applied
    pub enabled: bool,
    /// On by default in the ebuild (+flag in IUSE)
    pub default: bool,
    /// The installed copy's setting, if the package is installed
    pub installed: Option<bool>,
    pub desc: String,
    /// Where the value comes from: "profile", "make.conf", "package.use/kde",
    /// "emberge", "profile (forced)", "ebuild default", ...
    pub origin: String,
    /// The USE_EXPAND group ("l10n", "python_targets"), empty for plain flags
    #[serde(default)]
    pub group: String,
}

impl Flag {
    /// The profile forces or masks it: package.use cannot change it
    pub fn locked(&self) -> bool {
        self.origin.ends_with("(forced)") || self.origin.ends_with("(masked)")
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct PkgInfo {
    pub cp: String,
    /// The version emerge would install, or the newest if none can be
    pub target: Option<String>,
    /// Whether any version can be installed without changing masks or keywords
    pub visible: bool,
    pub description: String,
    pub homepage: String,
    pub license: String,
    pub versions: Vec<Version>,
    pub installed: Vec<String>,
    pub flags: Vec<Flag>,
    /// Binary packages are in use (getbinpkg, or local ones exist)
    pub binhost: bool,
    /// The enabled flags of each binary build of the target version
    pub binaries: Vec<Vec<String>>,
    /// A prebuilt "-bin" package of the same software
    pub bin_alternative: Option<String>,
    /// Its maintainers' addresses: empty when it has none
    /// (maintainer-needed); None when unknown
    #[serde(default)]
    pub maintainers: Option<Vec<String>>,
    /// The package.mask comment when it is masked for removal
    #[serde(default)]
    pub last_rites: String,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Response {
    Globals(crate::settings::Globals),
    Repos(crate::repos::RepoInfo),
    Why(WhyAnswer),
    Ebuild(EbuildText),
    List {
        arch: String,
        packages: Vec<PkgEntry>,
        /// Repository name -> location
        #[serde(default)]
        repos: std::collections::BTreeMap<String, String>,
    },
    Info(PkgInfo),
    Error {
        request: String,
        message: String,
    },
}

pub struct Bridge {
    requests: Sender<String>,
    pub responses: Receiver<Response>,
    child: Option<Child>,
    /// Requests sent and not answered yet
    outstanding: Arc<AtomicUsize>,
}

/// An ebuild's text, and the installed copy's for comparison
#[derive(Debug, Clone, Deserialize)]
pub struct EbuildText {
    pub cpv: String,
    pub repo: String,
    pub path: String,
    pub text: String,
    /// Empty when nothing of the package is installed
    pub installed_cpv: String,
    pub installed_text: String,
}

/// Why a package is installed: what depends on it, and a path from what
/// was installed on purpose (the world file, or the profile's @system)
#[derive(Debug, Clone, Deserialize)]
pub struct WhyAnswer {
    pub cp: String,
    /// In the world file itself
    pub in_world: bool,
    /// In the profile's @system set
    pub in_system: bool,
    /// Installed packages that depend on it: (cpv, kinds such as
    /// "runtime"/"build", the atom they use)
    pub needed_by: Vec<Needer>,
    /// From a world or @system entry down to the package, when one exists
    pub chain: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Needer {
    pub cpv: String,
    pub kinds: Vec<String>,
    pub atom: String,
    pub in_world: bool,
}

impl Bridge {
    pub fn spawn() -> Result<Self> {
        let mut child = Command::new("python3")
            .args(["-I", "-c", HELPER])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("could not start python3, which is needed to ask Portage")?;
        let mut stdin = child.stdin.take().context("no stdin for the helper")?;
        let stdout = child.stdout.take().context("no stdout for the helper")?;
        let (req_tx, req_rx) = mpsc::channel::<String>();
        let (res_tx, res_rx) = mpsc::channel();
        let outstanding = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&outstanding);

        // One request at a time: write a line, read a line
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            for request in req_rx {
                let fail = |message: &str| Response::Error {
                    request: request.clone(),
                    message: message.to_owned(),
                };
                if writeln!(stdin, "{request}")
                    .and_then(|_| stdin.flush())
                    .is_err()
                {
                    let _ = res_tx.send(fail("the Portage helper stopped"));
                    break;
                }
                let mut line = String::new();
                let response = match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => {
                        let _ = res_tx.send(fail("the Portage helper stopped"));
                        break;
                    }
                    Ok(_) => serde_json::from_str(&line).unwrap_or_else(|e| {
                        fail(&format!("unexpected answer from the Portage helper: {e}"))
                    }),
                };
                counter.fetch_sub(1, Ordering::Relaxed);
                if res_tx.send(response).is_err() {
                    break;
                }
            }
        });

        Ok(Self {
            requests: req_tx,
            responses: res_rx,
            child: Some(child),
            outstanding,
        })
    }

    fn send(&self, request: String) {
        self.outstanding.fetch_add(1, Ordering::Relaxed);
        if self.requests.send(request).is_err() {
            self.outstanding.fetch_sub(1, Ordering::Relaxed);
        }
    }

    /// An answer is still to come
    pub fn waiting(&self) -> bool {
        self.outstanding.load(Ordering::Relaxed) > 0
    }

    pub fn list(&self) {
        self.send("list".into());
    }

    pub fn info(&self, cp: &str) {
        self.send(format!("info {cp}"));
    }

    pub fn globals(&self) {
        self.send("globals".into());
    }

    pub fn repos(&self) {
        self.send("repos".into());
    }

    pub fn ebuild(&self, cpv: &str, repo: &str) {
        self.send(format!("ebuild {cpv} {repo}"));
    }

    pub fn why(&self, cp: &str) {
        self.send(format!("why {cp}"));
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(test)]
impl Bridge {
    /// No helper: requests go nowhere (for tests of the screens)
    pub fn offline() -> Self {
        let (requests, _) = mpsc::channel();
        let (_, responses) = mpsc::channel();
        Bridge {
            requests,
            responses,
            child: None,
            outstanding: Arc::new(AtomicUsize::new(0)),
        }
    }
}
