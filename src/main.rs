mod app;
mod history;
mod news;
mod portage;
mod preflight;
mod repos;
mod runner;
mod security;
mod settings;
mod stage;
mod ui;

use anyhow::Result;
use ratatui::crossterm::event::{DisableMouseCapture, EnableMouseCapture};
use ratatui::crossterm::execute;

const USAGE: &str = "\
emberge - find, configure and install Gentoo packages

Usage: emberge

Search the package tree, see each package's versions, masks and USE flags,
queue packages, switch USE flags and testing keywords, then apply: a preview
shows what emerge would do (prebuilt or compiled), and emerge runs in a pane.

Files written (only these):
  /etc/portage/package.use/zz-emberge
  /etc/portage/package.accept_keywords/zz-emberge

Run it as your user: sudo or doas is used only to write the files and run emerge.
Press ? inside for the keys.";

fn main() -> Result<()> {
    if std::env::args().skip(1).any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return Ok(());
    }
    let bridge = portage::Bridge::spawn()?;
    let mut app = app::App::new(bridge);
    let mut terminal = ratatui::init();
    let _ = execute!(std::io::stdout(), EnableMouseCapture);
    let result = app.run(&mut terminal);
    let _ = execute!(std::io::stdout(), DisableMouseCapture);
    ratatui::restore();
    result
}
