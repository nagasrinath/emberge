//! Runs the apply script (as root, via sudo or doas) on a pseudo-terminal
//! inside the interface: sudo's password prompt and emerge's output appear
//! in a pane, and keys typed there go to them.

use std::io::{Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// What emerge is doing, read from its output
#[derive(Debug, Default, Clone)]
pub struct Progress {
    /// (n, of, package) from ">>> Emerging (n of m) package"
    pub current: Option<(usize, usize, String)>,
    /// When the current package started
    pub since: Option<Instant>,
    pub completed: usize,
    /// "IMPORTANT: 2 config files in '/etc' need updating."
    pub config_note: Option<String>,
    /// The first " * ERROR: ..." line
    pub error: Option<String>,
    /// Every package being built now (several with --jobs): (n, package,
    /// started)
    pub running: Vec<(usize, String, Instant)>,
}

/// (n, m, rest) from "(3 of 12) cat/pkg-1.0::gentoo"
fn counted(rest: &str) -> Option<(usize, usize, String)> {
    let (counts, package) = rest.split_once('(').and_then(|(_, r)| r.split_once(')'))?;
    let mut nums = counts
        .split(" of ")
        .filter_map(|n| n.trim().parse::<usize>().ok());
    Some((nums.next()?, nums.next()?, package.trim().to_owned()))
}

impl Progress {
    fn line(&mut self, line: &str) {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix(">>> Emerging") {
            // ">>> Emerging (3 of 12) cat/pkg-1.0::gentoo" or "Emerging binary (3 of 12) ..."
            if let Some((n, m, package)) = counted(rest) {
                let short = package.split("::").next().unwrap_or(&package).to_owned();
                self.running.retain(|(k, _, _)| *k != n);
                self.running.push((n, short, Instant::now()));
                self.current = Some((n, m, package));
                self.since = Some(Instant::now());
            }
        } else if let Some(rest) = line.strip_prefix(">>> Completed") {
            self.completed += 1;
            if let Some((n, _, _)) = counted(rest) {
                self.running.retain(|(k, _, _)| *k != n);
            }
        } else if line.contains("IMPORTANT:") && line.contains("config file") {
            self.config_note = Some(line.trim_start_matches(['*', ' ']).to_owned());
        } else if line.starts_with("* ERROR:") && self.error.is_none() {
            self.error = Some(line.trim_start_matches(['*', ' ']).to_owned());
        }
    }
}

/// Removes terminal escape sequences, for reading progress from the output
pub fn strip_escapes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                // CSI: parameters, then one final byte in @..~
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            } else {
                chars.next();
            }
        } else if c != '\r' {
            out.push(c);
        }
    }
    out
}

pub struct Runner {
    pub parser: Arc<Mutex<vt100::Parser>>,
    pub progress: Arc<Mutex<Progress>>,
    writer: Box<dyn Write + Send>,
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send + Sync>,
    pub started: Instant,
    /// Set when the script ends: success, and how long it took
    pub finished: Option<(bool, Duration)>,
    size: (u16, u16),
    /// Rows scrolled back from the bottom
    pub scroll: usize,
    /// Counts the reads of output, so the screen is redrawn only when some came
    output: Arc<AtomicU64>,
    output_seen: u64,
    /// Stop once these jobs (by their n) are done: "stop after the current
    /// package"
    pub stop_after: Option<Vec<usize>>,
    /// emberge interrupted emerge, as asked
    pub stopped: bool,
}

impl Runner {
    pub fn start(script: &str, prefix: Option<&str>, rows: u16, cols: u16) -> Result<Self> {
        let size = PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        };
        let pair = native_pty_system()
            .openpty(size)
            .context("could not open a pseudo-terminal")?;
        let mut cmd = match prefix {
            Some(p) => {
                let mut c = CommandBuilder::new(p);
                c.arg("sh");
                c
            }
            None => CommandBuilder::new("sh"),
        };
        cmd.args(["-c", script]);
        cmd.cwd("/");
        let child = pair
            .slave
            .spawn_command(cmd)
            .context("could not start the script")?;
        drop(pair.slave);

        let parser = Arc::new(Mutex::new(vt100::Parser::new(rows, cols, 10_000)));
        let progress = Arc::new(Mutex::new(Progress::default()));
        let output = Arc::new(AtomicU64::new(0));
        let mut reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;
        {
            let parser = Arc::clone(&parser);
            let progress = Arc::clone(&progress);
            let output = Arc::clone(&output);
            thread::spawn(move || {
                let mut buf = [0u8; 8192];
                let mut pending = String::new();
                loop {
                    let n = match reader.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    if let Ok(mut p) = parser.lock() {
                        p.process(&buf[..n]);
                    }
                    output.fetch_add(1, Ordering::Relaxed);
                    pending.push_str(&String::from_utf8_lossy(&buf[..n]));
                    while let Some(at) = pending.find('\n') {
                        let line: String = pending.drain(..=at).collect();
                        if let Ok(mut p) = progress.lock() {
                            p.line(&strip_escapes(&line));
                        }
                    }
                }
            });
        }
        Ok(Self {
            parser,
            progress,
            writer,
            master: pair.master,
            child,
            started: Instant::now(),
            finished: None,
            size: (rows, cols),
            scroll: 0,
            output,
            output_seen: 0,
            stop_after: None,
            stopped: false,
        })
    }

    /// Notices the end of the script
    /// Whether anything changed: output came, or the script ended
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        if self.finished.is_none() {
            if let Ok(Some(status)) = self.child.try_wait() {
                self.finished = Some((status.success(), self.started.elapsed()));
                changed = true;
            }
        }
        if self.finished.is_none() {
            self.check_stop();
        }
        let output = self.output.load(Ordering::Relaxed);
        if output != self.output_seen {
            self.output_seen = output;
            changed = true;
        }
        changed
    }

    /// Asks to stop once the packages building now are done, or takes the
    /// request back. With nothing building yet, stops now. Returns whether
    /// a stop is now asked for.
    pub fn toggle_stop_after(&mut self) -> bool {
        if self.finished.is_some() {
            return false;
        }
        if self.stop_after.take().is_some() {
            return false;
        }
        let running: Vec<usize> = self
            .progress
            .lock()
            .map(|p| p.running.iter().map(|(n, _, _)| *n).collect())
            .unwrap_or_default();
        if running.is_empty() {
            self.interrupt();
        } else {
            self.stop_after = Some(running);
        }
        true
    }

    /// Ctrl-C, as if typed in the pane: emerge stops cleanly where it is
    fn interrupt(&mut self) {
        let _ = self.writer.write_all(b"\x03");
        let _ = self.writer.flush();
        self.stopped = true;
    }

    /// Stops when the jobs it waits for are done
    fn check_stop(&mut self) {
        let Some(waiting) = &self.stop_after else {
            return;
        };
        let busy = self
            .progress
            .lock()
            .map(|p| p.running.iter().any(|(n, _, _)| waiting.contains(n)))
            .unwrap_or(false);
        if !busy {
            self.stop_after = None;
            self.interrupt();
        }
    }

    /// The last lines of output, for the log
    pub fn tail(&self, lines: usize) -> String {
        let Ok(p) = self.parser.lock() else {
            return String::new();
        };
        let text = p.screen().contents();
        let kept: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        kept[kept.len().saturating_sub(lines)..].join("\n")
    }

    /// Stops the script and what it started (on quit or a crash)
    pub fn kill(&mut self) {
        if self.finished.is_none() {
            let _ = self.child.kill();
        }
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        if (rows, cols) == self.size || rows == 0 || cols == 0 {
            return;
        }
        self.size = (rows, cols);
        let _ = self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
        if let Ok(mut p) = self.parser.lock() {
            p.screen_mut().set_size(rows, cols);
        }
    }

    pub fn scroll_by(&mut self, delta: isize) {
        let max = 10_000isize;
        self.scroll = (self.scroll as isize + delta).clamp(0, max) as usize;
        if let Ok(mut p) = self.parser.lock() {
            p.screen_mut().set_scrollback(self.scroll);
            // vt100 caps it at the lines it has
            self.scroll = p.screen().scrollback();
        }
    }

    /// Sends pasted text to the program, marked as a paste when it asked for that
    pub fn send_paste(&mut self, text: &str) {
        let bracketed = self
            .parser
            .lock()
            .is_ok_and(|p| p.screen().bracketed_paste());
        let mut bytes = Vec::new();
        if bracketed {
            bytes.extend_from_slice(b"\x1b[200~");
        }
        bytes.extend_from_slice(text.replace('\n', "\r").as_bytes());
        if bracketed {
            bytes.extend_from_slice(b"\x1b[201~");
        }
        let _ = self.writer.write_all(&bytes);
        let _ = self.writer.flush();
    }

    /// Sends a key to the program on the pseudo-terminal
    pub fn send_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let bytes: Vec<u8> = match key.code {
            KeyCode::Char(c) if ctrl => vec![(c.to_ascii_lowercase() as u8) & 0x1f],
            KeyCode::Char(c) => c.to_string().into_bytes(),
            KeyCode::Enter => b"\r".to_vec(),
            KeyCode::Backspace => vec![0x7f],
            KeyCode::Tab => b"\t".to_vec(),
            KeyCode::Esc => vec![0x1b],
            KeyCode::Up => b"\x1b[A".to_vec(),
            KeyCode::Down => b"\x1b[B".to_vec(),
            KeyCode::Right => b"\x1b[C".to_vec(),
            KeyCode::Left => b"\x1b[D".to_vec(),
            _ => return,
        };
        // Typing returns to the live output
        if self.scroll > 0 {
            self.scroll_by(-(self.scroll as isize));
        }
        let _ = self.writer.write_all(&bytes);
        let _ = self.writer.flush();
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        if self.finished.is_none() {
            let _ = self.child.kill();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stops_after_the_current_package() {
        // A fake emerge: two packages, and a trap that reports Ctrl-C
        let script = "trap 'echo interrupted; exit 130' INT; echo '>>> Emerging (1 of 2) a/b-1::gentoo'; sleep 0.6; echo '>>> Completed (1 of 2) a/b-1::gentoo'; echo '>>> Emerging (2 of 2) a/c-1::gentoo'; sleep 5; echo never";
        let mut r = Runner::start(script, None, 10, 60).unwrap();
        let start = std::time::Instant::now();
        while r.progress.lock().unwrap().running.is_empty() {
            assert!(start.elapsed() < std::time::Duration::from_secs(5));
            r.poll();
            thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(r.toggle_stop_after());
        assert_eq!(r.stop_after, Some(vec![1]));
        while r.finished.is_none() {
            assert!(
                start.elapsed() < std::time::Duration::from_secs(4),
                "did not stop"
            );
            r.poll();
            thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(r.stopped);
        assert!(r.progress.lock().unwrap().completed == 1);
        assert!(!r.tail(20).contains("never"));
    }

    #[test]
    fn follows_parallel_jobs() {
        let mut p = Progress::default();
        p.line(">>> Emerging (1 of 3) dev-libs/a-1::gentoo");
        p.line(">>> Emerging binary (2 of 3) dev-libs/b-2::gentoo");
        assert_eq!(p.running.len(), 2);
        p.line(">>> Completed (1 of 3) dev-libs/a-1::gentoo");
        assert_eq!(p.running.len(), 1);
        assert_eq!(p.running[0].1, "dev-libs/b-2");
        assert_eq!(p.completed, 1);
    }

    #[test]
    fn runs_a_script_in_a_pty() {
        let mut r = Runner::start("echo hello from the pane; exit 3", None, 10, 60).unwrap();
        let mut changed = false;
        for _ in 0..200 {
            changed |= r.poll();
            if r.finished.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        // The last output may land just after the exit
        std::thread::sleep(Duration::from_millis(50));
        changed |= r.poll();
        assert!(changed);
        assert_eq!(r.finished.map(|(ok, _)| ok), Some(false));
        assert!(r.tail(5).contains("hello from the pane"), "{}", r.tail(5));
        // Nothing new: no redraw needed
        assert!(!r.poll());
    }

    fn wait_for(runner: &mut Runner, text: &str) -> bool {
        for _ in 0..100 {
            runner.poll();
            let screen = runner.parser.lock().unwrap().screen().contents();
            if screen.contains(text) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        false
    }

    #[test]
    fn runs_a_script_on_a_pty_and_takes_keys() {
        let script = "echo '>>> Emerging (1 of 2) app-misc/foo-1::gentoo'; printf 'Answer? '; read a; echo \"got $a\"; exit 3";
        let mut runner = Runner::start(script, None, 10, 60).unwrap();
        assert!(wait_for(&mut runner, "Answer?"));
        for c in "yes".chars() {
            runner.send_key(KeyEvent::from(KeyCode::Char(c)));
        }
        runner.send_key(KeyEvent::from(KeyCode::Enter));
        assert!(wait_for(&mut runner, "got yes"));
        for _ in 0..100 {
            runner.poll();
            if runner.finished.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        assert_eq!(
            runner.finished.map(|(ok, _)| ok),
            Some(false),
            "exit 3 is a failure"
        );
        let progress = runner.progress.lock().unwrap().clone();
        assert_eq!(progress.current.map(|c| (c.0, c.1)), Some((1, 2)));
    }

    #[test]
    fn reads_progress() {
        let mut p = Progress::default();
        p.line(&strip_escapes(
            "\x1b[32m>>>\x1b[0m Emerging (3 of 12) net-p2p/transmission-4.1.4::gentoo\r\n",
        ));
        assert_eq!(
            p.current,
            Some((3, 12, "net-p2p/transmission-4.1.4::gentoo".into()))
        );
        p.line(">>> Emerging binary (4 of 12) dev-libs/foo-1-1::gentoo");
        assert_eq!(p.current.as_ref().map(|c| c.0), Some(4));
        p.line(">>> Completed (4 of 12) dev-libs/foo-1-1::gentoo");
        assert_eq!(p.completed, 1);
        p.line(" * IMPORTANT: 2 config files in '/etc' need updating.");
        assert!(p
            .config_note
            .as_deref()
            .unwrap()
            .starts_with("IMPORTANT: 2 config files"));
        p.line(" * ERROR: app-misc/foo-1::gentoo failed (compile phase):");
        assert!(p
            .error
            .as_deref()
            .unwrap()
            .starts_with("ERROR: app-misc/foo"));
    }
}
