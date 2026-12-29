//! The program list: comes from the website, with a built-in copy as a fallback.

use serde::Deserialize;

pub const LIST_URL: &str = "https://www.herrhebeler.de/assets/programs.json";
const BUILT_IN: &str = include_str!("../programs.json");

/// Programs that are not in winget but have a fixed official download link.
/// They live here and not in the online list on purpose: the list can only pick one of these,
/// it can never point the admin helper at some other file.
pub struct Direct {
    pub key: &'static str,
    pub url: &'static str,
    pub args: &'static [&'static str],
    /// The installer only runs if it is validly signed by exactly this company.
    pub publisher: &'static str,
    /// Counts as installed if a program with a name starting like this exists.
    pub installed: &'static str,
}

pub const DIRECTS: &[Direct] = &[Direct {
    key: "flstudio",
    url: "https://support.image-line.com/redirect/flstudio_win_installer",
    args: &["/S"],
    publisher: "Image Line NV",
    installed: "FL Studio",
}];

pub fn direct(key: &str) -> Option<&'static Direct> {
    DIRECTS.iter().find(|d| d.key == key)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Winget(String),
    Direct(&'static str),
    Website(String),
}

#[derive(Clone, Debug)]
pub struct App {
    pub name: String,
    pub source: Source,
    pub basic: bool,
    /// Installs per user, without admin rights.
    pub user: bool,
}

pub struct Group {
    pub name: String,
    pub apps: Vec<App>,
}

#[derive(Deserialize)]
struct RawList {
    groups: Vec<RawGroup>,
}
#[derive(Deserialize)]
struct RawGroup {
    name: String,
    apps: Vec<RawApp>,
}
#[derive(Deserialize)]
struct RawApp {
    name: String,
    id: Option<String>,
    url: Option<String>,
    direct: Option<String>,
    #[serde(default)]
    basic: bool,
    #[serde(default)]
    user: bool,
}

/// Only plain winget IDs get through, so the list can never smuggle in a command.
pub fn valid_id(id: &str) -> bool {
    id.starts_with(|c: char| c.is_ascii_alphanumeric())
        && id.chars().all(|c| c.is_ascii_alphanumeric() || ".+_-".contains(c))
}

fn valid_url(url: &str) -> bool {
    url.strip_prefix("https://").is_some_and(|rest| {
        rest.starts_with(|c: char| c.is_ascii_alphanumeric())
            && rest.chars().all(|c| c.is_ascii_alphanumeric() || "._~/%-".contains(c))
    })
}

/// Entries that make no sense are skipped, a list without any usable entry is an error.
pub fn parse(json: &str) -> Option<Vec<Group>> {
    let raw: RawList = serde_json::from_str(json.trim_start_matches('\u{feff}')).ok()?;
    let groups: Vec<Group> = raw
        .groups
        .into_iter()
        .map(|g| Group {
            name: g.name,
            apps: g.apps.into_iter().filter_map(convert).collect(),
        })
        .filter(|g| !g.apps.is_empty())
        .collect();
    (!groups.is_empty()).then_some(groups)
}

fn convert(a: RawApp) -> Option<App> {
    let source = match (a.id, a.url, a.direct) {
        (Some(id), None, None) if valid_id(&id) => Source::Winget(id),
        (None, Some(url), None) if valid_url(&url) => Source::Website(url),
        (None, None, Some(key)) => Source::Direct(direct(&key)?.key),
        _ => return None,
    };
    (!a.name.is_empty()).then_some(App { name: a.name, source, basic: a.basic, user: a.user })
}

pub fn built_in() -> Vec<Group> {
    parse(BUILT_IN).expect("built-in list is valid")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_list_loses_nothing() {
        let raw: RawList = serde_json::from_str(BUILT_IN).unwrap();
        let expected: usize = raw.groups.iter().map(|g| g.apps.len()).sum();
        let got: usize = built_in().iter().map(|g| g.apps.len()).sum();
        assert_eq!(got, expected);
    }

    #[test]
    fn bad_entries_are_dropped() {
        let g = parse(
            r#"{"groups":[{"name":"X","apps":[
            {"name":"ok","id":"A.B+c-1_2"},
            {"name":"args","id":"A.B --override calc"},
            {"name":"dash","id":"--help"},
            {"name":"newline","id":"A.B\n"},
            {"name":"empty","id":""},
            {"name":"file","url":"file:///c:/x.exe"},
            {"name":"http","url":"http://a.b/"},
            {"name":"space","url":"https://a.b/ calc"},
            {"name":"user","url":"https://good.com@evil.com/"},
            {"name":"exe","direct":"https://x/y.exe"},
            {"name":"both","id":"A.B","url":"https://a.b/"},
            {"name":"fl","direct":"flstudio"},
            {"name":"site","url":"https://a.b/c-d/"}]}]}"#,
        )
        .unwrap();
        let names: Vec<_> = g[0].apps.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["ok", "fl", "site"]);
    }

    #[test]
    fn broken_lists_are_rejected() {
        for s in ["", "{oops", "{}", r#"{"groups":[]}"#, r#"{"groups":[{"name":"X","apps":[]}]}"#, "<html>"] {
            assert!(parse(s).is_none(), "{s}");
        }
    }
}
