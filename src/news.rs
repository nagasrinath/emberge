//! Gentoo news items: the unread and read lists in /var/lib/gentoo/news, and
//! the texts in each repository's metadata/news.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

const STATE_DIR: &str = "/var/lib/gentoo/news";

#[derive(Debug, Clone, PartialEq)]
pub struct NewsItem {
    /// "2026-10-15-plasma68-retires-x11"
    pub name: String,
    pub repo: String,
    pub title: String,
    pub posted: String,
    pub author: String,
    pub body: String,
    pub unread: bool,
}

fn names(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Splits a news item into its headers and its text
pub fn parse(text: &str) -> (BTreeMap<String, String>, String) {
    let mut headers = BTreeMap::new();
    let mut lines = text.lines();
    for line in lines.by_ref() {
        if line.trim().is_empty() {
            break;
        }
        if let Some((key, value)) = line.split_once(':') {
            headers.insert(key.trim().to_owned(), value.trim().to_owned());
        }
    }
    let body = lines.collect::<Vec<_>>().join("\n").trim_end().to_owned();
    (headers, body)
}

/// The English text of an item, or whichever language there is
fn item_text(dir: &Path, name: &str) -> Option<String> {
    fs::read_to_string(dir.join(format!("{name}.en.txt")))
        .ok()
        .or_else(|| {
            fs::read_dir(dir)
                .ok()?
                .flatten()
                .find(|e| e.file_name().to_string_lossy().ends_with(".txt"))
                .and_then(|e| fs::read_to_string(e.path()).ok())
        })
}

/// Unread items first, then read ones; newest first within each.
/// `repos` maps repository names to their locations.
pub fn load(repos: &BTreeMap<String, String>) -> Vec<NewsItem> {
    let mut items = Vec::new();
    for (repo, location) in repos {
        let unread = names(&Path::new(STATE_DIR).join(format!("news-{repo}.unread")));
        let read = names(&Path::new(STATE_DIR).join(format!("news-{repo}.read")));
        for (name, is_unread) in unread.iter().map(|n| (n, true)).chain(
            read.iter()
                .filter(|n| !unread.contains(n))
                .map(|n| (n, false)),
        ) {
            let dir = Path::new(location).join("metadata/news").join(name);
            let Some(text) = item_text(&dir, name) else {
                continue;
            };
            let (headers, body) = parse(&text);
            let get = |k: &str| headers.get(k).cloned().unwrap_or_default();
            items.push(NewsItem {
                name: name.clone(),
                repo: repo.clone(),
                title: if headers.contains_key("Title") {
                    get("Title")
                } else {
                    name.clone()
                },
                posted: get("Posted"),
                author: get("Author"),
                body,
                unread: is_unread,
            });
        }
    }
    items.sort_by(|a, b| {
        b.unread
            .cmp(&a.unread)
            .then_with(|| b.posted.cmp(&a.posted))
    });
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_an_item() {
        let (headers, body) = parse(
            "Title: KDE Plasma 6.8 retires X11 session\nAuthor: A <a@gentoo.org>\nPosted: 2026-10-15\n\nSupport for X11...\n\nMore.\n",
        );
        assert_eq!(headers["Title"], "KDE Plasma 6.8 retires X11 session");
        assert_eq!(headers["Posted"], "2026-10-15");
        assert_eq!(body, "Support for X11...\n\nMore.");
    }
}
