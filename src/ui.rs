//! Drawing. Colours follow emerge: enabled flags red, disabled blue.

use std::collections::BTreeSet;

use ratatui::prelude::*;
use ratatui::widgets::{
    Block, BorderType, Cell, Clear, Gauge, List, ListItem, ListState, Paragraph, Row, Table, Wrap,
};

use crate::app::{
    bin_status, missing_licenses, App, BinStatus, Focus, Mark, Mode, PendingItem, PreviewView,
    Scope, Section, VersionMark, WhyView,
};
use crate::history::{self, History};
use crate::keys::{self, Ctx};
use crate::portage::PkgInfo;
use crate::runner::Runner;
use crate::settings::{self, Source, MAKE_CONF};
use crate::stage;
use crate::theme::{self, Theme};

thread_local! {
    /// The selected row of the list drawn last (the one in front), for the
    /// screen-reader cursor
    static FOCUS: std::cell::Cell<Option<(u16, u16)>> = const { std::cell::Cell::new(None) };
}

/// Notes where a list's selected row is: `top` rows above the first item
/// (a border, a header), `left` columns before it
fn note_focus(area: Rect, top: u16, left: u16, offset: usize, selected: Option<usize>) {
    let Some(sel) = selected else { return };
    let row = sel.saturating_sub(offset) as u16 + top;
    if row < area.height {
        FOCUS.set(Some((area.x + left, area.y + row)));
    }
}

pub fn draw(f: &mut Frame, app: &mut App) {
    FOCUS.set(None);
    draw_screen(f, app);
    // Screen readers and braille displays follow the terminal cursor: on
    // the selected row of the list in front, unless something is typed
    let typing = matches!(app.mode, Mode::Palette(_) | Mode::Running(_))
        || (matches!(app.mode, Mode::Normal) && app.focus == Focus::Search);
    if app.screen_reader && !typing {
        if let Some(at) = FOCUS.get() {
            f.set_cursor_position(at);
        }
    }
}

fn draw_screen(f: &mut Frame, app: &mut App) {
    // Below this nothing fits: say so instead of drawing a mess
    let size = f.area();
    if size.width < 50 || size.height < 14 {
        f.render_widget(
            Paragraph::new(vec![
                Line::styled("The terminal is too small for emberge", Style::new().bold()),
                Line::raw(format!(
                    "{}×{}: it needs at least 50×14",
                    size.width, size.height
                )),
                Line::styled("q quits", dim()),
            ])
            .wrap(Wrap { trim: true }),
            size,
        );
        return;
    }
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
        Mode::Running(runner) => draw_running(
            f,
            runner,
            app.build_times.as_ref(),
            app.zoomed,
            app.jobs_view.then_some(app.make_conf.as_str()),
        ),
        Mode::Pending => draw_pending(f, app),
        Mode::News => draw_news(f, app),
        Mode::Security => draw_security(f, app),
        Mode::Settings => draw_settings(f, app),
        Mode::Overlays => draw_overlays(f, app),
        Mode::Help => draw_help(f, app),
        Mode::Palette(_) => draw_palette(f, app),
        Mode::Log => draw_log(f, app),
        Mode::Why(view) => draw_why(f, view),
        Mode::Ebuild(view) => draw_ebuild(f, view),
        Mode::Env(_) => draw_env(f, app),
        Mode::WhichKey(_) => draw_which_key(f, app),
        Mode::Welcome(view) => draw_welcome(f, view),
        Mode::Backups(_) => draw_backups(f, app),
        Mode::Normal => {}
    }
}

/// A pane: the focused one has a thick, accent-coloured border and a bold
/// title, so focus shows without colour too
fn block(title: String, focused: bool) -> Block<'static> {
    if focused {
        Block::bordered()
            .border_type(BorderType::Thick)
            .title(Span::styled(title, th().accent.bold()))
            .border_style(th().accent)
    } else {
        Block::bordered()
            .border_type(BorderType::Rounded)
            .title(title)
            .border_style(th().dim)
    }
}

fn th() -> &'static Theme {
    theme::get()
}

/// Key hints that fit the width, in order of importance; the last one
/// (help) is always kept, and … shows that some were left out
pub fn fit_hints(hints: &[(String, &str)], width: usize) -> String {
    let part = |(k, l): &(String, &str)| format!("{k} {l}");
    let Some((last, rest)) = hints.split_last() else {
        return String::new();
    };
    let tail = format!(" · {}", part(last));
    let mut out = String::from(" ");
    let mut cut = false;
    for (i, h) in rest.iter().enumerate() {
        let piece = if i == 0 {
            part(h)
        } else {
            format!(" · {}", part(h))
        };
        if out.chars().count() + piece.chars().count() + tail.chars().count() + 2 > width {
            cut = true;
            break;
        }
        out.push_str(&piece);
    }
    if cut {
        out.push_str(" …");
    }
    if rest.is_empty() {
        out.push_str(&part(last));
    } else {
        out.push_str(&tail);
    }
    out
}

fn dim() -> Style {
    th().dim
}

fn yellow() -> Style {
    th().warn
}

fn green() -> Style {
    th().ok
}

fn draw_search(f: &mut Frame, app: &App, area: Rect) {
    let focused = app.focus == Focus::Search;
    let line = if app.query.is_empty() && !focused {
        Line::styled("Press / to search", dim())
    } else if app.query.is_empty() {
        Line::from(vec![
            Span::styled("█", th().accent),
            Span::styled(
                " type a package name · ↑↓ move · Enter opens its flags · Esc for commands",
                dim(),
            ),
        ])
    } else {
        Line::from(text_with_cursor(&app.query, app.query_cursor, focused))
    };
    f.render_widget(
        Paragraph::new(line).block(block(" [1] Search ".into(), focused)),
        area,
    );
    // The terminal's own cursor too, where typing goes: screen readers and
    // input methods follow it
    if focused && matches!(app.mode, Mode::Normal) {
        let before: String = app.query.chars().take(app.query_cursor).collect();
        let x = area.x + 1 + Line::raw(before).width() as u16;
        if x < area.right().saturating_sub(1) {
            f.set_cursor_position((x, area.y + 1));
        }
    }
}

/// A line of text with a block cursor at `cursor` (in characters)
fn text_with_cursor(text: &str, cursor: usize, show: bool) -> Vec<Span<'static>> {
    if !show {
        return vec![Span::raw(text.to_owned())];
    }
    let at = text
        .char_indices()
        .nth(cursor)
        .map_or(text.len(), |(i, _)| i);
    let (before, rest) = text.split_at(at);
    let mut chars = rest.chars();
    let under = chars.next();
    let mut spans = vec![Span::raw(before.to_owned())];
    match under {
        Some(c) => {
            spans.push(Span::styled(c.to_string(), th().accent.reversed()));
            spans.push(Span::raw(chars.as_str().to_owned()));
        }
        None => spans.push(Span::styled("█", th().accent)),
    }
    spans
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
    let query = crate::app::Filter::parse(&app.query).words;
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
                Span::styled(th().mark("− ", "- "), th().error.bold())
            } else if p.installed {
                Span::styled(th().mark("● ", "* "), green())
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
        let only = match app.scope {
            Scope::All => String::new(),
            scope => format!(", {}", scope.label()),
        };
        let refresh = if app.refreshing { " ⟳" } else { "" };
        // Where the selection is, as "12 of 340"
        let at = if app.filtered.is_empty() {
            "0".to_owned()
        } else {
            format!("{} of {}", app.selected + 1, app.filtered.len())
        };
        format!(" [2] Packages ({at}{only}){refresh} ")
    };
    let list = List::new(items)
        .block(block(title, app.focus == Focus::List))
        .highlight_style(th().selected);
    let mut state = ListState::default();
    if !app.filtered.is_empty() {
        state.select(Some(app.selected - app.offset));
        if app.focus == Focus::List {
            note_focus(area, 1, 1, 0, Some(app.selected - app.offset));
        }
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
        return message(f, area, format!("{current}: {err}"), th().error);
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
    // Badges: where it comes from and how well it is looked after
    let mut badges: Vec<Span> = Vec::new();
    let mut badge = |text: String, style: Style| {
        if !badges.is_empty() {
            badges.push(Span::raw(" "));
        }
        badges.push(Span::styled(format!(" {text} "), th().chip(style)));
    };
    let only_overlay = info.versions.iter().all(|v| v.repo != "gentoo");
    let repos: BTreeSet<&str> = info
        .versions
        .iter()
        .map(|v| v.repo.as_str())
        .filter(|r| *r != "gentoo" && !r.is_empty())
        .collect();
    if !repos.is_empty() {
        let names: Vec<&str> = repos.into_iter().collect();
        let label = if only_overlay {
            "overlay only"
        } else {
            "also in"
        };
        badge(format!("{label}: {}", names.join(", ")), yellow());
    }
    if info
        .versions
        .iter()
        .any(|v| v.version.starts_with("9999") || v.version.contains(".9999"))
    {
        badge("live ebuild (9999)".into(), th().info);
    }
    if info.maintainers.as_ref().is_some_and(|m| m.is_empty()) {
        badge("maintainer-needed".into(), yellow());
    }
    if !info.last_rites.is_empty() {
        badge("last rites".into(), th().error);
    }
    if !badges.is_empty() {
        header.push(Line::from(badges));
    }
    if !info.last_rites.is_empty() {
        header.push(Line::styled(
            format!("Masked for removal: {}", info.last_rites),
            th().error,
        ));
    }
    if app.queue.contains(&cp) {
        header.push(Line::styled(
            "Queued for installation: A applies, c lists all changes",
            yellow(),
        ));
    }
    if app.remove.contains(&cp) {
        header.push(Line::styled(
            "Marked for removal: the preview (A) shows whether other packages need it",
            th().error,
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
            th().error,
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
        Span::styled(format!(" Loading {current}… "), th().accent)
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
        " [4] Versions (i installed, > would be installed) ".into(),
        app.focus == Focus::Versions && !stale,
    ))
    .row_highlight_style(if app.focus == Focus::Versions {
        th().selected
    } else {
        Style::new()
    });
    f.render_stateful_widget(table, vers, &mut app.versions);
    if app.focus == Focus::Versions {
        note_focus(vers, 2, 1, app.versions.offset(), app.versions.selected());
    }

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
                    th().flag_on
                } else {
                    th().flag_off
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
                        th().mark("  ⚙ differs from the binary", "  ! differs from the binary"),
                        th().note,
                    ));
                } else if fl.installed.is_some_and(|inst| inst != on) {
                    spans.push(Span::styled(
                        th().mark("  ≠ installed", "  != installed"),
                        th().note,
                    ));
                }
                ListItem::new(Line::from(spans))
            })
            .collect();
        let list = List::new(items)
            .block(block(
                format!(" [3] USE flags ({}) ", info.flags.len()),
                focused,
            ))
            .highlight_style(if focused { th().selected } else { Style::new() });
        let mut state = if stale {
            ListState::default()
        } else {
            app.flags
        };
        f.render_stateful_widget(list, flags, &mut state);
        if focused {
            note_focus(flags, 1, 1, state.offset(), state.selected());
        }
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
    let t = th();
    let (chip, chip_role) = match (&app.mode, app.focus) {
        (Mode::Pending, _) => (" CHANGES ", t.note),
        (Mode::Preview(_), _) => (" PREVIEW ", t.note),
        (Mode::Running(_), _) => (" EMERGE ", t.note),
        (Mode::News, _) => (" NEWS ", t.note),
        (Mode::Security, _) => (" SECURITY ", t.error),
        (Mode::Settings, _) => (" SETTINGS ", t.info),
        (Mode::Overlays, _) => (" OVERLAYS ", t.info),
        (Mode::Palette(_), _) => (" COMMANDS ", t.accent),
        (Mode::Log, _) => (" LOG ", t.info),
        (Mode::Why(_), _) => (" WHY ", t.info),
        (Mode::Ebuild(_), _) => (" EBUILD ", t.info),
        (Mode::Env(_), _) => (" BUILD ", t.info),
        (Mode::WhichKey(_), _) => (" KEYS ", t.accent),
        (Mode::Welcome(_), _) => (" WELCOME ", t.accent),
        (Mode::Backups(_), _) => (" BACKUPS ", t.info),
        (_, Focus::Search) => (" SEARCH ", t.accent),
        (_, Focus::List) => (" LIST ", t.ok),
        (_, Focus::Flags) => (" FLAGS ", t.warn),
        (_, Focus::Versions) => (" VERSIONS ", t.warn),
    };
    let (text, style) = if !app.message.is_empty() {
        (format!(" {}", app.message), yellow())
    } else {
        let hint = match app.key_ctx() {
            _ if matches!(app.mode, Mode::Normal) && app.focus == Focus::Search => {
                " typing searches · ↑↓ move · Enter flags · Esc commands · ? help".to_owned()
            }
            // Fitted below, once the width left for it is known
            Some(_) => String::new(),
            None => match &app.mode {
                Mode::Help => " type to filter · ↑↓ PgUp PgDn scroll · Esc close".to_owned(),
                Mode::Palette(_) => " type to find · ↑↓ choose · Enter run · Esc close".to_owned(),
                Mode::Env(_) => " ↑↓ choose · Space switch · Esc close".to_owned(),
                Mode::WhichKey(_) => " press a key to run it · Esc or Space closes".to_owned(),
                Mode::Backups(v) if v.confirm => {
                    " A or Enter: put these files back (as root) · Esc: back".to_owned()
                }
                Mode::Backups(_) => {
                    " ↑↓ choose · Enter: see what restoring does · Esc close".to_owned()
                }
                Mode::Welcome(_) => {
                    " ↑↓ choose · ←→ or Space change · Enter save · Esc keep the defaults"
                        .to_owned()
                }
                Mode::Ebuild(_) => {
                    " ↑↓ PgUp PgDn scroll · d whole file or changes · Esc close".to_owned()
                }
                _ => " ↑↓ PgUp PgDn scroll · Esc close".to_owned(),
            },
        };
        (hint, dim())
    };
    let unread = app.unread_news();
    let news = if unread > 0 {
        format!(" {unread} unread news: N ")
    } else {
        String::new()
    };
    let affecting = app.affecting();
    let show_run = app.keys.key(Ctx::Global, "show-run");
    // A hidden emerge takes the place of the advisories chip
    let (sec, sec_role) = match &app.background {
        Some(r) => {
            let state = match r.finished {
                Some((true, _)) => "emerge done".to_owned(),
                Some((false, _)) => "emerge stopped".to_owned(),
                None => match r.progress.lock().ok().and_then(|p| p.current.clone()) {
                    Some((n, m, _)) => format!("emerge {n} of {m}"),
                    None => "emerge running".to_owned(),
                },
            };
            let role = if r.finished.is_some_and(|(ok, _)| !ok) {
                t.error
            } else {
                t.note
            };
            (format!(" {state}: {show_run} "), role)
        }
        None => (
            match affecting {
                0 => String::new(),
                1 => " 1 security advisory: S ".to_owned(),
                n => format!(" {n} security advisories: S "),
            },
            t.error,
        ),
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
        Paragraph::new(Span::styled(news, t.chip(t.warn))),
        news_area,
    );
    f.render_widget(
        Paragraph::new(Span::styled(sec, t.chip(sec_role))),
        sec_area,
    );
    f.render_widget(
        Paragraph::new(Span::styled(chip, t.chip(chip_role))),
        chip_area,
    );
    let text = match app.key_ctx() {
        Some(ctx) if app.message.is_empty() => fit_hints(&app.keys.hints(ctx), left.width as usize),
        _ => text,
    };
    f.render_widget(Paragraph::new(Line::styled(text, style)), left);
    f.render_widget(Paragraph::new(Line::styled(counts, th().accent)), right);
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
        lines.push(Line::styled(format!("  - {l}"), th().error));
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

/// Packages emberge counts as the system's foundation: a failed or wrong
/// build of one of these can break everything else
const FOUNDATION: &[&str] = &[
    "sys-devel/gcc",
    "sys-libs/glibc",
    "sys-libs/musl",
    "sys-devel/binutils",
    "dev-lang/rust",
    "dev-lang/rust-bin",
    "dev-lang/python",
    "sys-apps/portage",
    "sys-apps/systemd",
    "sys-apps/openrc",
    "sys-kernel/gentoo-kernel",
    "sys-kernel/gentoo-kernel-bin",
    "sys-kernel/linux-firmware",
    "llvm-core/llvm",
    "llvm-core/clang",
    "sys-libs/zlib",
    "dev-libs/openssl",
];

fn entry_cp(e: &crate::preflight::Entry) -> Option<String> {
    history::cp_of(e.package.split("::").next().unwrap_or(&e.package)).map(str::to_owned)
}

/// The Packages tab: the packages grouped by what happens to them
fn package_lines(view: &PreviewView) -> Vec<Line<'static>> {
    let Some(p) = &view.preview else {
        return vec![Line::styled("Asking emerge what it would do…", th().accent)];
    };
    let mut lines = Vec::new();
    let groups = [
        ("New", &["new", "new slot"][..]),
        ("Upgraded", &["upgrade"][..]),
        ("Downgraded", &["downgrade"][..]),
        ("Rebuilt", &["reinstall", ""][..]),
        ("Blockers", &["blocker"][..]),
    ];
    for (title, actions) in groups {
        let entries: Vec<_> = p
            .entries
            .iter()
            .filter(|e| actions.contains(&e.action()) && e.kind != "uninstall")
            .collect();
        if entries.is_empty() {
            continue;
        }
        lines.push(Line::styled(
            format!("{title} ({})", entries.len()),
            Style::new().bold(),
        ));
        for e in entries {
            let how = if e.prebuilt() {
                Span::styled("  prebuilt  ", green())
            } else if e.compiles() {
                Span::styled("  compiles  ", yellow())
            } else {
                Span::styled("            ", dim())
            };
            let mut spans = vec![how, Span::raw(e.short_name())];
            if let Some(old) = &e.replaces {
                spans.push(Span::styled(format!("  from {old}"), dim()));
            }
            lines.push(Line::from(spans));
        }
        lines.push(Line::raw(""));
    }
    let removed: Vec<&String> = p.removable.iter().chain(p.cleanup.iter()).collect();
    if !removed.is_empty() {
        lines.push(Line::styled(
            format!("Removed ({})", removed.len()),
            Style::new().bold(),
        ));
        for r in removed {
            lines.push(Line::styled(format!("            {r}"), th().error));
        }
        lines.push(Line::raw(""));
    }
    if lines.is_empty() {
        lines.push(Line::styled("No packages change.", dim()));
    }
    lines
}

/// The Risks tab: what could go wrong, worst first
fn risk_lines(view: &PreviewView) -> Vec<Line<'static>> {
    let Some(p) = &view.preview else {
        return vec![Line::styled("Asking emerge what it would do…", th().accent)];
    };
    let mut risks: Vec<(Style, String)> = Vec::new();
    if !p.ok {
        risks.push((
            th().error,
            "emerge cannot do this as it stands (see Overview)".into(),
        ));
    }
    let blockers = p.entries.iter().filter(|e| e.kind == "blocks").count();
    if blockers > 0 {
        risks.push((
            th().error,
            format!("{blockers} blocker(s): packages that cannot be installed together"),
        ));
    }
    let foundation: Vec<String> = p
        .entries
        .iter()
        .filter(|e| entry_cp(e).is_some_and(|cp| FOUNDATION.contains(&cp.as_str())))
        .map(|e| e.short_name())
        .collect();
    if !foundation.is_empty() {
        risks.push((
            yellow(),
            format!(
                "The system's foundation changes: {} (a broken build here affects everything; keep a rescue medium at hand)",
                foundation.join(", ")
            ),
        ));
    }
    let downgrades: Vec<String> = p
        .entries
        .iter()
        .filter(|e| e.action() == "downgrade")
        .map(|e| e.short_name())
        .collect();
    if !downgrades.is_empty() {
        risks.push((yellow(), format!("Downgrades: {}", downgrades.join(", "))));
    }
    let removed = p.removable.len() + p.cleanup.len();
    if removed > 0 {
        risks.push((yellow(), format!("{removed} package(s) removed")));
    }
    let overlays = p
        .entries
        .iter()
        .filter(|e| e.overlay_build().is_some())
        .count();
    if overlays > 0 {
        risks.push((
            yellow(),
            format!(
                "{overlays} package(s) built from overlays, not reviewed by Gentoo (e reads them)"
            ),
        ));
    }
    if view.unread_news > 0 {
        risks.push((
            yellow(),
            format!("{} unread news item(s)", view.unread_news),
        ));
    }
    let compiles = p.entries.iter().filter(|e| e.compiles()).count();
    if compiles > 0 {
        let (total, _) = p.compile_time();
        let time = if total.is_zero() {
            String::new()
        } else {
            format!(", about {}", history::short(total))
        };
        risks.push((
            th().info,
            format!("{compiles} package(s) compile here{time}"),
        ));
    }
    if view.plan.files_change() || view.plan.make_conf_old != view.plan.make_conf_new {
        risks.push((
            th().info,
            format!(
                "Config files change; the old ones are kept in {}",
                stage::BACKUP_DIR
            ),
        ));
    }
    let mut lines = vec![
        Line::styled("What to look at before running it", Style::new().bold()),
        Line::raw(""),
    ];
    if risks.is_empty() {
        lines.push(Line::styled(
            "Nothing stands out: prebuilt packages and no removals.",
            green(),
        ));
    }
    for (style, text) in risks {
        lines.push(Line::from(vec![
            Span::styled("  ▸ ", style),
            Span::styled(text, style),
        ]));
    }
    lines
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
    let overlays: Vec<String> = view
        .preview
        .iter()
        .flat_map(|p| p.entries.iter())
        .filter_map(|e| e.overlay_build())
        .map(|(cpv, repo)| format!("{cpv}::{repo}"))
        .collect();
    if !overlays.is_empty() {
        lines.push(Line::from(vec![
            Span::styled("From overlays: ", yellow().bold()),
            Span::raw(overlays.join(", ")),
        ]));
        lines.push(Line::styled(
            "Gentoo's developers have not reviewed these; the build runs their ebuild as root. e reads each one.",
            yellow(),
        ));
        lines.push(Line::raw(""));
    }
    if view.unread_news > 0 {
        lines.push(Line::styled(
            format!(
                "{} unread news item(s): Gentoo announces changes that need manual steps there. Esc, then N to read them first.",
                view.unread_news
            ),
            yellow(),
        ));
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
                th().accent,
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
                            Span::styled(
                                if p.times_from == "emlop" {
                                    " predicted by emlop"
                                } else {
                                    " going by the last builds here"
                                },
                                dim(),
                            ),
                        ]),
                        (false, n) => Line::from(vec![
                            Span::styled("Compile time: ", yellow()),
                            Span::styled(
                                format!("at least {}", history::short(total)),
                                yellow().bold(),
                            ),
                            Span::styled(
                                format!(
                                    " ({n} never compiled here before{})",
                                    if p.times_from == "emlop" {
                                        "; predicted by emlop"
                                    } else {
                                        ""
                                    }
                                ),
                                dim(),
                            ),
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
                        ("blocker ", th().error)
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
                        Span::styled("  removed   ", th().error),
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
                            Span::styled("  removed   ", th().error),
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
            if !p.suggestions.is_empty() {
                lines.push(Line::styled(
                    "emerge needs these changes to go on:",
                    Style::new().bold(),
                ));
                for s in &p.suggestions {
                    lines.push(Line::styled(format!("  {}", s.describe()), yellow()));
                }
                lines.push(Line::from(vec![
                    Span::styled("  a", th().accent.bold()),
                    Span::raw(": make them (in emberge's files) and check again · "),
                    Span::styled("Esc", th().accent.bold()),
                    Span::raw(": change the plan yourself"),
                ]));
                lines.push(Line::raw(""));
            }
            let note_style = if p.ok { yellow() } else { th().error };
            for n in &p.notes {
                lines.push(Line::styled(n.clone(), note_style));
            }
            if !p.notes.is_empty() {
                lines.push(Line::raw(""));
            }
        }
    }

    match view.tab {
        1 => lines = package_lines(view),
        2 => lines = risk_lines(view),
        3 => lines = command_lines(view),
        _ => {}
    }
    let mut tabs = Vec::new();
    for (i, name) in crate::app::PREVIEW_TABS.iter().enumerate() {
        tabs.push(Span::styled(
            format!(" {name} "),
            if view.tab as usize == i {
                th().selected.bold()
            } else {
                dim()
            },
        ));
        tabs.push(Span::raw(" "));
    }
    tabs.push(Span::styled(" (Tab switches)", dim()));
    let tabs = Line::from(tabs);
    lines.insert(0, tabs);
    lines.insert(1, Line::raw(""));
    let footer = if ok && !view.has_work() {
        Line::from(vec![
            Span::raw("Nothing to do.   "),
            Span::styled("Enter", th().accent.bold()),
            Span::raw(" or "),
            Span::styled("Esc", th().accent.bold()),
            Span::raw(": back"),
        ])
    } else if ok {
        Line::from(vec![
            Span::styled("A", th().accent.bold()),
            Span::raw(" or "),
            Span::styled("Enter", th().accent.bold()),
            Span::raw(": run it now (as root; sudo may ask for your password)   "),
            Span::styled("Esc", th().accent.bold()),
            Span::raw(": back   ↑↓ PgUp PgDn: scroll"),
        ])
    } else if view.preview.is_some() {
        Line::from(vec![
            Span::styled(
                "emerge cannot do this as it stands (see above).  ",
                th().error,
            ),
            Span::styled("Esc", th().accent.bold()),
            Span::raw(": back"),
        ])
    } else {
        Line::from(vec![
            Span::styled("Esc", th().accent.bold()),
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

/// The preview's second tab: exactly what runs, so nothing is hidden
fn command_lines(view: &PreviewView) -> Vec<Line<'static>> {
    let plan = &view.plan;
    let mut lines = vec![Line::styled(
        "Checked as you, against a copy of the configuration with the changes in it:",
        Style::new().bold(),
    )];
    match stage::install_args(plan) {
        Some(args) => lines.push(Line::styled(
            format!("  emerge --pretend --verbose {}", args.join(" ")),
            th().accent,
        )),
        None => lines.push(Line::styled("  (no emerge run needed)", dim())),
    }
    lines.push(Line::raw(""));
    lines.push(Line::styled(
        "Then runs as root (sudo or doas), in the next screen:",
        Style::new().bold(),
    ));
    let (removable, cleanup) = view.preview.as_ref().map_or((Vec::new(), false), |p| {
        (p.removable.clone(), !p.cleanup.is_empty())
    });
    match stage::script(plan, &removable, cleanup, false) {
        Ok(script) => {
            for line in script.lines() {
                let style = if line.starts_with("emerge")
                    || line.starts_with("eselect")
                    || line.starts_with("emaint")
                {
                    th().accent
                } else {
                    Style::new()
                };
                lines.push(Line::styled(format!("  {line}"), style));
            }
        }
        Err(e) => lines.push(Line::styled(format!("  {e:#}"), th().error)),
    }
    lines.push(Line::raw(""));
    lines.push(Line::styled(
        "Every run is kept in the log (! in the main screen, and ~/.local/state/emberge/log).",
        dim(),
    ));
    lines
}

fn vt_colour(c: vt100::Color) -> Color {
    match c {
        vt100::Color::Default => Color::Reset,
        vt100::Color::Idx(i) => Color::Indexed(i),
        vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

/// Where Portage builds a package (cat/pkg-1.0): the usual place, and the
/// one of the "build on disk" setting
fn build_logs(make_conf: &str, package: &str) -> Vec<std::path::PathBuf> {
    let tmp = settings::tokens(make_conf, "PORTAGE_TMPDIR")
        .and_then(|t| t.first().cloned())
        .unwrap_or_else(|| "/var/tmp".into());
    [tmp.as_str(), "/var/tmp/notmpfs"]
        .iter()
        .map(|d| {
            std::path::Path::new(d)
                .join("portage")
                .join(package)
                .join("temp/build.log")
        })
        .collect()
}

/// The last `n` lines of a file, reading only its end
fn file_tail(path: &std::path::Path, n: usize) -> Option<Vec<String>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(16 * 1024)))
        .ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<String> = text
        .lines()
        .map(|l| crate::runner::strip_escapes(l).replace('\t', "    "))
        .collect();
    Some(lines[lines.len().saturating_sub(n)..].to_vec())
}

/// Each package building now, with the end of its build log
/// The build phase, from the last ">>> " line of a build log
fn build_phase(log: &[String]) -> Option<&'static str> {
    log.iter().rev().find_map(|l| {
        let l = l.trim_start().strip_prefix(">>> ")?;
        Some(match () {
            _ if l.starts_with("Unpacking") || l.starts_with("Source unpacked") => "unpacking",
            _ if l.starts_with("Preparing") || l.starts_with("Source prepared") => "preparing",
            _ if l.starts_with("Configuring") || l.starts_with("Source configured") => {
                "configuring"
            }
            _ if l.starts_with("Compiling") => "compiling",
            _ if l.starts_with("Source compiled") || l.starts_with("Test") => "testing",
            _ if l.starts_with("Install") || l.starts_with("Completed installing") => "installing",
            _ if l.starts_with("Merging") || l.starts_with("Done.") => "merging",
            _ => return None,
        })
    })
}

fn draw_jobs(
    f: &mut Frame,
    area: Rect,
    progress: &crate::runner::Progress,
    make_conf: &str,
    history: Option<&History>,
) {
    let outer = block(
        " Jobs: each package building now (Ctrl-T: emerge's output) ".into(),
        true,
    );
    let inner = outer.inner(area);
    f.render_widget(outer, area);
    if progress.running.is_empty() {
        f.render_widget(
            Paragraph::new(Line::styled("Nothing is building right now.", dim())),
            inner,
        );
        return;
    }
    let jobs = progress.running.len() as u32;
    let rows = Layout::vertical((0..jobs).map(|_| Constraint::Ratio(1, jobs))).split(inner);
    for ((n, package, since), &row) in progress.running.iter().zip(rows.iter()) {
        let log = build_logs(make_conf, package)
            .into_iter()
            .find_map(|p| file_tail(&p, 400));
        let phase = log.as_deref().and_then(build_phase);
        let usual = history
            .and_then(|h| history::cp_of(package).and_then(|cp| h.estimate(cp)))
            .map(|u| format!(" of usually {}", history::short(u)))
            .unwrap_or_default();
        let log = log.map(|l| {
            let keep = row.height.saturating_sub(1) as usize;
            l[l.len().saturating_sub(keep)..].to_vec()
        });
        let mut lines = vec![Line::from(vec![
            Span::styled(format!("({n}) {package}"), Style::new().bold()),
            Span::styled(
                phase.map(|p| format!("  {p}")).unwrap_or_default(),
                th().accent,
            ),
            Span::styled(format!("  {}{usual}", elapsed(since.elapsed())), dim()),
        ])];
        match log {
            Some(tail) => lines.extend(tail.into_iter().map(|l| Line::styled(l, dim()))),
            None => lines.push(Line::styled(
                "  its build log cannot be read (it may be root's only: add yourself to the portage group)",
                dim(),
            )),
        }
        f.render_widget(Paragraph::new(lines), row);
    }
}

fn draw_running(
    f: &mut Frame,
    runner: &mut Runner,
    history: Option<&History>,
    zoomed: bool,
    jobs: Option<&str>,
) {
    let area = f.area();
    f.render_widget(Clear, area);
    // Zoomed: emerge's output gets all but the hint line
    let [head, pane, foot] = Layout::vertical([
        Constraint::Length(if zoomed { 0 } else { 4 }),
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
            let why = if runner.stopped {
                format!("as asked ({} done). r resumes", progress.completed)
            } else {
                why
            };
            (
                Line::styled(
                    format!("✗ Stopped after {}: {why}", elapsed(took)),
                    th().error.bold(),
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
                    th().accent,
                ),
                0.0,
            ),
        },
    };
    // Several at once (--jobs): each with its time so far
    let text = if runner.finished.is_none() && progress.running.len() > 1 {
        let mut spans = vec![Span::styled(
            format!(
                "{} of {} done · building {} at once: ",
                progress.completed,
                progress.current.as_ref().map_or(0, |c| c.1),
                progress.running.len()
            ),
            Style::new().bold(),
        )];
        for (i, (_, package, since)) in progress.running.iter().enumerate() {
            if i > 0 {
                spans.push(Span::styled(" · ", dim()));
            }
            spans.push(Span::raw(package.clone()));
            spans.push(Span::styled(
                format!(" {}", elapsed(since.elapsed())),
                dim(),
            ));
        }
        Line::from(spans)
    } else {
        text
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
                .gauge_style(th().accent)
                .label(format!("{} done", progress.completed)),
            gauge_area,
        );
    }

    if let Some(make_conf) = jobs {
        draw_jobs(f, pane, &progress, make_conf, history);
        f.render_widget(
            Paragraph::new(Line::styled(" Ctrl-T: back to emerge's output", dim())),
            foot,
        );
        return;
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
                // No colour: emerge's own colours go too
                let mut style = if th().kind == theme::Kind::Mono {
                    Style::new()
                } else {
                    Style::new()
                        .fg(vt_colour(cell.fgcolor()))
                        .bg(vt_colour(cell.bgcolor()))
                };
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
                        .set_symbol(if text.is_empty() { " " } else { text })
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

    let progress_note = match (&progress.current, runner.finished) {
        (Some((n, m, _)), None) if zoomed => format!("[{n}/{m}] "),
        _ => String::new(),
    };
    let hint = match runner.finished {
        Some((false, _)) => format!(
            " {progress_note}r: resume · s: resume, skipping the failed package · Enter: back · PgUp PgDn: scroll"
        ),
        Some(_) => format!(
            " {progress_note}Enter: back to the packages · PgUp PgDn: scroll · Ctrl-Z: zoom"
        ),
        None if runner.stop_after.is_some() => format!(
            " {progress_note}Stopping once the packages building now are done · Ctrl-X: go on to the end · Ctrl-T: jobs"
        ),
        None => format!(
            " {progress_note}Keys go to emerge · Ctrl-X: stop after this package · Ctrl-C: stop now · Ctrl-T: jobs · Ctrl-Z: zoom"
        ),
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
                PendingItem::Env(cp) => {
                    let what = match app.pending.env.get(cp) {
                        Some(set) if !set.is_empty() => {
                            let labels: Vec<&str> = stage::PRESETS
                                .iter()
                                .filter(|p| set.contains(p.name))
                                .map(|p| p.label)
                                .collect();
                            format!("build with: {}", labels.join(", "))
                        }
                        _ => "back to the usual build settings".to_owned(),
                    };
                    ("build   ", cp, what)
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
                Span::styled(kind, th().note),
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
            List::new(rows).highlight_style(th().selected),
            list_area,
            &mut state,
        );
        note_focus(list_area, 0, 0, state.offset(), state.selected());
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
                th().accent,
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
                th().selected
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
            Span::styled("Filter: ", th().accent),
            Span::raw(filter.clone()),
            Span::styled(if app.settings_view.typing { "█" } else { "" }, th().accent),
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
                        th().error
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
            th().selected
        } else {
            Style::new()
        }),
        padded(list_area),
        &mut view.options,
    );
    note_focus(
        padded(list_area),
        0,
        0,
        view.options.offset(),
        if in_options {
            view.options.selected()
        } else {
            None
        },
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
                th().accent,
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
        header.push(Line::styled(note.clone(), th().error));
    }
    header.push(if app.repo_typing || !app.repo_filter.is_empty() {
        Line::from(vec![
            Span::styled("Filter: ", th().accent),
            Span::raw(app.repo_filter.clone()),
            Span::styled(if app.repo_typing { "█" } else { "" }, th().accent),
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
                ("− ", th().error.bold())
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
                Span::styled(tag, th().accent),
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
        spans.push(Span::styled(r.homepage.clone(), th().accent));
        f.render_widget(Paragraph::new(Line::from(spans)), foot);
    }
    f.render_stateful_widget(
        List::new(items).highlight_style(th().selected),
        list_area,
        &mut app.repo_sel,
    );
    note_focus(
        list_area,
        0,
        0,
        app.repo_sel.offset(),
        app.repo_sel.selected(),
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
                    th().accent,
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
                Paragraph::new(Line::styled(e.clone(), th().error)).wrap(Wrap { trim: false }),
                inner,
            );
            return;
        }
        Some(Ok(list)) => list,
    };
    let from = match (&app.advisories_from, app.checking_security()) {
        (Some(when), true) => format!(" · from {when}, checking again…"),
        (Some(when), false) => format!(" · from {when}: the new check failed"),
        _ => String::new(),
    };
    let outer = block(
        format!(
            " Security advisories ({} affect this system{from}) ",
            list.len()
        ),
        true,
    );
    let inner = outer.inner(area);
    f.render_widget(outer, area);
    if list.is_empty() {
        f.render_widget(
            Paragraph::new(vec![
                Line::styled("✓ No advisory affects this system.", th().ok.bold()),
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
                Span::styled(format!("{}  ", a.id), th().error),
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
            .highlight_style(th().selected),
        list_area,
        &mut state,
    );
    note_focus(list_area, 0, 0, state.offset(), state.selected());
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
    let shown = if app.news_unread_only {
        ", unread only"
    } else {
        ""
    };
    let outer = block(
        format!(" News ({} unread{shown}) ", app.unread_news()),
        true,
    );
    let inner = outer.inner(area);
    f.render_widget(outer, area);
    let [list_area, text_area] =
        Layout::horizontal([Constraint::Percentage(38), Constraint::Percentage(62)]).areas(inner);

    let visible = app.news_visible();
    let items: Vec<ListItem> = visible
        .iter()
        .map(|&i| &app.news[i])
        .map(|n| {
            let (mark, style) = if n.unread {
                (th().mark("● ", "* "), Style::new().bold())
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
            .highlight_style(th().selected),
        list_area,
        &mut state,
    );
    note_focus(list_area, 0, 0, state.offset(), state.selected());

    if let Some(n) = visible.get(app.news_sel).map(|&i| &app.news[i]) {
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

fn draw_help(f: &mut Frame, app: &App) {
    let area = centered(f.area(), 80, 90);
    let filter = app.help_filter.to_lowercase();
    let matches = |keys: &str, what: &str| {
        filter.is_empty() || format!("{keys} {what}").to_lowercase().contains(&filter)
    };
    let key = |k: &str, what: &str| {
        Line::from(vec![
            Span::styled(format!("  {k:<18}"), th().accent),
            Span::raw(what.to_owned()),
        ])
    };
    let mut lines = Vec::new();
    // The search's own keys: typing goes into it, so they are fixed
    let search = [
        (
            "typing",
            "search names and descriptions (all words must match)",
        ),
        ("↑ ↓  PgUp PgDn", "move in the list while typing"),
        ("Enter", "open the package's USE flags"),
        ("Esc  Tab", "leave the search for the command keys"),
        ("Ctrl-U  Ctrl-W", "clear the search · delete its last word"),
        ("Ctrl-P", "command palette"),
    ];
    let found: Vec<_> = search.iter().filter(|(k, w)| matches(k, w)).collect();
    if !found.is_empty() {
        lines.push(Line::styled(
            "Search (where you start)",
            Style::new().bold(),
        ));
        lines.extend(found.iter().map(|(k, w)| key(k, w)));
        lines.push(Line::raw(""));
    }
    for ctx in Ctx::ALL {
        let rows: Vec<Line> = keys::BINDINGS
            .iter()
            .enumerate()
            .filter(|(_, b)| b.ctx == ctx)
            .filter_map(|(i, b)| {
                let shown = app.keys.keys_of(i).join("  ");
                let shown = if shown.is_empty() {
                    "(unbound)".to_owned()
                } else {
                    shown
                };
                matches(&format!("{shown} {}", b.action), b.desc).then(|| key(&shown, b.desc))
            })
            .collect();
        if !rows.is_empty() {
            lines.push(Line::styled(ctx.title(), Style::new().bold()));
            lines.extend(rows);
            lines.push(Line::raw(""));
        }
    }
    let t = th();
    let marks = [
        (
            format!("{}  +  {}", t.mark("●", "*"), t.mark("−", "-")),
            "installed · queued for installation · marked for removal",
        ),
        ("[x]  [ ]".to_owned(), "USE flag on · off (red · blue)"),
        (
            t.mark("⚙", "!").to_owned(),
            "this flag's setting is why the package compiles",
        ),
        (
            format!("{} installed", t.mark("≠", "!=")),
            "the installed copy was built with the other setting",
        ),
        (
            "mouse".to_owned(),
            "click to select, click a highlighted flag to switch it, wheel scrolls",
        ),
    ];
    let marks: Vec<_> = marks.iter().filter(|(k, w)| matches(k, w)).collect();
    if !marks.is_empty() {
        lines.push(Line::styled("Marks", Style::new().bold()));
        lines.extend(marks.iter().map(|(k, w)| key(k, w)));
        lines.push(Line::raw(""));
    }
    if lines.is_empty() {
        lines.push(Line::styled(
            format!("No key matches \"{}\"", app.help_filter),
            dim(),
        ));
        lines.push(Line::raw(""));
    }
    lines.push(Line::styled(
        "Nothing runs as root without a preview first: U, D, A and the fixes all open it.",
        dim(),
    ));
    lines.push(Line::styled(
        format!(
            "emberge writes only its zz-emberge files in /etc/portage/package.*, and make.conf from G. Keys and colours: {}",
            crate::config::path().display()
        ),
        dim(),
    ));
    f.render_widget(Clear, area);
    let title = if app.help_filter.is_empty() {
        " Help: type to filter · ↑↓ PgUp PgDn scroll · Esc close ".to_owned()
    } else {
        format!(" Help: \"{}\" · Esc clears ", app.help_filter)
    };
    f.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((app.help_scroll, 0))
            .block(block(title, true)),
        area,
    );
}

fn draw_backups(f: &mut Frame, app: &App) {
    let Mode::Backups(view) = &app.mode else {
        return;
    };
    let area = centered(f.area(), 90, 80);
    f.render_widget(Clear, area);
    let outer = block(format!(" Backups in {} ", stage::BACKUP_DIR), true);
    let inner = outer.inner(area);
    f.render_widget(outer, area);
    if view.list.is_empty() {
        f.render_widget(
            Paragraph::new(vec![
                Line::raw("No backups yet."),
                Line::styled(
                    "Each apply keeps the files it replaces here, one folder per apply.",
                    dim(),
                ),
            ]),
            inner,
        );
        return;
    }
    let backup = &view.list[view.sel.min(view.list.len() - 1)];
    if view.confirm {
        let mut lines = vec![
            Line::styled(
                format!(
                    "Put back the {} file(s) of {}:",
                    backup.files.len(),
                    backup.name
                ),
                Style::new().bold(),
            ),
            Line::raw(""),
        ];
        lines.extend(backup.files.iter().map(|f| Line::raw(format!("  {f}"))));
        lines.push(Line::raw(""));
        lines.push(Line::styled(
            "The files there now are kept in a new backup first. Runs as root:",
            dim(),
        ));
        lines.extend(
            stage::restore_script(backup)
                .lines()
                .map(|l| Line::styled(format!("  {l}"), th().note)),
        );
        f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
        return;
    }
    let rows: Vec<ListItem> = view
        .list
        .iter()
        .map(|b| {
            // 20261218-090000 -> 2026-12-18 09:00:00
            let n = &b.name;
            let when = if n.len() == 15 {
                format!(
                    "{}-{}-{} {}:{}:{}",
                    &n[..4],
                    &n[4..6],
                    &n[6..8],
                    &n[9..11],
                    &n[11..13],
                    &n[13..15]
                )
            } else {
                n.clone()
            };
            ListItem::new(Line::from(vec![
                Span::styled(format!("{when}  "), Style::new().bold()),
                Span::styled(b.files.join(", "), dim()),
            ]))
        })
        .collect();
    let mut state = ListState::default().with_selected(Some(view.sel));
    f.render_stateful_widget(
        List::new(rows).highlight_style(th().selected),
        inner,
        &mut state,
    );
    note_focus(inner, 0, 0, state.offset(), state.selected());
}

/// How emberge gets root here, and whether build logs can be read
fn root_status() -> Line<'static> {
    // The same on every machine the tests run on
    #[cfg(test)]
    let prefix: anyhow::Result<Option<&str>> = Ok(Some("sudo"));
    #[cfg(not(test))]
    let prefix = stage::privilege_prefix();
    let how = match &prefix {
        Ok(None) => Span::styled("running as root: no password asked", yellow()),
        Ok(Some(tool)) => Span::styled(
            format!("applies run with {tool}, which asks for your password in the emerge pane"),
            green(),
        ),
        Err(_) => Span::styled(
            "neither sudo nor doas found: emberge can preview, but applying needs root",
            th().error,
        ),
    };
    let user = std::env::var("USER").unwrap_or_default();
    let in_portage = std::fs::read_to_string("/etc/group").is_ok_and(|g| {
        g.lines().any(|l| {
            l.starts_with("portage:")
                && l.rsplit(':')
                    .next()
                    .is_some_and(|m| m.split(',').any(|u| u == user))
        })
    });
    let mut spans = vec![Span::styled("  Root   ", th().accent.bold()), how];
    if !in_portage && !cfg!(test) && matches!(prefix, Ok(Some(_))) {
        spans.push(Span::styled(
            " · not in the portage group: the jobs view cannot read build logs",
            dim(),
        ));
    }
    Line::from(spans)
}

fn draw_welcome(f: &mut Frame, view: &crate::app::WelcomeView) {
    use crate::app::WELCOME;
    let full = f.area();
    let width = full.width.saturating_sub(4).min(88);
    let height = (WELCOME.len() as u16 * 2 + 16).min(full.height);
    let area = Rect {
        x: full.x + (full.width - width) / 2,
        y: full.y + (full.height - height) / 2,
        width,
        height,
    };
    f.render_widget(Clear, area);
    let outer = block(" Welcome to emberge ".into(), true);
    let inner = outer.inner(area);
    f.render_widget(outer, area);
    let mut lines = vec![
        Line::raw("emberge shows what Portage would do before it does it. Three things to know:"),
        Line::raw(""),
        Line::from(vec![
            Span::styled("  type ", th().accent.bold()),
            Span::raw("to search; Enter opens a package's USE flags"),
        ]),
        Line::from(vec![
            Span::styled("  A    ", th().accent.bold()),
            Span::raw("previews every change; nothing is written before you confirm"),
        ]),
        Line::from(vec![
            Span::styled("  ?  : ", th().accent.bold()),
            Span::raw("list every key, or find a command by name (Space: keys here)"),
        ]),
        Line::raw(""),
        root_status(),
        Line::raw(""),
        Line::styled(
            "A few choices (saved in ~/.config/emberge/config.toml):",
            dim(),
        ),
        Line::raw(""),
    ];
    for (i, (name, values, desc)) in WELCOME.iter().enumerate() {
        let mut spans = vec![Span::styled(format!("  {name:<14}"), Style::new().bold())];
        for (v, value) in values.iter().enumerate() {
            let label = match *value {
                "true" => "on",
                "false" => "off",
                other => other,
            };
            if v == view.choice[i] {
                spans.push(Span::styled(format!(" {label} "), th().chip(th().accent)));
            } else {
                spans.push(Span::styled(format!(" {label} "), dim()));
            }
        }
        let mut line = Line::from(spans);
        if i == view.sel {
            line = line.style(th().selected);
        }
        lines.push(line);
        lines.push(Line::styled(format!("                {desc}"), dim()));
    }
    lines.push(Line::raw(""));
    lines.push(Line::styled(
        "Enter saves · Esc keeps the defaults (both only once)",
        dim(),
    ));
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
    note_focus(inner, 10, 2, 0, Some(view.sel * 2));
}

/// The keys that work in `ctx`, in columns at the bottom of the screen
/// (which-key)
fn draw_which_key(f: &mut Frame, app: &App) {
    let Mode::WhichKey(ctx) = app.mode else {
        return;
    };
    let skip = [
        "up",
        "down",
        "page-up",
        "page-down",
        "top",
        "bottom",
        "which-key",
        "pane-search",
        "pane-list",
        "pane-flags",
        "pane-versions",
    ];
    let mut entries: Vec<(String, &str)> = Vec::new();
    for c in ctx.chain() {
        for (i, b) in keys::BINDINGS.iter().enumerate() {
            if b.ctx != *c || skip.contains(&b.action) {
                continue;
            }
            let Some(key) = app.keys.keys_of(i).first().cloned() else {
                continue;
            };
            let label = b.hint.unwrap_or(b.action);
            entries.push((key, label));
        }
    }
    let full = f.area();
    let col_w = 26u16;
    let cols = (full.width.saturating_sub(4) / col_w).max(1) as usize;
    let rows = entries.len().div_ceil(cols);
    let height = (rows as u16 + 2).min(full.height.saturating_sub(2));
    let area = Rect {
        x: full.x,
        y: full.bottom().saturating_sub(height + 1),
        width: full.width,
        height,
    };
    f.render_widget(Clear, area);
    let outer = block(format!(" {}: press a key ", ctx.title()), true);
    let inner = outer.inner(area);
    f.render_widget(outer, area);
    let columns = Layout::horizontal((0..cols).map(|_| Constraint::Length(col_w))).split(inner);
    for (c, &col) in columns.iter().enumerate() {
        let lines: Vec<Line> = entries
            .iter()
            .skip(c * rows)
            .take(rows)
            .map(|(key, label)| {
                Line::from(vec![
                    Span::styled(format!("{key:>6} "), th().accent.bold()),
                    Span::raw(label.to_string()),
                ])
            })
            .collect();
        f.render_widget(Paragraph::new(lines), col);
    }
}

fn draw_palette(f: &mut Frame, app: &App) {
    let Mode::Palette(view) = &app.mode else {
        return;
    };
    let full = f.area();
    let width = full.width.saturating_sub(4).min(90);
    let height = full.height.saturating_sub(4).min(22);
    let area = Rect {
        x: full.x + (full.width - width) / 2,
        y: full.y + 2,
        width,
        height,
    };
    f.render_widget(Clear, area);
    let outer = block(
        " Commands: type to find, Enter runs, Esc closes ".into(),
        true,
    );
    let inner = outer.inner(area);
    f.render_widget(outer, area);
    let [input, list_area] =
        Layout::vertical([Constraint::Length(2), Constraint::Min(1)]).areas(inner);
    f.render_widget(
        Paragraph::new(Line::from(
            vec![Span::styled("> ", th().accent)]
                .into_iter()
                .chain(text_with_cursor(&view.query, view.cursor, true))
                .collect::<Vec<_>>(),
        )),
        input,
    );
    let items = app.palette_items();
    let rows: Vec<ListItem> = items
        .iter()
        .map(|&i| {
            let b = &keys::BINDINGS[i];
            let keys = app.keys.keys_of(i).join(" ");
            ListItem::new(Line::from(vec![
                Span::styled(
                    format!("{:<16}", b.action.replace('-', " ")),
                    Style::new().bold(),
                ),
                Span::raw(b.desc.to_owned()),
                Span::styled(format!("  {keys}"), th().accent),
            ]))
        })
        .collect();
    if rows.is_empty() {
        f.render_widget(
            Paragraph::new(Line::styled("No command matches", dim())),
            list_area,
        );
        return;
    }
    let mut state = ListState::default().with_selected(Some(view.sel.min(rows.len() - 1)));
    f.render_stateful_widget(
        List::new(rows).highlight_style(th().selected),
        list_area,
        &mut state,
    );
    note_focus(list_area, 0, 0, state.offset(), state.selected());
}

fn draw_log(f: &mut Frame, app: &App) {
    let area = centered(f.area(), 90, 90);
    f.render_widget(Clear, area);
    let mut lines = vec![Line::styled(
        format!(
            "What emberge ran as root in this session (all sessions: {}/log)",
            crate::config::state_dir().display()
        ),
        dim(),
    )];
    lines.push(Line::raw(""));
    if app.log.is_empty() {
        lines.push(Line::styled(
            "Nothing yet: every command run as root shows here, as the shell script it is.",
            dim(),
        ));
    }
    for entry in &app.log {
        lines.push(Line::from(vec![
            Span::styled(format!("{}  ", entry.when), dim()),
            Span::styled(entry.what.clone(), Style::new().bold()),
        ]));
        for l in entry.detail.lines() {
            lines.push(Line::styled(format!("    {l}"), th().accent));
        }
        lines.push(Line::raw(""));
    }
    f.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((app.log_scroll, 0))
            .block(block(" Command log (Esc closes) ".into(), true)),
        area,
    );
}

/// Lines that differ, in order, with a little context: a plain LCS diff
/// (ebuilds are a few hundred lines)
pub fn diff_lines(old: &str, new: &str) -> Vec<(char, String)> {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    let (n, m) = (a.len(), b.len());
    let mut lcs = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i][j] = if a[i] == b[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    let mut all = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < n || j < m {
        if i < n && j < m && a[i] == b[j] {
            all.push((' ', a[i].to_owned()));
            i += 1;
            j += 1;
        } else if j < m && (i == n || lcs[i][j + 1] >= lcs[i + 1][j]) {
            all.push(('+', b[j].to_owned()));
            j += 1;
        } else {
            all.push(('-', a[i].to_owned()));
            i += 1;
        }
    }
    // Keep two lines of context around the changes
    let near: Vec<bool> = (0..all.len())
        .map(|k| {
            let lo = k.saturating_sub(2);
            let hi = (k + 3).min(all.len());
            all[lo..hi].iter().any(|(c, _)| *c != ' ')
        })
        .collect();
    let mut out = Vec::new();
    let mut skipped = false;
    for (k, line) in all.into_iter().enumerate() {
        if near[k] {
            if skipped {
                out.push(('@', "…".to_owned()));
                skipped = false;
            }
            out.push(line);
        } else {
            skipped = true;
        }
    }
    out
}

fn draw_ebuild(f: &mut Frame, view: &crate::app::EbuildView) {
    let area = centered(f.area(), 92, 92);
    f.render_widget(Clear, area);
    let mut lines = Vec::new();
    let mut title = format!(" {}.ebuild (Esc closes) ", view.cpv);
    match &view.answer {
        None => lines.push(Line::styled("Reading the ebuild…", th().accent)),
        Some(Err(e)) => lines.push(Line::styled(e.clone(), th().error)),
        Some(Ok(e)) => {
            let comparable = !e.installed_cpv.is_empty() && e.installed_cpv != e.cpv;
            if view.diff && comparable {
                title = format!(
                    " {} compared with the installed {} (d: whole file) ",
                    e.cpv, e.installed_cpv
                );
                let diff = diff_lines(&e.installed_text, &e.text);
                if diff.is_empty() {
                    lines.push(Line::styled("The ebuilds are the same.", dim()));
                }
                for (c, l) in diff {
                    let style = match c {
                        '+' => green(),
                        '-' => th().error,
                        '@' => th().accent,
                        _ => dim(),
                    };
                    lines.push(Line::styled(format!("{c} {l}"), style));
                }
            } else {
                lines.push(Line::styled(
                    format!("{}  (from {})", e.path, e.repo),
                    dim(),
                ));
                if comparable {
                    lines.push(Line::styled(
                        format!("d: what changed from the installed {}", e.installed_cpv),
                        dim(),
                    ));
                }
                lines.push(Line::raw(""));
                for l in e.text.lines() {
                    let style = if l.trim_start().starts_with('#') {
                        dim()
                    } else {
                        Style::new()
                    };
                    lines.push(Line::styled(l.replace('\t', "    "), style));
                }
            }
        }
    }
    f.render_widget(
        Paragraph::new(lines)
            .scroll((view.scroll, 0))
            .block(block(title, true)),
        area,
    );
}

fn draw_env(f: &mut Frame, app: &App) {
    let Mode::Env(view) = &app.mode else {
        return;
    };
    let full = f.area();
    let width = full.width.saturating_sub(4).min(96);
    let height = (stage::PRESETS.len() as u16 + 8).min(full.height);
    let area = Rect {
        x: full.x + (full.width - width) / 2,
        y: full.y + (full.height - height) / 2,
        width,
        height,
    };
    f.render_widget(Clear, area);
    let outer = block(format!(" Build settings for {} ", view.cp), true);
    let inner = outer.inner(area);
    f.render_widget(outer, area);
    let on = app.pending.env.get(&view.cp);
    let saved = app.saved.env.get(&view.cp);
    let mut lines = vec![
        Line::styled(
            "Set only for this package, in /etc/portage/package.env. They apply the next time it is built.",
            dim(),
        ),
        Line::raw(""),
    ];
    for (i, p) in stage::PRESETS.iter().enumerate() {
        let is_on = on.is_some_and(|s| s.contains(p.name));
        let was_on = saved.is_some_and(|s| s.contains(p.name));
        let mut spans = vec![
            Span::raw(if is_on { "[x] " } else { "[ ] " }),
            Span::styled(format!("{:<28}", p.label), Style::new().bold()),
            Span::styled(p.desc.to_owned(), dim()),
        ];
        if is_on != was_on {
            spans.push(Span::styled("  changed", yellow().bold()));
        }
        let mut line = Line::from(spans);
        if i == view.sel {
            line = line.style(th().selected);
        }
        lines.push(line);
    }
    lines.push(Line::raw(""));
    lines.push(Line::styled(
        "Space switches · Esc closes · A applies (with the other changes)",
        dim(),
    ));
    f.render_widget(Paragraph::new(lines), inner);
    note_focus(inner, 2, 0, 0, Some(view.sel));
}

fn draw_why(f: &mut Frame, view: &WhyView) {
    let area = centered(f.area(), 80, 80);
    f.render_widget(Clear, area);
    let mut lines = Vec::new();
    match &view.answer {
        None => lines.push(Line::styled(
            "Reading what every installed package depends on…",
            th().accent,
        )),
        Some(Err(e)) => lines.push(Line::styled(e.clone(), th().error)),
        Some(Ok(a)) => {
            let reason = if a.in_world {
                "You installed it on purpose: it is in the world file."
            } else if a.in_system {
                "It is part of the profile's @system set."
            } else if a.needed_by.is_empty() {
                "Nothing needs it and it is not in the world file: emerge --depclean (D) would remove it."
            } else {
                "It was pulled in as a dependency."
            };
            lines.push(Line::styled(reason, Style::new().bold()));
            lines.push(Line::raw(""));
            if a.chain.len() > 1 {
                lines.push(Line::styled("Installed because of:", Style::new().bold()));
                let arrow = th().mark(" → ", " -> ");
                lines.push(Line::styled(
                    format!("  {}", a.chain.join(arrow)),
                    th().accent,
                ));
                lines.push(Line::styled(
                    format!("  ({} is in the world file or @system)", a.chain[0]),
                    dim(),
                ));
                lines.push(Line::raw(""));
            }
            if !a.needed_by.is_empty() {
                lines.push(Line::styled(
                    format!("Needed by {} installed packages:", a.needed_by.len()),
                    Style::new().bold(),
                ));
                for n in &a.needed_by {
                    let mut spans = vec![
                        Span::raw(format!("  {:<44}", n.cpv)),
                        Span::styled(format!("{:<16}", n.kinds.join(", ")), dim()),
                        Span::styled(n.atom.clone(), dim()),
                    ];
                    if n.in_world {
                        spans.push(Span::styled("  world", th().ok));
                    }
                    lines.push(Line::from(spans));
                }
            }
        }
    }
    f.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((view.scroll, 0))
            .block(block(
                format!(" Why is {} installed? (Esc closes) ", view.cp),
                true,
            )),
        area,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_build_phase() {
        let log: Vec<String> = [
            ">>> Unpacking source...",
            ">>> Source configured.",
            ">>> Compiling source in /var/tmp/portage/a/b-1/work/b-1 ...",
            "make -j8",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(super::build_phase(&log), Some("compiling"));
        assert_eq!(super::build_phase(&log[..2]), Some("configuring"));
        assert_eq!(super::build_phase(&[]), None);
    }

    #[test]
    fn diffs_keep_context() {
        let old = "a\nb\nc\nd\ne\nf\ng\nh\n";
        let new = "a\nb\nc\nd\nE\nf\ng\nh\n";
        let d = diff_lines(old, new);
        assert!(d.contains(&('-', "e".to_owned())));
        assert!(d.contains(&('+', "E".to_owned())));
        assert!(!d.iter().any(|(_, l)| l == "a"));
        assert_eq!(d.first().unwrap().0, '@');
    }

    #[test]
    fn hints_fit_and_keep_help() {
        let hints = vec![
            ("Enter".to_owned(), "flags"),
            ("+".to_owned(), "install"),
            ("-".to_owned(), "remove"),
            ("?".to_owned(), "help"),
        ];
        let wide = fit_hints(&hints, 200);
        assert_eq!(wide, " Enter flags · + install · - remove · ? help");
        let narrow = fit_hints(&hints, 30);
        assert!(narrow.ends_with("… · ? help"), "{narrow}");
        assert!(narrow.chars().count() <= 30, "{narrow}");
    }
}

/// The screens drawn into a fixed-size buffer and compared with the
/// snapshots in src/snapshots (review changes with `cargo insta review`, or
/// accept them with INSTA_UPDATE=always cargo test)
#[cfg(test)]
mod snapshots {
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::Terminal;

    use crate::app::App;

    fn render(app: &mut App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| super::draw(f, app)).unwrap();
        terminal.backend().to_string()
    }

    fn press(app: &mut App, c: char) {
        app.press(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }

    fn code(app: &mut App, code: KeyCode) {
        app.press(KeyEvent::new(code, KeyModifiers::NONE));
    }

    #[test]
    fn which_key_popup() {
        let mut app = App::for_tests();
        code(&mut app, KeyCode::Esc);
        press(&mut app, ' ');
        insta::assert_snapshot!(render(&mut app, 110, 32));
    }

    #[test]
    fn first_start() {
        let mut app = App::for_tests();
        app.mode = crate::app::Mode::Welcome(Default::default());
        code(&mut app, KeyCode::Down);
        code(&mut app, KeyCode::Right);
        insta::assert_snapshot!(render(&mut app, 110, 34));
    }

    #[test]
    fn screen_reader_cursor_follows_the_selection() {
        let mut app = App::for_tests();
        app.screen_reader = true;
        code(&mut app, KeyCode::Esc);
        code(&mut app, KeyCode::Down);
        let mut terminal = Terminal::new(TestBackend::new(110, 32)).unwrap();
        terminal.draw(|f| super::draw(f, &mut app)).unwrap();
        // The list starts below the search (3 rows) and its border: row 5
        // is the second package
        let at = terminal.get_cursor_position().unwrap();
        assert_eq!((at.x, at.y), (1, 5));
    }

    #[test]
    fn main_screen() {
        let mut app = App::for_tests();
        insta::assert_snapshot!(render(&mut app, 110, 32));
    }

    #[test]
    fn narrow_screen_stacks_the_panes() {
        let mut app = App::for_tests();
        insta::assert_snapshot!(render(&mut app, 80, 36));
    }

    #[test]
    fn flags_focused_with_a_change() {
        let mut app = App::for_tests();
        code(&mut app, KeyCode::Esc);
        code(&mut app, KeyCode::Enter);
        press(&mut app, ' ');
        insta::assert_snapshot!(render(&mut app, 110, 32));
    }

    #[test]
    fn help_filtered() {
        let mut app = App::for_tests();
        code(&mut app, KeyCode::Esc);
        press(&mut app, '?');
        for c in "undo".chars() {
            press(&mut app, c);
        }
        insta::assert_snapshot!(render(&mut app, 110, 32));
    }

    #[test]
    fn command_palette() {
        let mut app = App::for_tests();
        code(&mut app, KeyCode::Esc);
        press(&mut app, ':');
        for c in "update".chars() {
            press(&mut app, c);
        }
        insta::assert_snapshot!(render(&mut app, 110, 32));
    }

    #[test]
    fn too_small() {
        let mut app = App::for_tests();
        insta::assert_snapshot!(render(&mut app, 40, 10));
    }
}
