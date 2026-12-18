//! Talks to Portage through a long-running Python helper (helper.py), so that
//! masks, keywords and USE flags are worked out by Portage itself.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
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
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Response {
    Globals(crate::settings::Globals),
    Repos(crate::repos::RepoInfo),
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
    child: Child,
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
                if res_tx.send(response).is_err() {
                    break;
                }
            }
        });

        Ok(Self {
            requests: req_tx,
            responses: res_rx,
            child,
        })
    }

    pub fn list(&self) {
        let _ = self.requests.send("list".into());
    }

    pub fn info(&self, cp: &str) {
        let _ = self.requests.send(format!("info {cp}"));
    }

    pub fn globals(&self) {
        let _ = self.requests.send("globals".into());
    }

    pub fn repos(&self) {
        let _ = self.requests.send("repos".into());
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
