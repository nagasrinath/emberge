//! Drawing. Colours follow emerge: enabled flags red, disabled blue.

use std::collections::BTreeSet;

use ratatui::prelude::*;
use ratatui::widgets::{
    Block, Cell, Clear, Gauge, List, ListItem, ListState, Paragraph, Row, Table, Wrap,
};

use crate::app::{
    bin_status, missing_licenses, App, BinStatus, Focus, Mark, Mode, PendingItem, PreviewView,
    Section, VersionMark,
};
use crate::history::{self, History};
use crate::portage::PkgInfo;
use crate::runner::Runner;
use crate::settings::{self, Source, MAKE_CONF};

pub fn draw(f: &mut Frame, app: &mut App) {
    let [search, body, status] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(8),
        Constraint::Length(1),
    ])
    .areas(f.area());
    // Side by side when there is room, else the list above the details
    let [left, right] = if body.width >= 100 {
        Layout::horizontal([Constraint::Percentage(35), Constraint::Percentage(65)]).areas(body)
    } else {
        Layout::vertical([Constraint::Percentage(35), Constraint::Percentage(65)]).areas(body)
    };

    draw_search(f, app, search);
    draw_list(f, app, left);
    draw_details(f, app, right);
    draw_status(f, app, status);

    match &mut app.mode {
        Mode::Preview(view) => draw_preview(f, view),
        Mode::Running(runner) => draw_running(f, runner, app.build_times.as_ref()),
        Mode::Pending => draw_pending(f, app),
        Mode::News => draw_news(f, app),
        Mode::Security => draw_security(f, app),
        Mode::Settings => draw_settings(f, app),
        Mode::Overlays => draw_overlays(f, app),
        Mode::Help => draw_help(f),
        Mode::Normal => {}
    }
}

fn block(title: String, focused: bool) -> Block<'static> {
    let colour = if focused {
        Color::Cyan
    } else {
        Color::DarkGray
    };
    Block::bordered()
        .title(title)
        .border_style(Style::new().fg(colour))
}

fn dim() -> Style {
    Style::new().fg(Color::DarkGray)
}

fn yellow() -> Style {
    Style::new().fg(Color::Yellow)
}

fn green() -> Style {
    Style::new().fg(Color::Green)
}

fn draw_search(f: &mut Frame, app: &App, area: Rect) {
    let focused = app.focus == Focus::Search;
    let line = if app.query.is_empty() && !focused {
        Line::styled("Press / to search", dim())
    } else if app.query.is_empty() {
        Line::from(vec![
            Span::styled("█", Style::new().fg(Color::Cyan)),
            Span::styled(
                " type a package name · ↑↓ move · Enter opens its flags · Esc for commands",
                dim(),
            ),
        ])
    } else {
        let cursor = if focused { "█" } else { "" };
        Line::from(vec![
            Span::raw(app.query.clone()),
            Span::styled(cursor, Style::new().fg(Color::Cyan)),
        ])
    };
    f.render_widget(
        Paragraph::new(line).block(block(" Search ".into(), focused)),
        area,
    );
}

fn draw_list(f: &mut Frame, app: &mut App, area: Rect) {
    app.areas.list = area;
    let height = area.height.saturating_sub(2) as usize;
    app.page = height.max(1);
    if app.selected < app.offset {
        app.offset = app.selected;
    }
    if height > 0 && app.selected >= app.offset + height {
        app.offset = app.selected + 1 - height;
    }

    // Only the visible rows are built: the list has over 20,000 packages
    let query = app.query.to_lowercase();
    let items: Vec<ListItem> = app
        .filtered
        .iter()
        .skip(app.offset)
        .take(height)
        .map(|&i| {
            let p = &app.packages[i];
            let (cat, name) = p.cp.split_once('/').unwrap_or(("", &p.cp));
            let mark = if app.queue.contains(&p.cp) {
                Span::styled("+ ", yellow().bold())
            } else if app.remove.contains(&p.cp) {
                Span::styled("− ", Style::new().fg(Color::Red).bold())
            } else if p.installed {
                Span::styled("● ", green())
            } else {
                Span::raw("  ")
            };
            let mut spans = vec![mark, Span::styled(format!("{cat}/"), dim())];
            spans.extend(highlight(name, &query));
            if !p.desc.is_empty() {
                spans.push(Span::styled(format!("  {}", p.desc), dim()));
            }
            ListItem::new(Line::from(spans))
        })
        .collect();

    let title = if app.loading {
        " Packages (loading…) ".to_owned()
    } else {
        let only = if app.installed_only {
            ", installed only"
        } else {
            ""
        };
        let refresh = if app.refreshing { " ⟳" } else { "" };
        format!(" Packages ({}{only}){refresh} ", app.filtered.len())
    };
    let list = List::new(items)
        .block(block(title, app.focus == Focus::List))
        .highlight_style(Style::new().reversed());
    let mut state = ListState::default();
    if !app.filtered.is_empty() {
        state.select(Some(app.selected - app.offset));
    }
    f.render_stateful_widget(list, area, &mut state);
}

/// The name with the part matching the search in bold
fn highlight(name: &str, query: &str) -> Vec<Span<'static>> {
    if !query.is_empty() {
        if let Some(at) = name.to_lowercase().find(query) {
            if name.is_char_boundary(at) && name.is_char_boundary(at + query.len()) {
                return vec![
                    Span::raw(name[..at].to_owned()),
                    Span::styled(
                        name[at..at + query.len()].to_owned(),
                        Style::new().bold().underlined(),
                    ),
                    Span::raw(name[at + query.len()..].to_owned()),
                ];
            }
        }
    }
    vec![Span::raw(name.to_owned())]
}

fn message(f: &mut Frame, area: Rect, text: String, style: Style) {
    let p = Paragraph::new(Line::styled(text, style))
        .wrap(Wrap { trim: false })
        .block(block(" Package ".into(), false));
    f.render_widget(p, area);
}

fn binary_line(info: &PkgInfo, status: &BinStatus) -> Option<Line<'static>> {
    let label = Span::styled("Binary     ", dim());
    let line = match status {
        BinStatus::Unused => return None,
        BinStatus::Upstream => Line::from(vec![
            label,
            Span::styled("upstream binary: nothing to compile", green()),
        ]),
        BinStatus::Prebuilt => Line::from(vec![
            label,
            Span::styled("prebuilt on the binhost", green()),
        ]),
        BinStatus::NoBuild => {
            let mut spans = vec![
                label,
                Span::styled("none on the binhost: compiles", yellow()),
            ];
            if let Some(alt) = &info.bin_alternative {
                spans.push(Span::raw(format!(" · prebuilt alternative: {alt}")));
            }
            Line::from(spans)
        }
        BinStatus::Compiles(diff) => Line::from(vec![
            label,
            Span::styled("compiles", yellow()),
            Span::raw(format!(": nearest build differs in {}", diff.join(" "))),
            Span::styled("  (b matches it)", dim()),
        ]),
    };
    Some(line)
}

fn draw_details(f: &mut Frame, app: &mut App, area: Rect) {
    let Some(current) = app.current_cp().map(str::to_owned) else {
        let text = if app.loading {
            "Loading the package list from Portage…"
        } else {
            "No package matches the search."
        };
        return message(f, area, text.into(), dim());
    };
    if let Some(err) = app.failed.get(&current) {
        return message(
            f,
            area,
            format!("{current}: {err}"),
            Style::new().fg(Color::Red),
        );
    }
    // Until the new details arrive, the previous ones stay (no flashing)
    let (info, stale) = match app.cache.get(&current) {
        Some(info) => {
            app.last_shown = Some(current.clone());
            (info.clone(), false)
        }
        None => match app.last_shown.as_ref().and_then(|cp| app.cache.get(cp)) {
            Some(info) => (info.clone(), true),
            None => return message(f, area, format!("Loading {current}…"), dim()),
        },
    };
    let cp = info.cp.clone();
    let on = app.flags_on(&cp, &info, None);
    let status = bin_status(&info, &on);
    let compile_flags: BTreeSet<String> = match &status {
        BinStatus::Compiles(diff) => diff.iter().map(|d| d[1..].to_owned()).collect(),
        _ => BTreeSet::new(),
    };

    // Header
    let mut header = vec![
        Line::from(vec![
            Span::styled(info.cp.clone(), Style::new().bold()),
            Span::raw(
                info.target
                    .as_deref()
                    .map(|v| format!("  {v}"))
                    .unwrap_or_default(),
            ),
        ]),
        Line::raw(info.description.clone()),
        Line::styled(info.homepage.clone(), dim()),
        Line::from(vec![
            Span::styled("License    ", dim()),
            Span::raw(info.license.clone()),
        ]),
        Line::from(vec![
            Span::styled("Installed  ", dim()),
            if info.installed.is_empty() {
                Span::raw("no")
            } else {
                Span::styled(info.installed.join(", "), green())
            },
        ]),
    ];
    header.extend(binary_line(&info, &status));
    if app.queue.contains(&cp) {
        header.push(Line::styled(
            "Queued for installation: A applies, c lists all changes",
            yellow(),
        ));
    }
    if app.remove.contains(&cp) {
        header.push(Line::styled(
            "Marked for removal: the preview (A) shows whether other packages need it",
            Style::new().fg(Color::Red),
        ));
    }
    if app.pending.keywords.contains(&cp) {
        let staged = if app.saved.keywords.contains(&cp) {
            ""
        } else {
            " (staged)"
        };
        header.push(Line::styled(
            format!("Testing versions (~{}) accepted{staged}", app.arch),
            yellow(),
        ));
    } else if app.saved.keywords.contains(&cp) {
        header.push(Line::styled(
            "Testing versions no longer accepted after applying",
            yellow(),
        ));
    } else if !info.visible {
        header.push(Line::styled(
            format!("No version can be installed now: see Status below. If it says ~{}, t accepts testing versions.", app.arch),
            Style::new().fg(Color::Red),
        ));
    }

    let header_h = header.len() as u16 + 2;
    let versions_h = (info.versions.len() as u16 + 3).min(8);
    let [head, vers, flags, desc] = Layout::vertical([
        Constraint::Length(header_h),
        Constraint::Length(versions_h),
        Constraint::Min(3),
        Constraint::Length(5),
    ])
    .areas(area);

    let head_title = if stale {
        Span::styled(
            format!(" Loading {current}… "),
            Style::new().fg(Color::Cyan),
        )
    } else {
        Span::raw(" Package ")
    };
    f.render_widget(
        Paragraph::new(header)
            .wrap(Wrap { trim: false })
            .block(Block::bordered().title(head_title).border_style(dim())),
        head,
    );

    // Versions, newest first. i = installed, > = what emerge would install
    let accepted = app.pending.licenses.get(&cp);
    let saved_accepted = app.saved.licenses.get(&cp);
    let rows: Vec<Row> = info
        .versions
        .iter()
        .rev()
        .map(|v| {
            let mark = app.version_mark(&cp, &info, &v.version);
            let needs = missing_licenses(&v.masks);
            let covered = |a: Option<&BTreeSet<String>>| {
                !needs.is_empty() && a.is_some_and(|a| needs.iter().all(|l| a.contains(l)))
            };
            let target = info.target.as_deref() == Some(v.version.as_str());
            let marker = format!(
                "{}{}",
                if v.installed { "i" } else { " " },
                if target { ">" } else { " " }
            );
            let mut status = vec![if v.masks.is_empty() {
                Span::styled("ok", green())
            } else {
                Span::styled(v.masks.join(", "), yellow())
            }];
            let note = match mark {
                VersionMark::MaskStaged => Some(("  → mask (staged)", yellow().bold())),
                VersionMark::UnmaskStaged => Some(("  → unmask (staged)", yellow().bold())),
                VersionMark::ResetStaged => {
                    Some(("  → as the repository has it (staged)", yellow()))
                }
                VersionMark::Masked => Some(("  by emberge", dim())),
                VersionMark::Unmasked => Some(("  unmasked by emberge", dim())),
                VersionMark::None => None,
            };
            if let Some((text, style)) = note {
                status.push(Span::styled(text, style));
            }
            if covered(accepted) && !covered(saved_accepted) {
                status.push(Span::styled(
                    "  → license accepted (staged)",
                    yellow().bold(),
                ));
            }
            Row::new(vec![
                Cell::from(marker),
                Cell::from(v.version.clone()),
                Cell::from(v.slot.clone()),
                Cell::from(v.repo.clone()),
                Cell::from(Line::from(status)),
            ])
        })
        .collect();
    let table = Table::new(
        rows,
        [
            Constraint::Length(2),
            Constraint::Length(18),
            Constraint::Length(8),
            Constraint::Length(16),
            Constraint::Min(10),
        ],
    )
    .header(
        Row::new(vec!["", "Version", "Slot", "Repository", "Status"]).style(Style::new().bold()),
    )
    .block(block(
        " Versions (i installed, > would be installed) ".into(),
        app.focus == Focus::Versions && !stale,
    ))
    .row_highlight_style(if app.focus == Focus::Versions {
        Style::new().reversed()
    } else {
        Style::new()
    });
    f.render_stateful_widget(table, vers, &mut app.versions);

    // USE flags
    app.areas.flags = flags;
    let focused = app.focus == Focus::Flags && !stale;
    if info.flags.is_empty() {
        f.render_widget(
            Paragraph::new(Line::styled("This package has no USE flags.", dim()))
                .block(block(" USE flags ".into(), focused)),
            flags,
        );
    } else {
        let width = info
            .flags
            .iter()
            .map(|fl| fl.name.len())
            .max()
            .unwrap_or(0)
            .min(30);
        let items: Vec<ListItem> = info
            .flags
            .iter()
            .map(|fl| {
                let (on, mark) = app.flag_state(&cp, fl);
                let name_style = if fl.locked() {
                    dim()
                } else if on {
                    Style::new().fg(Color::Red).bold()
                } else {
                    Style::new().fg(Color::Blue)
                };
                let mut spans = vec![
                    Span::styled(
                        if on { "[x] " } else { "[ ] " },
                        if fl.locked() { dim() } else { Style::new() },
                    ),
                    Span::styled(format!("{:<width$}", fl.name), name_style),
                    Span::raw("  "),
                ];
                spans.push(match mark {
                    Mark::Staged => Span::styled("changed", yellow().bold()),
                    Mark::Removed => Span::styled("back to the default after applying", yellow()),
                    Mark::Saved => Span::styled("emberge", dim()),
                    Mark::None => Span::styled(fl.origin.clone(), dim()),
                });
                if compile_flags.contains(&fl.name) {
                    spans.push(Span::styled(
                        "  ⚙ differs from the binary",
                        Style::new().fg(Color::Magenta),
                    ));
                } else if fl.installed.is_some_and(|inst| inst != on) {
                    spans.push(Span::styled(
                        "  ≠ installed",
                        Style::new().fg(Color::Magenta),
                    ));
                }
                ListItem::new(Line::from(spans))
            })
            .collect();
        let list = List::new(items)
            .block(block(
                format!(" USE flags ({}) ", info.flags.len()),
                focused,
            ))
            .highlight_style(if focused {
                Style::new().reversed()
            } else {
                Style::new()
            });
        let mut state = if stale {
            ListState::default()
        } else {
            app.flags.clone()
        };
        f.render_stateful_widget(list, flags, &mut state);
        if !stale {
            app.flags = state;
        }
    }

    // The highlighted flag: description, and what switching it does
    let selected = if stale { None } else { app.flags.selected() };
    let text = selected
        .and_then(|i| info.flags.get(i))
        .map(|fl| {
            let default = if fl.default { "on" } else { "off" };
            let mut lines = vec![
                Line::from(vec![
                    Span::styled(fl.name.clone(), Style::new().bold()),
                    Span::styled(
                        format!("   ebuild default: {default} · now set by: {}", fl.origin),
                        dim(),
                    ),
                ]),
                Line::raw(if fl.desc.is_empty() {
                    "(no description)".into()
                } else {
                    fl.desc.clone()
                }),
            ];
            if fl.locked() {
                lines.push(Line::styled(
                    "Fixed by the profile: package.use cannot change it.",
                    dim(),
                ));
            } else {
                let after = bin_status(&info, &app.flags_on(&cp, &info, Some(&fl.name)));
                let line = match (&status, &after) {
                    (_, BinStatus::Unused) | (_, BinStatus::Upstream) => None,
                    (BinStatus::Prebuilt, BinStatus::Prebuilt) => Some(Line::styled(
                        "Switching it: still prebuilt (another binary build matches)",
                        green(),
                    )),
                    (_, BinStatus::Prebuilt) => {
                        Some(Line::styled("Switching it: prebuilt", green()))
                    }
                    (BinStatus::Prebuilt, _) => Some(Line::styled(
                        "Switching it: compiles (no binary build has that)",
                        yellow(),
                    )),
                    _ => Some(Line::styled("Switching it: still compiles", dim())),
                };
                lines.extend(line);
            }
            lines
        })
        .unwrap_or_default();
    f.render_widget(
        Paragraph::new(text)
            .wrap(Wrap { trim: true })
            .block(block(" Flag ".into(), false)),
        desc,
    );
}

fn draw_status(f: &mut Frame, app: &App, area: Rect) {
    let pending = app.pending_items().len();
    let counts = format!(
        " {}{}install {} · remove {} · USE {} · keywords {} ",
        match app.settings_changes() {
            0 => String::new(),
            n => format!("system {n} · "),
        },
        if app.update_world { "update · " } else { "" },
        app.queue.len(),
        app.remove.len(),
        app.use_changes(),
        app.keyword_changes()
    );
    let (chip, chip_colour) = match (&app.mode, app.focus) {
        (Mode::Pending, _) => (" CHANGES ", Color::Magenta),
        (Mode::Preview(_), _) => (" PREVIEW ", Color::Magenta),
        (Mode::Running(_), _) => (" EMERGE ", Color::Magenta),
        (Mode::News, _) => (" NEWS ", Color::Magenta),
        (Mode::Security, _) => (" SECURITY ", Color::Red),
        (Mode::Settings, _) => (" SETTINGS ", Color::Blue),
        (Mode::Overlays, _) => (" OVERLAYS ", Color::Blue),
        (_, Focus::Search) => (" SEARCH ", Color::Cyan),
        (_, Focus::List) => (" LIST ", Color::Green),
        (_, Focus::Flags) => (" FLAGS ", Color::Yellow),
        (_, Focus::Versions) => (" VERSIONS ", Color::Yellow),
    };
    let (text, style) = if !app.message.is_empty() {
        (format!(" {}", app.message), yellow())
    } else {
        let hint = match app.focus {
            _ if matches!(app.mode, Mode::Pending) => " ↑↓ move · x drop · X drop all · u undo · A apply · Esc close",
            _ if matches!(app.mode, Mode::News) => " ↑↓ choose · PgDn scroll · m mark all read · Esc close",
            _ if matches!(app.mode, Mode::Overlays) => {
                " ↑↓ choose · Space enable/disable · / filter · s sync all · A apply · Esc close"
            }
            _ if matches!(app.mode, Mode::Settings) => {
                " ↑↓ choose · Tab switch side · Space set · / filter · r reset · A apply · Esc close"
            }
            _ if matches!(app.mode, Mode::Security) => " ↑↓ choose · f fix all · r recheck · Esc close",
            Focus::Search => " Enter flags · ↑↓ move · Esc commands",
            Focus::List if pending > 0 => " + install · − remove · Enter flags · c changes · A apply · u undo · ? help",
            Focus::List => " / search · + install · − remove · Enter flags · U update system · ? help",
            Focus::Flags => " Space switch · o only this · * whole group · b match binary · Esc back · ? help",
            Focus::Versions => " ↑↓ choose · m mask/unmask this version · M mask it and newer · L licenses · Esc back",
        };
        (hint.to_owned(), dim())
    };
    let unread = app.unread_news();
    let news = if unread > 0 {
        format!(" {unread} unread news: N ")
    } else {
        String::new()
    };
    let affecting = app.affecting();
    let sec = match affecting {
        0 => String::new(),
        1 => " 1 security advisory: S ".to_owned(),
        n => format!(" {n} security advisories: S "),
    };
    let [chip_area, left, sec_area, news_area, right] = Layout::horizontal([
        Constraint::Length(chip.len() as u16),
        Constraint::Min(0),
        Constraint::Length(sec.chars().count() as u16),
        Constraint::Length(news.chars().count() as u16),
        Constraint::Length(counts.chars().count() as u16),
    ])
    .areas(area);
    f.render_widget(
        Paragraph::new(Span::styled(
            news,
            Style::new().fg(Color::Black).bg(Color::Yellow),
        )),
        news_area,
    );
    f.render_widget(
        Paragraph::new(Span::styled(
            sec,
            Style::new().fg(Color::White).bg(Color::Red).bold(),
        )),
        sec_area,
    );
    f.render_widget(
        Paragraph::new(Span::styled(
            chip,
            Style::new().fg(Color::Black).bg(chip_colour).bold(),
        )),
        chip_area,
    );
    f.render_widget(Paragraph::new(Line::styled(text, style)), left);
    f.render_widget(
        Paragraph::new(Line::styled(counts, Style::new().fg(Color::Cyan))),
        right,
    );
}

fn centered(area: Rect, percent_w: u16, percent_h: u16) -> Rect {
    let w = area.width * percent_w / 100;
    let h = area.height * percent_h / 100;
    Rect {
        x: area.x + (area.width - w) / 2,
        y: area.y + (area.height - h) / 2,
        width: w,
        height: h,
    }
}

fn file_diff(lines: &mut Vec<Line<'static>>, path: &str, old: &str, new: &str) {
    if old == new {
        return;
    }
    lines.push(Line::styled(path.to_owned(), Style::new().bold()));
    let content = |t: &str| -> Vec<String> {
        t.lines()
            .filter(|l| !l.starts_with('#'))
            .map(str::to_owned)
            .collect()
    };
    let (old, new) = (content(old), content(new));
    for l in old.iter().filter(|l| !new.contains(l)) {
        lines.push(Line::styled(
            format!("  - {l}"),
            Style::new().fg(Color::Red),
        ));
    }
    for l in new.iter().filter(|l| !old.contains(l)) {
        lines.push(Line::styled(format!("  + {l}"), green()));
    }
    lines.push(Line::raw(""));
}

fn elapsed(d: std::time::Duration) -> String {
    let s = d.as_secs();
    if s >= 60 {
        format!("{}m {:02}s", s / 60, s % 60)
    } else {
        format!("{s}s")
    }
}

fn draw_preview(f: &mut Frame, view: &PreviewView) {
    let area = centered(f.area(), 90, 85);
    let plan = &view.plan;
    let mut lines = Vec::new();
    for file in &plan.files {
        file_diff(&mut lines, &file.path(), &file.old, &file.new);
    }
    file_diff(
        &mut lines,
        MAKE_CONF,
        &plan.make_conf_old,
        &plan.make_conf_new,
    );
    for (names, what) in [
        (
            &plan.repo_enable,
            "enabled with eselect repository and synced, before anything else",
        ),
        (
            &plan.repo_disable,
            "disabled at the end (eselect repository disable; the files stay)",
        ),
    ] {
        if !names.is_empty() {
            lines.push(Line::from(vec![
                Span::styled("Overlays ", Style::new().bold()),
                Span::raw(names.join(", ")),
                Span::styled(format!(": {what}"), dim()),
            ]));
            lines.push(Line::raw(""));
        }
    }
    if !plan.legacy.is_empty() {
        lines.push(Line::styled(
            "Also moves the settings in zz-gentoo-tui (emberge's old name) to zz-emberge, unchanged.",
            dim(),
        ));
        lines.push(Line::raw(""));
    }
    if let Some(profile) = &plan.profile {
        lines.push(Line::from(vec![
            Span::styled("Profile → ", Style::new().bold()),
            Span::raw(profile.clone()),
        ]));
        lines.push(Line::raw(""));
    }
    if plan.globals_rebuild() {
        lines.push(Line::styled(
            "System-wide settings change, so the whole system is updated with them. \
             Packages whose flags change no longer match the binhost's builds and compile.",
            yellow(),
        ));
        lines.push(Line::raw(""));
    }

    let mut ok = false;
    match &view.preview {
        None => {
            lines.push(Line::styled(
                format!(
                    "Asking emerge what it would do… {}",
                    elapsed(view.started.elapsed())
                ),
                Style::new().fg(Color::Cyan),
            ));
            if plan.update_world {
                lines.push(Line::styled(
                    "A whole-system update takes emerge a minute or two to work out.",
                    dim(),
                ));
            }
        }
        Some(p) => {
            ok = p.ok;
            if !p.entries.is_empty() {
                let prebuilt = p.entries.iter().filter(|e| e.prebuilt()).count();
                let compiles = p.entries.iter().filter(|e| e.compiles()).count();
                let upstream = p.entries.iter().filter(|e| e.upstream()).count();
                let mut counts = vec![
                    Span::styled(
                        format!("{} packages: ", p.entries.len()),
                        Style::new().bold(),
                    ),
                    Span::styled(format!("{prebuilt} prebuilt"), green()),
                    Span::raw(" · "),
                    Span::styled(
                        format!("{compiles} compile"),
                        if compiles > 0 { yellow().bold() } else { dim() },
                    ),
                ];
                if upstream > 0 {
                    counts.push(Span::raw(" · "));
                    counts.push(Span::styled(format!("{upstream} upstream binary"), green()));
                }
                lines.push(Line::from(counts));
                if compiles > 0 {
                    let names: Vec<String> = p
                        .entries
                        .iter()
                        .filter(|e| e.compiles())
                        .map(|e| e.short_name())
                        .collect();
                    lines.push(Line::from(vec![
                        Span::styled("Compiles: ", yellow()),
                        Span::raw(names.join(", ")),
                    ]));
                    let (total, unknown) = p.compile_time();
                    let line = match (total.is_zero(), unknown) {
                        (_, _) if p.history_note.is_some() => {
                            Line::styled(p.history_note.clone().unwrap_or_default(), dim())
                        }
                        (true, _) => Line::styled(
                            "Compile time: unknown (never compiled here before)",
                            dim(),
                        ),
                        (false, 0) => Line::from(vec![
                            Span::styled("Compile time: ", yellow()),
                            Span::styled(
                                format!("about {}", history::short(total)),
                                yellow().bold(),
                            ),
                            Span::styled(" going by the last builds here", dim()),
                        ]),
                        (false, n) => Line::from(vec![
                            Span::styled("Compile time: ", yellow()),
                            Span::styled(
                                format!("at least {}", history::short(total)),
                                yellow().bold(),
                            ),
                            Span::styled(format!(" ({n} never compiled here before)"), dim()),
                        ]),
                    };
                    lines.push(line);
                }
                if !p.summary.is_empty() {
                    lines.push(Line::styled(p.summary.clone(), dim()));
                }
                lines.push(Line::raw(""));
                for (i, e) in p.entries.iter().enumerate() {
                    let (kind, style) = if e.prebuilt() {
                        ("prebuilt", green())
                    } else if e.upstream() {
                        ("upstream", green())
                    } else if e.compiles() {
                        ("compiles", yellow())
                    } else if e.kind == "blocks" {
                        ("blocker ", Style::new().fg(Color::Red))
                    } else {
                        ("        ", dim())
                    };
                    let mut spans = vec![
                        Span::styled(format!("  {kind}  "), style),
                        Span::styled(format!("{:<10}", e.action()), dim()),
                        Span::styled(e.short_name(), Style::new().bold()),
                    ];
                    if let Some(old) = &e.replaces {
                        spans.push(Span::styled(format!("  (replaces {old})"), dim()));
                    }
                    // A prebuilt package's flags matter only when they change
                    if !e.details.is_empty() && (!e.prebuilt() || e.use_changed()) {
                        spans.push(Span::raw(format!("  {}", e.details)));
                    }
                    if !e.size.is_empty() && e.size != "0 KiB" {
                        spans.push(Span::styled(format!("  {}", e.size), dim()));
                    }
                    if let Some(Some(t)) = p.times.get(i) {
                        spans.push(Span::styled(format!("  ~{}", history::short(*t)), yellow()));
                    }
                    lines.push(Line::from(spans));
                }
                lines.push(Line::raw(""));
            } else if p.ok
                && plan.remove.is_empty()
                && (!plan.depclean || plan.update_world || !plan.install.is_empty())
            {
                let text = if plan.update_world {
                    "The system is up to date: nothing to install."
                } else if plan.files_change() || plan.globals_change() {
                    "No packages to install: only the files above change."
                } else {
                    "No packages to install."
                };
                lines.push(Line::styled(text, dim()));
                lines.push(Line::raw(""));
            }
            if !plan.remove.is_empty() {
                lines.push(Line::styled("Remove", Style::new().bold()));
                for cp in &p.removable {
                    lines.push(Line::from(vec![
                        Span::styled("  removed   ", Style::new().fg(Color::Red)),
                        Span::styled(cp.clone(), Style::new().bold()),
                    ]));
                }
                for (pkg, by) in &p.kept {
                    lines.push(Line::from(vec![
                        Span::styled("  stays     ", yellow()),
                        Span::styled(pkg.clone(), Style::new().bold()),
                        Span::styled(format!("  needed by {}", by.join(", ")), dim()),
                    ]));
                }
                if !p.removable.is_empty() {
                    lines.push(Line::styled(
                        "  Their own dependencies stay installed; a full emerge --depclean later removes the unneeded ones.",
                        dim(),
                    ));
                }
                lines.push(Line::raw(""));
            }
            if plan.depclean {
                if p.cleanup.is_empty() {
                    lines.push(Line::styled(
                        "Clean up: nothing to remove; every installed package is needed.",
                        dim(),
                    ));
                } else {
                    lines.push(Line::styled(
                        format!(
                            "Clean up: {} {} that nothing needs",
                            p.cleanup.len(),
                            if p.cleanup.len() == 1 {
                                "package"
                            } else {
                                "packages"
                            }
                        ),
                        Style::new().bold(),
                    ));
                    for cpv in &p.cleanup {
                        lines.push(Line::from(vec![
                            Span::styled("  removed   ", Style::new().fg(Color::Red)),
                            Span::raw(cpv.clone()),
                        ]));
                    }
                    lines.push(Line::styled(
                        "  Check this list: something you use that is here is missing from your world set. \
                         Press Esc, find it and queue it with + to keep it.",
                        yellow(),
                    ));
                }
                lines.push(Line::raw(""));
            }
            let note_style = if p.ok {
                yellow()
            } else {
                Style::new().fg(Color::Red)
            };
            for n in &p.notes {
                lines.push(Line::styled(n.clone(), note_style));
            }
            if !p.notes.is_empty() {
                lines.push(Line::raw(""));
            }
        }
    }

    let footer = if ok && !view.has_work() {
        Line::from(vec![
            Span::raw("Nothing to do.   "),
            Span::styled("Enter", Style::new().fg(Color::Cyan).bold()),
            Span::raw(" or "),
            Span::styled("Esc", Style::new().fg(Color::Cyan).bold()),
            Span::raw(": back"),
        ])
    } else if ok {
        Line::from(vec![
            Span::styled("Enter", Style::new().fg(Color::Cyan).bold()),
            Span::raw(
                ": apply now (as root; sudo may ask for your password in the next screen)   ",
            ),
            Span::styled("Esc", Style::new().fg(Color::Cyan).bold()),
            Span::raw(": back   ↑↓ PgUp PgDn: scroll"),
        ])
    } else if view.preview.is_some() {
        Line::from(vec![
            Span::styled(
                "emerge cannot do this as it stands (see above).  ",
                Style::new().fg(Color::Red),
            ),
            Span::styled("Esc", Style::new().fg(Color::Cyan).bold()),
            Span::raw(": back"),
        ])
    } else {
        Line::from(vec![
            Span::styled("Esc", Style::new().fg(Color::Cyan).bold()),
            Span::raw(": back"),
        ])
    };

    f.render_widget(Clear, area);
    let outer = block(" Apply: preview ".into(), true);
    let inner = outer.inner(area);
    f.render_widget(outer, area);
    let [body, foot] = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(inner);
    f.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((view.scroll, 0)),
        body,
    );
    f.render_widget(Paragraph::new(footer), foot);
}

fn vt_colour(c: vt100::Color) -> Color {
    match c {
        vt100::Color::Default => Color::Reset,
        vt100::Color::Idx(i) => Color::Indexed(i),
        vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

fn draw_running(f: &mut Frame, runner: &mut Runner, history: Option<&History>) {
    let area = f.area();
    f.render_widget(Clear, area);
    let [head, pane, foot] = Layout::vertical([
        Constraint::Length(4),
        Constraint::Min(3),
        Constraint::Length(1),
    ])
    .areas(area);

    // Progress
    let progress = runner
        .progress
        .lock()
        .map(|p| p.clone())
        .unwrap_or_default();
    let head_block = block(" Applying ".into(), true);
    let head_inner = head_block.inner(head);
    f.render_widget(head_block, head);
    let [text_area, gauge_area] =
        Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).areas(head_inner);
    let (text, ratio) = match runner.finished {
        Some((true, took)) => (
            Line::styled(format!("✓ Finished in {}", elapsed(took)), green().bold()),
            1.0,
        ),
        Some((false, took)) => {
            let why = progress
                .error
                .clone()
                .unwrap_or_else(|| "see the output below".into());
            (
                Line::styled(
                    format!("✗ Stopped after {}: {why}", elapsed(took)),
                    Style::new().fg(Color::Red).bold(),
                ),
                0.0,
            )
        }
        None => match &progress.current {
            Some((n, m, package)) => (
                Line::from(vec![
                    Span::styled(format!("Emerging {n} of {m}: "), Style::new().bold()),
                    Span::raw(package.clone()),
                    Span::styled(format!("   {}", elapsed(runner.started.elapsed())), dim()),
                    Span::styled(
                        // A binary takes seconds; a compile with history gets its usual time
                        match (
                            history.and_then(|h| {
                                history::cp_of(package).and_then(|cp| h.estimate(cp))
                            }),
                            progress.since,
                        ) {
                            (Some(usual), Some(since)) => format!(
                                "   this one: {} of usually {}",
                                elapsed(since.elapsed()),
                                history::short(usual)
                            ),
                            _ => String::new(),
                        },
                        dim(),
                    ),
                ]),
                (progress.completed as f64 / *m as f64).clamp(0.0, 1.0),
            ),
            None => (
                Line::styled(
                    format!(
                        "Starting… sudo may ask for your password below   {}",
                        elapsed(runner.started.elapsed())
                    ),
                    Style::new().fg(Color::Cyan),
                ),
                0.0,
            ),
        },
    };
    f.render_widget(Paragraph::new(text), text_area);
    if runner.finished.is_some() {
        if let Some(note) = &progress.config_note {
            f.render_widget(
                Paragraph::new(Line::styled(
                    format!("{note} Run dispatch-conf to review them."),
                    yellow(),
                )),
                gauge_area,
            );
        }
    } else {
        f.render_widget(
            Gauge::default()
                .ratio(ratio)
                .gauge_style(Style::new().fg(Color::Cyan))
                .label(format!("{} done", progress.completed)),
            gauge_area,
        );
    }

    // The terminal
    let title = if runner.scroll > 0 {
        format!(" emerge (scrolled back {} lines) ", runner.scroll)
    } else {
        " emerge ".into()
    };
    let pane_block = block(title, runner.finished.is_none());
    let inner = pane_block.inner(pane);
    f.render_widget(pane_block, pane);
    runner.resize(inner.height, inner.width);
    if let Ok(parser) = runner.parser.lock() {
        let screen = parser.screen();
        let buf = f.buffer_mut();
        for row in 0..inner.height {
            for col in 0..inner.width {
                let Some(cell) = screen.cell(row, col) else {
                    continue;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                let mut style = Style::new()
                    .fg(vt_colour(cell.fgcolor()))
                    .bg(vt_colour(cell.bgcolor()));
                if cell.bold() {
                    style = style.bold();
                }
                if cell.italic() {
                    style = style.italic();
                }
                if cell.underline() {
                    style = style.underlined();
                }
                if cell.inverse() {
                    style = style.reversed();
                }
                let text = cell.contents();
                if let Some(target) = buf.cell_mut((inner.x + col, inner.y + row)) {
                    target
                        .set_symbol(if text.is_empty() { " " } else { &text })
                        .set_style(style);
                }
            }
        }
        if runner.finished.is_none() && runner.scroll == 0 && !screen.hide_cursor() {
            let (row, col) = screen.cursor_position();
            if row < inner.height && col < inner.width {
                f.set_cursor_position((inner.x + col, inner.y + row));
            }
        }
    }

    let hint = if runner.finished.is_some() {
        " Enter: back to the packages · PgUp PgDn: scroll"
    } else {
        " Keys go to the command (sudo password, prompts) · Ctrl-C interrupts · PgUp PgDn: scroll"
    };
    f.render_widget(Paragraph::new(Line::styled(hint, dim())), foot);
}

fn draw_pending(f: &mut Frame, app: &App) {
    let area = centered(f.area(), 70, 60);
    let items = app.pending_items();
    let rows: Vec<ListItem> = items
        .iter()
        .map(|item| {
            let world = "@world".to_owned();
            let (kind, cp, what) = match item {
                PendingItem::Profile(p) => (
                    "profile ",
                    p,
                    "eselect profile set, then a whole-system update".to_owned(),
                ),
                PendingItem::Setting(var) => {
                    let what = match settings::tokens(&app.make_conf, var) {
                        Some(t) => format!("{var}=\"{}\" in make.conf", t.join(" ")),
                        None => "back to the profile's value".to_owned(),
                    };
                    ("setting ", var, what)
                }
                PendingItem::UpdateWorld => (
                    "update  ",
                    &world,
                    "emerge --update --deep --newuse @world".to_owned(),
                ),
                PendingItem::Depclean => (
                    "clean up",
                    &world,
                    "emerge --depclean: remove what nothing needs".to_owned(),
                ),
                PendingItem::Install(cp) => ("install ", cp, String::new()),
                PendingItem::Remove(cp) => ("remove  ", cp, "if nothing else needs it".to_owned()),
                PendingItem::Use(cp) => {
                    let what = match app.pending.use_flags.get(cp) {
                        Some(flags) => flags
                            .iter()
                            .map(|(f, on)| if *on { f.clone() } else { format!("-{f}") })
                            .collect::<Vec<_>>()
                            .join(" "),
                        None => "emberge's flags removed".into(),
                    };
                    ("USE     ", cp, what)
                }
                PendingItem::Keyword(cp) => {
                    let what = if app.pending.keywords.contains(cp) {
                        format!("accept ~{}", app.arch)
                    } else {
                        format!("stop accepting ~{}", app.arch)
                    };
                    ("testing ", cp, what)
                }
                PendingItem::RepoEnable(name) => (
                    "overlay ",
                    name,
                    "enable with eselect repository, then sync".to_owned(),
                ),
                PendingItem::RepoDisable(name) => {
                    ("overlay ", name, "disable (its files stay)".to_owned())
                }
                PendingItem::Mask(atom) => {
                    let what = if app.pending.mask.contains(atom) {
                        "mask"
                    } else {
                        "stop masking"
                    };
                    ("mask    ", atom, what.to_owned())
                }
                PendingItem::Unmask(atom) => {
                    let what = if app.pending.unmask.contains(atom) {
                        "unmask"
                    } else {
                        "mask again, as the repository has it"
                    };
                    ("unmask  ", atom, what.to_owned())
                }
                PendingItem::License(cp) => {
                    let what = match app.pending.licenses.get(cp) {
                        Some(l) => {
                            format!("accept {}", l.iter().cloned().collect::<Vec<_>>().join(" "))
                        }
                        None => "stop accepting its licenses".to_owned(),
                    };
                    ("license ", cp, what)
                }
            };
            ListItem::new(Line::from(vec![
                Span::styled(kind, Style::new().fg(Color::Magenta)),
                Span::styled(cp.clone(), Style::new().bold()),
                Span::raw("  "),
                Span::raw(what),
            ]))
        })
        .collect();
    let [list_area, help_area] = Layout::vertical([Constraint::Min(1), Constraint::Length(1)])
        .areas(block(String::new(), true).inner(area));
    f.render_widget(Clear, area);
    f.render_widget(
        block(format!(" Pending changes ({}) ", items.len()), true),
        area,
    );
    if items.is_empty() {
        f.render_widget(
            Paragraph::new(Line::styled("Nothing pending.", dim())),
            list_area,
        );
    } else {
        let mut state =
            ListState::default().with_selected(Some(app.pending_sel.min(items.len() - 1)));
        f.render_stateful_widget(
            List::new(rows).highlight_style(Style::new().reversed()),
            list_area,
            &mut state,
        );
    }
    f.render_widget(
        Paragraph::new(Line::styled(
            "x drop · X drop all · u undo · A apply · Esc close",
            dim(),
        )),
        help_area,
    );
}

/// What changing a section does, shown above its options
fn section_note(name: &str) -> &'static str {
    match name {
        "USE" => "Global USE flags apply to every package that has them. The binhost builds with the profile's \
                  flags: each change here makes the packages using that flag compile.",
        "VIDEO_CARDS" => "The profile's list covers the common graphics cards. Trimming it to yours saves little \
                          and makes mesa and the drivers compile; add a card only if yours is missing.",
        "INPUT_DEVICES" => "libinput handles nearly every keyboard, mouse and touchpad.",
        "L10N" => "Which translations packages install. Packages with an l10n flag per language compile when \
                   this differs from the binhost's (empty) setting.",
        "FEATURES" => "How Portage works. Turning getbinpkg off means compiling everything.",
        "ACCEPT_KEYWORDS" => "Testing for every package: newer versions, more breakage, and most of the system \
                              compiles, since the binhost builds stable. Prefer per-package testing (t).",
        _ => "",
    }
}

fn draw_settings(f: &mut Frame, app: &mut App) {
    let area = centered(f.area(), 92, 90);
    f.render_widget(Clear, area);
    let outer = block(" System settings ".into(), true);
    let inner = outer.inner(area);
    f.render_widget(outer, area);
    let Some(globals) = app.globals.clone() else {
        f.render_widget(
            Paragraph::new(Line::styled(
                "Asking Portage for the profile and make.conf…",
                Style::new().fg(Color::Cyan),
            )),
            inner,
        );
        return;
    };
    let [left, right] =
        Layout::horizontal([Constraint::Length(26), Constraint::Min(20)]).areas(inner);

    // Sections, with how many changes each has
    let sections = app.sections();
    let changed: Vec<String> = app
        .pending_items()
        .into_iter()
        .filter_map(|i| match i {
            PendingItem::Setting(v) => Some(v),
            PendingItem::Profile(_) => Some("profile".into()),
            _ => None,
        })
        .collect();
    let section_name = |s: &Section| match s {
        Section::Profile => "profile".to_owned(),
        Section::Var(v) => globals.variables[*v].name.clone(),
        Section::Jobs => "MAKEOPTS".to_owned(),
    };
    let rows: Vec<ListItem> = sections
        .iter()
        .map(|s| {
            let name = section_name(s);
            let label = match s {
                Section::Profile => "Profile".to_owned(),
                Section::Jobs => "Build jobs".to_owned(),
                Section::Var(_) => name.clone(),
            };
            let mark = if changed.contains(&name) {
                Span::styled("● ", yellow())
            } else {
                Span::raw("  ")
            };
            ListItem::new(Line::from(vec![mark, Span::raw(label)]))
        })
        .collect();
    let in_options = app.settings_view.in_options;
    let mut state =
        ListState::default().with_selected(Some(app.settings_view.section.min(sections.len() - 1)));
    f.render_stateful_widget(
        List::new(rows)
            .block(
                Block::new()
                    .borders(ratatui::widgets::Borders::RIGHT)
                    .border_style(dim()),
            )
            .highlight_style(if in_options {
                Style::new().bold()
            } else {
                Style::new().reversed()
            }),
        left,
        &mut state,
    );

    let section = app.current_section();
    let [head, list_area] =
        Layout::vertical([Constraint::Length(4), Constraint::Min(1)]).areas(right);
    let padded = |r: Rect| Rect {
        x: r.x + 1,
        width: r.width.saturating_sub(1),
        ..r
    };
    let (title, note) = match section {
        Section::Profile => (
            format!("Profile: {}", globals.current_profile),
            "The profile sets the defaults for everything else. Switching between desktop flavours \
             (plasma, gnome, systemd or not) rebuilds much of the system."
                .to_owned(),
        ),
        Section::Var(v) => {
            let var = &globals.variables[v];
            let value = var.effective(&app.make_conf).join(" ");
            (
                format!("{} = {}", var.name, if value.is_empty() { "(empty)".into() } else { value }),
                section_note(&var.name).to_owned(),
            )
        }
        Section::Jobs => ("Build jobs (MAKEOPTS -j)".to_owned(), String::new()),
    };
    let filter = &app.settings_view.filter;
    let filter_line = if app.settings_view.typing || !filter.is_empty() {
        Line::from(vec![
            Span::styled("Filter: ", Style::new().fg(Color::Cyan)),
            Span::raw(filter.clone()),
            Span::styled(
                if app.settings_view.typing { "█" } else { "" },
                Style::new().fg(Color::Cyan),
            ),
        ])
    } else {
        Line::styled(
            "/ filters · Space switches · r goes back to the profile's value",
            dim(),
        )
    };
    f.render_widget(
        Paragraph::new(vec![
            Line::styled(title, Style::new().bold()),
            Line::styled(note, dim()),
            filter_line,
        ])
        .wrap(Wrap { trim: true }),
        padded(head),
    );

    if section == Section::Jobs {
        let jobs = settings::jobs(&app.make_conf);
        let saved = settings::jobs(&app.make_conf_saved);
        let suggested = settings::suggested_jobs(globals.cpus, globals.memory_gib);
        let mut lines = vec![
            Line::from(vec![
                Span::raw("Jobs: "),
                Span::styled(
                    jobs.map_or("not set".into(), |j| format!("-j{j}")),
                    Style::new().bold(),
                ),
                Span::styled(
                    if jobs != saved {
                        format!(
                            "   (was {})",
                            saved.map_or("not set".into(), |j| format!("-j{j}"))
                        )
                    } else {
                        String::new()
                    },
                    yellow(),
                ),
            ]),
            Line::styled("+ and - change it", dim()),
            Line::raw(""),
            Line::raw(format!(
                "This machine: {} CPU threads, {} GiB of memory. Suggested: -j{suggested} \
                 (a job per 2 GiB, as big C++ builds need it, at most one per thread).",
                globals.cpus, globals.memory_gib
            )),
            Line::styled(
                "Only compiles use it, so it changes no package: no update is needed for it alone.",
                dim(),
            ),
        ];
        if jobs.is_some_and(|j| j > suggested) {
            lines.push(Line::styled(
                "More jobs than memory allows can make large builds (firefox, qtwebengine) run out of memory.",
                yellow(),
            ));
        }
        f.render_widget(
            Paragraph::new(lines).wrap(Wrap { trim: true }),
            padded(list_area),
        );
        return;
    }

    let items = app.section_items();
    let width = list_area.width as usize;
    let rows: Vec<ListItem> = match section {
        Section::Profile => {
            let target = app.profile_target().unwrap_or("").to_owned();
            items
                .iter()
                .map(|&i| {
                    let p = &globals.profiles[i];
                    let mark = if p.name == target && p.name != globals.current_profile {
                        Span::styled("→ ", yellow().bold())
                    } else if p.name == globals.current_profile {
                        Span::styled("● ", green())
                    } else {
                        Span::raw("  ")
                    };
                    let status = if p.status == "stable" {
                        dim()
                    } else {
                        Style::new().fg(Color::Red)
                    };
                    ListItem::new(Line::from(vec![
                        mark,
                        Span::raw(p.name.clone()),
                        Span::styled(format!("  {}", p.status), status),
                    ]))
                })
                .collect()
        }
        Section::Var(v) => {
            let var = &globals.variables[v];
            let name_width = items
                .iter()
                .map(|&i| var.options[i].name.len())
                .max()
                .unwrap_or(0)
                .min(28);
            items
                .iter()
                .map(|&i| {
                    let opt = &var.options[i];
                    let (on, source) = var.state(&app.make_conf, &opt.name);
                    let (was, _) = var.state(&app.make_conf_saved, &opt.name);
                    let check = if on { "[x] " } else { "[ ] " };
                    let check_style = match source {
                        Source::Forced | Source::Masked => dim(),
                        _ if on != was => yellow().bold(),
                        _ if on => green(),
                        _ => Style::new(),
                    };
                    let origin = match source {
                        Source::Profile => "profile",
                        Source::MakeConf => "make.conf",
                        Source::Forced => "forced",
                        Source::Masked => "masked",
                    };
                    let origin = if on != was {
                        "changed".to_owned()
                    } else {
                        origin.to_owned()
                    };
                    let used = 4 + name_width + 2 + 12;
                    let desc: String = opt.desc.chars().take(width.saturating_sub(used)).collect();
                    ListItem::new(Line::from(vec![
                        Span::styled(check, check_style),
                        Span::styled(format!("{:<name_width$}  ", opt.name), Style::new().bold()),
                        Span::styled(
                            format!("{origin:<10}  "),
                            if on != was { yellow() } else { dim() },
                        ),
                        Span::styled(desc, dim()),
                    ]))
                })
                .collect()
        }
        Section::Jobs => Vec::new(),
    };
    if rows.is_empty() {
        f.render_widget(
            Paragraph::new(Line::styled("Nothing matches the filter", dim())),
            padded(list_area),
        );
        return;
    }
    let view = &mut app.settings_view;
    if view.options.selected().is_none_or(|s| s >= rows.len()) {
        view.options.select(Some(0));
    }
    f.render_stateful_widget(
        List::new(rows).highlight_style(if in_options {
            Style::new().reversed()
        } else {
            Style::new()
        }),
        padded(list_area),
        &mut view.options,
    );
}

fn draw_overlays(f: &mut Frame, app: &mut App) {
    let area = centered(f.area(), 92, 90);
    f.render_widget(Clear, area);
    let enabled = app.repo_info.as_ref().map_or(0, |i| i.enabled.len());
    let outer = block(format!(" Overlays ({enabled} enabled) "), true);
    let inner = outer.inner(area);
    f.render_widget(outer, area);
    let Some(info) = &app.repo_info else {
        f.render_widget(
            Paragraph::new(Line::styled(
                "Reading the overlays (eselect repository)…",
                Style::new().fg(Color::Cyan),
            )),
            inner,
        );
        return;
    };
    let [head, list_area, foot] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .areas(inner);
    let mut header = vec![Line::styled(
        "Overlays add packages Gentoo does not ship. Unofficial ones are not reviewed by \
         Gentoo: enable those you trust.",
        dim(),
    )];
    if let Some(note) = &info.note {
        header.push(Line::styled(note.clone(), Style::new().fg(Color::Red)));
    }
    header.push(if app.repo_typing || !app.repo_filter.is_empty() {
        Line::from(vec![
            Span::styled("Filter: ", Style::new().fg(Color::Cyan)),
            Span::raw(app.repo_filter.clone()),
            Span::styled(
                if app.repo_typing { "█" } else { "" },
                Style::new().fg(Color::Cyan),
            ),
        ])
    } else {
        Line::styled("/ filters by name and description", dim())
    });
    f.render_widget(Paragraph::new(header).wrap(Wrap { trim: true }), head);

    let rows = info.rows(&app.repo_filter);
    if rows.is_empty() {
        f.render_widget(
            Paragraph::new(Line::styled("Nothing matches the filter", dim())),
            list_area,
        );
        return;
    }
    let name_width = rows.iter().map(|r| r.name.len()).max().unwrap_or(0).min(26);
    let items: Vec<ListItem> = rows
        .iter()
        .map(|r| {
            let (mark, mark_style) = if app.repo_enable.contains(&r.name) {
                ("+ ", yellow().bold())
            } else if app.repo_disable.contains(&r.name) {
                ("− ", Style::new().fg(Color::Red).bold())
            } else if r.enabled.is_some() {
                ("● ", green())
            } else {
                ("  ", Style::new())
            };
            let tag = if r.official { "official " } else { "         " };
            let count = match &r.enabled {
                Some(e) => format!("{:>4} installed  ", e.installed),
                None => " ".repeat(16),
            };
            ListItem::new(Line::from(vec![
                Span::styled(mark, mark_style),
                Span::styled(format!("{:<name_width$}  ", r.name), Style::new().bold()),
                Span::styled(tag, Style::new().fg(Color::Cyan)),
                Span::styled(count, dim()),
                Span::styled(r.description.clone(), dim()),
            ]))
        })
        .collect();
    if app.repo_sel.selected().is_none_or(|s| s >= items.len()) {
        app.repo_sel.select(Some(0));
    }
    if let Some(r) = app.repo_sel.selected().and_then(|i| rows.get(i)) {
        let mut spans = vec![Span::styled(format!("{}  ", r.name), Style::new().bold())];
        if !r.quality.is_empty() {
            spans.push(Span::styled(format!("quality: {}  ", r.quality), dim()));
        }
        if let Some(e) = &r.enabled {
            if !e.location.is_empty() {
                spans.push(Span::styled(format!("{}  ", e.location), dim()));
            }
        }
        spans.push(Span::styled(
            r.homepage.clone(),
            Style::new().fg(Color::Cyan),
        ));
        f.render_widget(Paragraph::new(Line::from(spans)), foot);
    }
    f.render_stateful_widget(
        List::new(items).highlight_style(Style::new().reversed()),
        list_area,
        &mut app.repo_sel,
    );
}

fn draw_security(f: &mut Frame, app: &App) {
    let area = centered(f.area(), 90, 90);
    f.render_widget(Clear, area);
    let list = match &app.advisories {
        None => {
            let outer = block(" Security advisories ".to_owned(), true);
            let inner = outer.inner(area);
            f.render_widget(outer, area);
            f.render_widget(
                Paragraph::new(Line::styled(
                    "Checking the installed packages against Gentoo's advisories (glsa-check)…",
                    Style::new().fg(Color::Cyan),
                )),
                inner,
            );
            return;
        }
        Some(Err(e)) => {
            let outer = block(" Security advisories ".to_owned(), true);
            let inner = outer.inner(area);
            f.render_widget(outer, area);
            f.render_widget(
                Paragraph::new(Line::styled(e.clone(), Style::new().fg(Color::Red)))
                    .wrap(Wrap { trim: false }),
                inner,
            );
            return;
        }
        Some(Ok(list)) => list,
    };
    let outer = block(
        format!(" Security advisories ({} affect this system) ", list.len()),
        true,
    );
    let inner = outer.inner(area);
    f.render_widget(outer, area);
    if list.is_empty() {
        f.render_widget(
            Paragraph::new(vec![
                Line::styled(
                    "✓ No advisory affects this system.",
                    Style::new().fg(Color::Green).bold(),
                ),
                Line::raw(""),
                Line::styled(
                    "Checked with glsa-check against the advisories in the last sync. \
                     They are checked again after each apply; r checks now.",
                    dim(),
                ),
            ])
            .wrap(Wrap { trim: false }),
            inner,
        );
        return;
    }
    let [list_area, text_area] =
        Layout::horizontal([Constraint::Percentage(38), Constraint::Percentage(62)]).areas(inner);
    let items: Vec<ListItem> = list
        .iter()
        .map(|a| {
            ListItem::new(Line::from(vec![
                Span::styled(format!("{}  ", a.id), Style::new().fg(Color::Red)),
                Span::raw(a.title.clone()),
            ]))
        })
        .collect();
    let mut state = ListState::default().with_selected(Some(app.sec_sel));
    f.render_stateful_widget(
        List::new(items)
            .block(
                Block::new()
                    .borders(ratatui::widgets::Borders::RIGHT)
                    .border_style(dim()),
            )
            .highlight_style(Style::new().reversed()),
        list_area,
        &mut state,
    );
    if let Some(a) = list.get(app.sec_sel) {
        let mut lines = vec![
            Line::styled(a.title.clone(), Style::new().bold()),
            Line::styled(a.packages.clone(), dim()),
            Line::styled(
                "f updates the affected packages (glsa-check --fix, as root)",
                yellow(),
            ),
            Line::raw(""),
        ];
        lines.extend(a.details.lines().map(|l| Line::raw(l.to_owned())));
        f.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .scroll((app.sec_scroll, 0))
                .block(Block::new().padding(ratatui::widgets::Padding::horizontal(1))),
            text_area,
        );
    }
}

fn draw_news(f: &mut Frame, app: &App) {
    let area = centered(f.area(), 90, 90);
    f.render_widget(Clear, area);
    let outer = block(format!(" News ({} unread) ", app.unread_news()), true);
    let inner = outer.inner(area);
    f.render_widget(outer, area);
    let [list_area, text_area] =
        Layout::horizontal([Constraint::Percentage(38), Constraint::Percentage(62)]).areas(inner);

    let items: Vec<ListItem> = app
        .news
        .iter()
        .map(|n| {
            let (mark, style) = if n.unread {
                ("● ", Style::new().bold())
            } else {
                ("  ", dim())
            };
            ListItem::new(Line::from(vec![
                Span::styled(mark, yellow()),
                Span::styled(format!("{}  ", n.posted), dim()),
                Span::styled(n.title.clone(), style),
            ]))
        })
        .collect();
    let mut state = ListState::default().with_selected(Some(app.news_sel));
    f.render_stateful_widget(
        List::new(items)
            .block(
                Block::new()
                    .borders(ratatui::widgets::Borders::RIGHT)
                    .border_style(dim()),
            )
            .highlight_style(Style::new().reversed()),
        list_area,
        &mut state,
    );

    if let Some(n) = app.news.get(app.news_sel) {
        let mut lines = vec![
            Line::styled(n.title.clone(), Style::new().bold()),
            Line::styled(format!("{} · {} · {}", n.posted, n.author, n.repo), dim()),
            Line::raw(""),
        ];
        lines.extend(n.body.lines().map(|l| Line::raw(l.to_owned())));
        f.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .scroll((app.news_scroll, 0))
                .block(Block::new().padding(ratatui::widgets::Padding::horizontal(1))),
            text_area,
        );
    }
}

fn draw_help(f: &mut Frame) {
    let area = centered(f.area(), 70, 90);
    let key = |k: &str, what: &str| {
        Line::from(vec![
            Span::styled(format!("  {k:<14}"), Style::new().fg(Color::Cyan)),
            Span::raw(what.to_owned()),
        ])
    };
    let bold = |t: &str| Line::styled(t.to_owned(), Style::new().bold());
    let lines = vec![
        bold("Search (where you start)"),
        key(
            "typing",
            "search names and descriptions (all words must match); ↑↓ move",
        ),
        key("Enter", "open the package's USE flags"),
        key("Esc", "leave the search for the command keys below"),
        key("Ctrl-U  Ctrl-W", "clear the search · delete its last word"),
        Line::raw(""),
        bold("Package list"),
        key("/", "new search (Esc clears the current one)"),
        key("↑ ↓  j k", "move; PgUp PgDn, g G for the ends"),
        key("Enter  Tab", "go to the USE flags"),
        key("+", "queue for installation (i toggles)"),
        key("-", "unqueue; on an installed package, mark it for removal"),
        key(
            "U",
            "update the whole system (emerge -uDN @world), with a preview",
        ),
        key(
            "D",
            "clean up: remove every package nothing needs (emerge --depclean)",
        ),
        key("N", "read Gentoo's news items (m marks them all read)"),
        key("O", "overlays: enable or disable them (eselect repository); s syncs all"),
        key(
            "G",
            "system-wide settings: profile, global USE, VIDEO_CARDS, L10N, jobs...",
        ),
        key(
            "S",
            "security advisories (GLSA) that affect this system; f fixes them",
        ),
        key("v", "go to the versions: m masks or unmasks one, M masks it and newer"),
        key("L", "accept the licenses the package needs (package.license)"),
        key("t", "accept (or stop accepting) testing versions"),
        key("b", "set the flags to the nearest binary build"),
        key("I", "show installed packages only"),
        Line::raw(""),
        bold("USE flags"),
        key("Space  Enter", "switch the flag for this package"),
        key("d", "drop emberge's setting for the flag"),
        key(
            "o",
            "only this one on in its group (l10n_*, python_targets_*, ...)",
        ),
        key("*", "switch the whole group on or off"),
        key("Esc  Tab", "back to the package list"),
        Line::raw(""),
        bold("Everywhere"),
        key("c", "pending changes: x drops one, X drops all"),
        key("u", "undo the last change"),
        key(
            "A",
            "apply: preview what emerge will do, then run it in a pane",
        ),
        key("q  Q", "quit (Q also when changes are not applied)"),
        Line::raw(""),
        bold("Marks"),
        key(
            "●  +  −",
            "installed · queued for installation · marked for removal",
        ),
        key(
            "mouse",
            "click to select, click a highlighted flag to switch it, wheel scrolls",
        ),
        key("⚙", "this flag's setting is why the package compiles"),
        key(
            "≠ installed",
            "the installed copy was built with the other setting",
        ),
        Line::raw(""),
        Line::styled(
            "emberge writes only its zz-emberge files in /etc/portage/package.*, and make.conf from G.".to_owned(),
            dim(),
        ),
        Line::styled("Press any key to close.", dim()),
    ];
    f.render_widget(Clear, area);
    f.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(block(" Help ".into(), true)),
        area,
    );
}
