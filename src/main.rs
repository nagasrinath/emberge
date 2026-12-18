mod app;
mod config;
mod history;
mod keys;
mod news;
mod plain;
mod portage;
mod preflight;
mod repos;
mod runner;
mod security;
mod settings;
mod stage;
mod theme;
mod ui;

use anyhow::Result;
use ratatui::crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use ratatui::crossterm::execute;

const USAGE: &str = "\
emberge - find, configure and install Gentoo packages

Usage: emberge [--theme auto|dark|light|mono] [--no-color]
       emberge --plain <command>   text output for scripts and screen readers
       emberge --dump-config       an example config with every key
       emberge --config-path       where the config file is read from

Search the package tree, see each package's versions, masks and USE flags,
queue packages, switch USE flags and testing keywords, then apply: a preview
shows what emerge would do (prebuilt or compiled), and emerge runs in a pane.

Files written (only these, after a preview):
  /etc/portage/package.{use,accept_keywords,mask,unmask,license,env}/zz-emberge
  /etc/portage/env/emberge-*.conf, for the build settings (E)
  /etc/portage/make.conf, from the settings screen (G), with a backup

Run it as your user: sudo or doas is used only to write the files and run emerge.
Press ? inside for the keys.";

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut forced_theme = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            "--version" | "-V" => {
                println!("emberge {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--dump-config" => {
                print!("{}", config::example());
                return Ok(());
            }
            "--config-path" => {
                println!("{}", config::path().display());
                return Ok(());
            }
            "--no-color" | "--no-colour" => forced_theme = Some("mono".to_owned()),
            "--theme" => {
                i += 1;
                forced_theme = args.get(i).cloned();
            }
            arg if arg.starts_with("--theme=") => {
                forced_theme = Some(arg["--theme=".len()..].to_owned())
            }
            "--plain" | "plain" => return plain::run(&args[i + 1..]),
            other => {
                eprintln!("emberge: unknown option {other} (see --help)");
                std::process::exit(2);
            }
        }
        i += 1;
    }
    // Before the screen is taken over: the theme may ask the terminal for
    // its background colour
    let loaded = config::load(forced_theme.as_deref());
    let bridge = portage::Bridge::spawn()?;
    let mut app = app::App::new(bridge);
    app.keys = loaded.keys;
    app.mouse = loaded.config.ui.mouse;
    app.notify = loaded.config.ui.notify;
    app.screen_reader = loaded.config.ui.screen_reader;
    app.config_problems(&loaded.problems);
    // ratatui's own hook (set by init) leaves raw mode and the alternate
    // screen first; this one then hands back the mouse, so a crash never
    // leaves the shell printing mouse codes. The emerge pane's processes get
    // a hangup when its terminal closes with the program.
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(
            std::io::stdout(),
            PopKeyboardEnhancementFlags,
            DisableMouseCapture,
            DisableBracketedPaste
        );
        previous(info);
    }));
    let mut terminal = ratatui::init();
    if app.mouse {
        let _ = execute!(std::io::stdout(), EnableMouseCapture);
    }
    let _ = execute!(std::io::stdout(), EnableBracketedPaste);
    // Unambiguous keys (Esc at once, Ctrl-I apart from Tab) where the
    // terminal speaks the kitty keyboard protocol; set after entering the
    // alternate screen, which keeps its own setting. Not asked first: the
    // question waits 2 seconds for terminals that never answer, and the
    // others ignore the request. The Linux console reads it differently.
    let term = std::env::var("TERM").unwrap_or_default();
    let enhanced = !(term.is_empty() || term.starts_with("linux") || term == "dumb");
    if enhanced {
        let _ = execute!(
            std::io::stdout(),
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
        );
    }
    let result = app.run(&mut terminal);
    if enhanced {
        let _ = execute!(std::io::stdout(), PopKeyboardEnhancementFlags);
    }
    let _ = execute!(
        std::io::stdout(),
        DisableMouseCapture,
        DisableBracketedPaste
    );
    ratatui::restore();
    result
}
