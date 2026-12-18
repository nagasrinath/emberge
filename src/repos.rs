//! Overlays: the enabled repositories and the ones eselect repository can
//! enable, from Gentoo's list (repositories.xml).

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct Available {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub homepage: String,
    /// "core", "stable", "testing", "experimental", "graveyard"
    #[serde(default)]
    pub quality: String,
    /// Maintained by Gentoo developers
    #[serde(default)]
    pub official: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Enabled {
    pub name: String,
    #[serde(default)]
    pub location: String,
    /// Added by eselect repository (so it can disable it)
    #[serde(default)]
    pub managed: bool,
    /// Installed packages that come from it
    #[serde(default)]
    pub installed: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RepoInfo {
    pub available: Vec<Available>,
    pub enabled: Vec<Enabled>,
    #[serde(default)]
    pub note: Option<String>,
}

/// One line of the overlays screen
#[derive(Debug, Clone)]
pub struct Row {
    pub name: String,
    pub description: String,
    pub official: bool,
    pub quality: String,
    pub homepage: String,
    pub enabled: Option<Enabled>,
}

impl RepoInfo {
    /// Enabled repositories first (gentoo on top), then the others by name,
    /// keeping those whose name or description contains every word of `filter`
    pub fn rows(&self, filter: &str) -> Vec<Row> {
        let filter = filter.to_lowercase();
        let find = |name: &str| self.available.iter().find(|a| a.name == name);
        let mut rows: Vec<Row> = self
            .enabled
            .iter()
            .map(|e| {
                let a = find(&e.name);
                Row {
                    name: e.name.clone(),
                    description: a.map_or_else(
                        || {
                            if e.name == "gentoo" {
                                "The Gentoo repository".to_owned()
                            } else {
                                e.location.clone()
                            }
                        },
                        |a| a.description.clone(),
                    ),
                    official: a.is_some_and(|a| a.official) || e.name == "gentoo",
                    quality: a.map_or_else(String::new, |a| a.quality.clone()),
                    homepage: a.map_or_else(String::new, |a| a.homepage.clone()),
                    enabled: Some(e.clone()),
                }
            })
            .collect();
        rows.sort_by_key(|r| (r.name != "gentoo", r.name.to_lowercase()));
        let mut others: Vec<Row> = self
            .available
            .iter()
            .filter(|a| !self.enabled.iter().any(|e| e.name == a.name))
            .map(|a| Row {
                name: a.name.clone(),
                description: a.description.clone(),
                official: a.official,
                quality: a.quality.clone(),
                homepage: a.homepage.clone(),
                enabled: None,
            })
            .collect();
        others.sort_by_key(|r| r.name.to_lowercase());
        rows.extend(others);
        rows.retain(|r| {
            let hay = format!("{} {}", r.name, r.description).to_lowercase();
            filter.split_whitespace().all(|w| hay.contains(w))
        });
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enabled_first_then_filtered() {
        let info = RepoInfo {
            available: vec![
                Available {
                    name: "zest".into(),
                    description: "Fonts and themes".into(),
                    homepage: String::new(),
                    quality: "experimental".into(),
                    official: false,
                },
                Available {
                    name: "guru".into(),
                    description: "Ebuild repository entirely maintained by Gentoo users".into(),
                    homepage: String::new(),
                    quality: "experimental".into(),
                    official: true,
                },
            ],
            enabled: vec![
                Enabled {
                    name: "guru".into(),
                    location: "/var/db/repos/guru".into(),
                    managed: true,
                    installed: 9,
                },
                Enabled {
                    name: "gentoo".into(),
                    location: "/var/db/repos/gentoo".into(),
                    managed: false,
                    installed: 953,
                },
            ],
            note: None,
        };
        let names: Vec<String> = info.rows("").into_iter().map(|r| r.name).collect();
        assert_eq!(names, ["gentoo", "guru", "zest"]);
        let found = info.rows("themes fonts");
        assert_eq!(found.len(), 1);
        assert!(found[0].enabled.is_none());
        assert!(info.rows("")[1].official);
    }
}
