//! The public-apis catalog: the curated list from github.com/public-apis/public-apis parsed
//! into searchable records, cached on disk, and served to the API catalog view and to agents
//! through the hub's `search_public_apis` tool. The cache is the only copy Studio keeps; a
//! refresh replaces it whole, so a malformed fetch never leaves half a catalog behind.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

pub const SOURCE_URL: &str =
    "https://raw.githubusercontent.com/public-apis/public-apis/master/README.md";
pub const SOURCE_REPO: &str = "https://github.com/public-apis/public-apis";
/// The upstream README is about 400 KB. Anything past this is not the list we expect.
const MAX_FETCH_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    pub description: String,
    pub auth: String,
    pub https: bool,
    pub cors: String,
    pub link: String,
    pub category: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Catalog {
    pub source_url: String,
    pub source_repo: String,
    pub fetched_at: i64,
    pub entries: Vec<Entry>,
}

pub fn cache_path() -> PathBuf {
    crate::store::studio_dir().join("public-apis.json")
}

/// Split a table row on unescaped pipes. Public-apis escapes a literal pipe as `\|`.
fn cells(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cell = String::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some(next) = chars.next() {
                    cell.push(next);
                }
            }
            '|' => {
                out.push(cell.trim().to_string());
                cell = String::new();
            }
            _ => cell.push(c),
        }
    }
    out.push(cell.trim().to_string());
    out
}

/// The first markdown link in a cell: `[name](url)`.
fn link_of(cell: &str) -> Option<(String, String)> {
    let open = cell.find('[')?;
    let close = cell[open..].find(']')? + open;
    let rest = &cell[close + 1..];
    let url_open = rest.find('(')?;
    let url_close = rest[url_open..].find(')')? + url_open;
    let name = cell[open + 1..close].trim().to_string();
    let url = rest[url_open + 1..url_close].trim().to_string();
    if name.is_empty() || !(url.starts_with("http://") || url.starts_with("https://")) {
        return None;
    }
    Some((name, url))
}

fn yes(cell: &str) -> bool {
    cell.trim().eq_ignore_ascii_case("yes")
}

/// Parse the README into entries. Category comes from the nearest `### ` heading; header and
/// separator rows are skipped; a row without a link is not an API we can open, so it is skipped.
pub fn parse(markdown: &str) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut category = String::new();
    for line in markdown.lines() {
        let t = line.trim();
        if let Some(heading) = t.strip_prefix("### ") {
            category = heading.trim().to_string();
            continue;
        }
        if !t.starts_with('|') {
            continue;
        }
        let cols = cells(t);
        // A row is `| name | description | auth | https | cors |`, sometimes without the
        // leading pipe in the header. cells() keeps the empty edge pieces.
        let cols: Vec<&String> = cols.iter().filter(|c| !c.is_empty()).collect();
        if cols.len() < 5 {
            continue;
        }
        let name_cell = cols[0];
        if name_cell.eq_ignore_ascii_case("api") || name_cell.chars().all(|c| c == '-' || c == ':')
        {
            continue;
        }
        let Some((name, link)) = link_of(name_cell) else {
            continue;
        };
        let cors = cols[4].trim().to_string();
        out.push(Entry {
            name,
            description: cols[1].trim().to_string(),
            auth: cols[2].trim().to_string(),
            https: yes(cols[3]),
            cors: if cors.is_empty() {
                "Unknown".into()
            } else {
                cors
            },
            link,
            category: category.clone(),
        });
    }
    out
}

fn fetch(now: i64) -> Result<Catalog> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .user_agent(concat!("agentos-studio/", env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    let req = ureq::http::Request::builder()
        .method("GET")
        .uri(SOURCE_URL)
        .body(())?;
    let res = agent.run(req).context("fetching the public-apis list")?;
    let text = res
        .into_body()
        .read_to_string()
        .context("reading the public-apis list")?;
    if text.len() as u64 > MAX_FETCH_BYTES {
        bail!("the public-apis list is larger than {MAX_FETCH_BYTES} bytes");
    }
    let entries = parse(&text);
    if entries.is_empty() {
        bail!("the public-apis list had no API table rows; the upstream format may have changed");
    }
    let catalog = Catalog {
        source_url: SOURCE_URL.into(),
        source_repo: SOURCE_REPO.into(),
        fetched_at: now,
        entries,
    };
    save(&catalog)?;
    Ok(catalog)
}

pub fn save(catalog: &Catalog) -> Result<()> {
    save_at(&cache_path(), catalog)
}

fn save_at(path: &Path, catalog: &Catalog) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let tmp = path.with_extension("json.tmp");
    let text = serde_json::to_vec(catalog)?;
    std::fs::write(&tmp, text).with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
    Ok(())
}

pub fn load() -> Result<Option<Catalog>> {
    load_at(&cache_path())
}

fn load_at(path: &Path) -> Result<Option<Catalog>> {
    if !path.exists() {
        return Ok(None);
    }
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let catalog: Catalog =
        serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    Ok(Some(catalog))
}

/// The catalog, refreshed from upstream when asked or when no copy is cached yet.
pub fn get(refresh: bool, now: i64) -> Result<Catalog> {
    if refresh {
        return fetch(now);
    }
    match load()? {
        Some(catalog) => Ok(catalog),
        None => fetch(now),
    }
}

/// Search the cached catalog. Agents get this through the hub, so it never reaches the network.
pub fn search(query: &str, category: Option<&str>, limit: usize) -> Result<Vec<Entry>> {
    search_at(&cache_path(), query, category, limit)
}

fn search_at(path: &Path, query: &str, category: Option<&str>, limit: usize) -> Result<Vec<Entry>> {
    let Some(catalog) = load_at(path)? else {
        bail!(
            "the public-apis catalog has not been fetched yet; open Code > Public APIs in Studio and press Refresh from GitHub, or call public_apis_catalog first"
        );
    };
    let q = query.trim().to_lowercase();
    let cat = category.unwrap_or("").trim().to_lowercase();
    Ok(catalog
        .entries
        .into_iter()
        .filter(|e| {
            (cat.is_empty() || e.category.to_lowercase() == cat)
                && (q.is_empty()
                    || e.name.to_lowercase().contains(&q)
                    || e.description.to_lowercase().contains(&q)
                    || e.category.to_lowercase().contains(&q))
        })
        .take(limit.clamp(1, 50))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"# Public APIs

Intro text.

### Animals
| API | Description | Auth | HTTPS | CORS |
|:---|:---|:---|:---|:---|
| [Axolotl](https://theaxolotlapi.netlify.app/) | Collection of axolotl pictures | No | Yes | No |
| [Cat Facts](https://catfact.ninja/) | Daily cat facts | apiKey | No | Unknown |
| not a row | skipped | | | |

### Art & Design
| API | Description | Auth | HTTPS | CORS |
|:---|:---|:---|:---|:---|
| [Artify](https://artify.example/) | Artwork from museums | OAuth | Yes | Yes |

### No Table Here
- [A bullet link](https://example.com/)
"#;

    #[test]
    fn parses_categories_rows_and_skips_noise() {
        let rows = parse(SAMPLE);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].name, "Axolotl");
        assert_eq!(rows[0].category, "Animals");
        assert!(rows[0].https);
        assert_eq!(rows[0].auth, "No");
        assert_eq!(rows[1].cors, "Unknown");
        assert!(!rows[1].https);
        assert_eq!(rows[2].name, "Artify");
        assert_eq!(rows[2].category, "Art & Design");
        assert_eq!(rows[2].link, "https://artify.example/");
    }

    #[test]
    fn an_empty_or_reformatted_list_parses_to_nothing() {
        assert!(parse("# Public APIs\n\nNo tables.").is_empty());
        assert!(
            parse("| API | Description | Auth | HTTPS | CORS |\n|:---|:---|:---|:---|:---|")
                .is_empty()
        );
    }

    #[test]
    fn escaped_pipes_stay_inside_a_description() {
        let rows = parse("### Test\n| [One](https://one.example/) | a \\| b | No | Yes | Yes |\n");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].description, "a | b");
    }

    #[test]
    fn rows_without_a_web_link_are_skipped() {
        let rows = parse("### Test\n| Plain Name | no link | No | Yes | Yes |\n");
        assert!(rows.is_empty());
    }

    #[test]
    fn cache_round_trips_through_the_configured_dir() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("public-apis.json");
        let catalog = Catalog {
            source_url: SOURCE_URL.into(),
            source_repo: SOURCE_REPO.into(),
            fetched_at: 1_800_000_000,
            entries: parse(SAMPLE),
        };
        save_at(&path, &catalog).unwrap();
        let loaded = load_at(&path).unwrap().unwrap();
        assert_eq!(loaded.entries.len(), 3);
        assert_eq!(loaded.fetched_at, 1_800_000_000);
    }

    #[test]
    fn search_matches_name_description_and_category() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("public-apis.json");
        let catalog = Catalog {
            source_url: SOURCE_URL.into(),
            source_repo: SOURCE_REPO.into(),
            fetched_at: 1_800_000_000,
            entries: parse(SAMPLE),
        };
        save_at(&path, &catalog).unwrap();
        assert_eq!(search_at(&path, "axolotl", None, 10).unwrap().len(), 1);
        assert_eq!(
            search_at(&path, "daily", None, 10).unwrap()[0].name,
            "Cat Facts"
        );
        assert_eq!(
            search_at(&path, "", Some("art & design"), 10)
                .unwrap()
                .len(),
            1
        );
        assert!(search_at(&path, "nothing-matches-this", None, 10)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn search_before_the_first_fetch_says_how_to_fetch() {
        let d = tempfile::tempdir().unwrap();
        let err = search_at(&d.path().join("missing.json"), "cat", None, 10).unwrap_err();
        assert!(err.to_string().contains("has not been fetched"));
    }
}
