//! emberge --plain: the same answers as the screens, as plain labelled text,
//! for scripts, pipes and screen readers. Read-only: nothing here changes
//! the system.

use anyhow::{bail, Context, Result};

use crate::portage::{Bridge, PkgEntry, Response};

const USAGE: &str = "\
Usage: emberge --plain <command>

  search <words>    packages whose name or description has every word
  info <cat/pkg>    versions, masks and USE flags, with where each comes from
  why <cat/pkg>     why an installed package is installed, and what needs it
  news              Gentoo's news items, unread first
  security          security advisories that affect this system (glsa-check)

Nothing is changed: use the screens (emberge) to change things.";

pub fn run(args: &[String]) -> Result<()> {
    let Some((command, rest)) = args.split_first() else {
        println!("{USAGE}");
        return Ok(());
    };
    let rest = rest.join(" ");
    match command.as_str() {
        "search" => search(&rest),
        "info" => info(rest.trim()),
        "why" => why(rest.trim()),
        "news" => news(),
        "security" => security(),
        "help" | "-h" | "--help" => {
            println!("{USAGE}");
            Ok(())
        }
        other => bail!("unknown command {other}\n\n{USAGE}"),
    }
}

/// Sends one request and waits for its answer
fn ask(bridge: &Bridge, send: impl FnOnce(&Bridge)) -> Result<Response> {
    send(bridge);
    let answer = bridge
        .responses
        .recv()
        .context("the Portage helper stopped")?;
    if let Response::Error { message, .. } = answer {
        bail!(message);
    }
    Ok(answer)
}

fn packages(bridge: &Bridge) -> Result<Vec<PkgEntry>> {
    match ask(bridge, Bridge::list)? {
        Response::List { packages, .. } => Ok(packages),
        _ => bail!("unexpected answer"),
    }
}

fn search(query: &str) -> Result<()> {
    let bridge = Bridge::spawn()?;
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let mut found = 0;
    for p in packages(&bridge)? {
        let hay = format!("{} {}", p.cp, p.desc).to_lowercase();
        if words.iter().all(|w| hay.contains(w.as_str())) {
            let state = if p.installed {
                "installed"
            } else {
                "not installed"
            };
            println!("{}: {state}. {}", p.cp, p.desc);
            found += 1;
        }
    }
    println!("{found} packages found.");
    Ok(())
}

fn info(cp: &str) -> Result<()> {
    if !cp.contains('/') {
        bail!("give the package as category/name, such as app-editors/neovim");
    }
    let bridge = Bridge::spawn()?;
    let info = match ask(&bridge, |b| b.info(cp))? {
        Response::Info(info) => info,
        _ => bail!("unexpected answer"),
    };
    println!("Package: {}", info.cp);
    println!("Description: {}", info.description);
    println!("Homepage: {}", info.homepage);
    println!("License: {}", info.license);
    match info.installed.as_slice() {
        [] => println!("Installed: no"),
        list => println!("Installed: {}", list.join(", ")),
    }
    if let Some(target) = &info.target {
        println!("Would install: {target}");
    }
    println!("Versions:");
    for v in &info.versions {
        let state = if v.masks.is_empty() {
            "available".to_owned()
        } else {
            format!("masked: {}", v.masks.join(", "))
        };
        let installed = if v.installed { ", installed" } else { "" };
        println!(
            "  {} (slot {}, from {}): {state}{installed}",
            v.version, v.slot, v.repo
        );
    }
    if !info.flags.is_empty() {
        println!("USE flags:");
        for fl in &info.flags {
            let on = if fl.enabled { "on" } else { "off" };
            let differs = match fl.installed {
                Some(i) if i != fl.enabled => ", installed copy has it the other way",
                _ => "",
            };
            println!(
                "  {}: {on}, set by {}{differs}. {}",
                fl.name, fl.origin, fl.desc
            );
        }
    }
    Ok(())
}

fn why(cp: &str) -> Result<()> {
    let bridge = Bridge::spawn()?;
    let a = match ask(&bridge, |b| b.why(cp))? {
        Response::Why(a) => a,
        _ => bail!("unexpected answer"),
    };
    if a.in_world {
        println!("{cp} is in the world file: installed on purpose.");
    } else if a.in_system {
        println!("{cp} is part of the profile's system set.");
    } else if a.needed_by.is_empty() {
        println!("Nothing needs {cp} and it is not in the world file.");
    } else {
        println!("{cp} was pulled in as a dependency.");
    }
    if a.chain.len() > 1 {
        println!("Installed because of: {}", a.chain.join(", which needs "));
    }
    if !a.needed_by.is_empty() {
        println!("Needed by {} installed packages:", a.needed_by.len());
        for n in &a.needed_by {
            let world = if n.in_world {
                ", in the world file"
            } else {
                ""
            };
            println!("  {} ({}){world}", n.cpv, n.kinds.join(" and "));
        }
    }
    Ok(())
}

fn news() -> Result<()> {
    let bridge = Bridge::spawn()?;
    let repos = match ask(&bridge, Bridge::list)? {
        Response::List { repos, .. } => repos,
        _ => bail!("unexpected answer"),
    };
    let mut items = crate::news::load(&repos);
    items.sort_by_key(|n| !n.unread);
    if items.is_empty() {
        println!("No news items.");
    }
    for n in items {
        let state = if n.unread { "Unread" } else { "Read" };
        println!("{state}: {} ({}, {})", n.title, n.posted, n.repo);
    }
    Ok(())
}

fn security() -> Result<()> {
    let advisories = crate::security::check().map_err(anyhow::Error::msg)?;
    if advisories.is_empty() {
        println!("No security advisory affects this system.");
    }
    for a in advisories {
        println!("GLSA {}: {}. Packages: {}", a.id, a.title, a.packages);
    }
    Ok(())
}
