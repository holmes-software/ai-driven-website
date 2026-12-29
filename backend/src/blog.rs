//! Blog posts: Markdown files in `data/blog/`, one post per file.
//!
//! A post is `data/blog/<slug>.md` with a small front-matter header:
//!
//! ```text
//! ---
//! title: My first post
//! date: 2026-12-16
//! summary: Optional one-line teaser for the post list.
//! draft: true            (optional; drafts are hidden)
//! ---
//! The post body, in Markdown.
//! ```
//!
//! Files whose names start with `_` (such as `_TEMPLATE.md`) are ignored. Posts are read
//! from disk on every request, so there's no index to rebuild: add a file, deploy, done.

use std::path::Path;

use anyhow::{anyhow, Context, Result};
use chrono::NaiveDate;
use rocket::serde::json::Json;
use rocket::{get, http::Status, State};
use serde::Serialize;

use crate::AppState;

#[derive(Debug, Clone, PartialEq)]
pub struct Post {
    pub slug: String,
    pub title: String,
    pub date: NaiveDate,
    pub summary: String,
    pub draft: bool,
    pub body: String,
}

#[derive(Debug, Serialize)]
pub struct PostSummary {
    pub slug: String,
    pub title: String,
    pub date: String,
    pub summary: String,
    /// Public view count; omitted when analytics isn't configured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub views: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct PostFull {
    pub slug: String,
    pub title: String,
    pub date: String,
    pub html: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub views: Option<u64>,
}

/// Slugs come from file names and URLs: lowercase letters, digits and dashes only,
/// which also rules out path traversal.
pub fn valid_slug(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

pub fn parse_post(slug: &str, text: &str) -> Result<Post> {
    let text = text.replace("\r\n", "\n");
    let rest = text
        .strip_prefix("---\n")
        .ok_or_else(|| anyhow!("missing front matter: the file must start with ---"))?;
    let (header, body) = rest
        .split_once("\n---")
        .ok_or_else(|| anyhow!("front matter is not closed with ---"))?;
    let body = body.split_once('\n').map(|(_, b)| b).unwrap_or("");

    let (mut title, mut date, mut summary, mut draft) = (None, None, None, false);
    for line in header.lines().filter(|l| !l.trim().is_empty()) {
        let (key, value) = line
            .split_once(':')
            .ok_or_else(|| anyhow!("front matter line has no `key: value`: {line}"))?;
        let value = value.trim();
        let value = match value.strip_prefix('"').and_then(|v| v.strip_suffix('"')) {
            Some(unquoted) => unquoted.to_string(),
            None => value.to_string(),
        };
        match key.trim() {
            "title" => title = Some(value),
            "date" => {
                date = Some(
                    NaiveDate::parse_from_str(&value, "%Y-%m-%d")
                        .with_context(|| format!("date must be YYYY-MM-DD, got {value:?}"))?,
                )
            }
            "summary" => summary = Some(value),
            "draft" => draft = value == "true",
            other => return Err(anyhow!("unknown front matter key {other:?}")),
        }
    }

    let body = body.trim().to_string();
    Ok(Post {
        slug: slug.to_string(),
        title: title
            .filter(|t| !t.is_empty())
            .ok_or_else(|| anyhow!("missing title"))?,
        date: date.ok_or_else(|| anyhow!("missing date"))?,
        summary: summary
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| first_paragraph(&body)),
        draft,
        body,
    })
}

/// Fallback teaser: the first paragraph of the body as plain-ish text, cut to ~200 chars.
fn first_paragraph(body: &str) -> String {
    let para = body
        .split("\n\n")
        .map(str::trim)
        .find(|p| !p.is_empty() && !p.starts_with('#') && !p.starts_with("!["))
        .unwrap_or("")
        .replace('\n', " ");
    let plain: String = para
        .chars()
        .filter(|c| !matches!(c, '*' | '_' | '`'))
        .collect();
    if plain.chars().count() <= 200 {
        plain
    } else {
        let cut: String = plain.chars().take(200).collect();
        format!("{}…", cut.trim_end())
    }
}

pub fn render_markdown(md: &str) -> String {
    use pulldown_cmark::{html, Options, Parser};
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_SMART_PUNCTUATION;
    let mut out = String::new();
    html::push_html(&mut out, Parser::new_ext(md, options));
    out
}

/// All published posts, newest first. A file that fails to parse is logged and skipped,
/// so one typo can't take the whole blog down.
pub async fn load_posts(dir: &Path) -> Vec<Post> {
    let mut posts = Vec::new();
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
        return posts;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        let Some(slug) = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_suffix(".md"))
        else {
            continue;
        };
        if slug.starts_with('_') {
            continue;
        }
        if !valid_slug(slug) {
            eprintln!(
                "[blog] skipping {path:?}: file names must be lowercase letters, digits and dashes"
            );
            continue;
        }
        match tokio::fs::read_to_string(&path)
            .await
            .map_err(anyhow::Error::from)
            .and_then(|text| parse_post(slug, &text))
        {
            Ok(post) if !post.draft => posts.push(post),
            Ok(_) => {}
            Err(e) => eprintln!("[blog] skipping {path:?}: {e:#}"),
        }
    }
    sort_newest_first(&mut posts);
    posts
}

fn sort_newest_first(posts: &mut [Post]) {
    posts.sort_by(|a, b| b.date.cmp(&a.date).then_with(|| a.title.cmp(&b.title)));
}

#[get("/blog")]
pub async fn list_posts(state: &State<AppState>) -> Json<Vec<PostSummary>> {
    let views = state.analytics.post_views().await;
    Json(
        load_posts(&state.blog_dir)
            .await
            .into_iter()
            .map(|p| PostSummary {
                views: views.as_ref().map(|v| v.get(&p.slug).copied().unwrap_or(0)),
                slug: p.slug,
                title: p.title,
                date: p.date.to_string(),
                summary: p.summary,
            })
            .collect(),
    )
}

#[get("/blog/<slug>")]
pub async fn get_post(slug: &str, state: &State<AppState>) -> Result<Json<PostFull>, Status> {
    if !valid_slug(slug) {
        return Err(Status::NotFound);
    }
    let text = tokio::fs::read_to_string(state.blog_dir.join(format!("{slug}.md")))
        .await
        .map_err(|_| Status::NotFound)?;
    let post = parse_post(slug, &text).map_err(|e| {
        eprintln!("[blog] {slug}: {e:#}");
        Status::NotFound
    })?;
    if post.draft {
        return Err(Status::NotFound);
    }
    let views = state
        .analytics
        .post_views()
        .await
        .map(|v| v.get(slug).copied().unwrap_or(0));
    Ok(Json(PostFull {
        views,
        html: render_markdown(&post.body),
        slug: post.slug,
        title: post.title,
        date: post.date.to_string(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const POST: &str = "---\ntitle: Hello \"world\"\nsummary: \"\"\ndate: 2026-12-16\n---\nFirst *para*.\n\nSecond.\n";

    #[test]
    fn parses_front_matter_and_body() {
        let p = parse_post("hello", POST).unwrap();
        assert_eq!(p.title, "Hello \"world\"");
        assert_eq!(p.date, NaiveDate::from_ymd_opt(2026, 12, 16).unwrap());
        assert_eq!(p.summary, "First para.");
        assert!(!p.draft);
        assert_eq!(p.body, "First *para*.\n\nSecond.");
    }

    #[test]
    fn handles_windows_line_endings_and_explicit_summary() {
        let text =
            "---\r\ntitle: T\r\ndate: 2026-01-02\r\nsummary: Teaser\r\ndraft: true\r\n---\r\nBody";
        let p = parse_post("t", text).unwrap();
        assert_eq!(p.summary, "Teaser");
        assert!(p.draft);
        assert_eq!(p.body, "Body");
    }

    #[test]
    fn rejects_bad_front_matter() {
        assert!(parse_post("x", "no front matter").is_err());
        assert!(parse_post("x", "---\ntitle: T\n---\nbody").is_err()); // no date
        assert!(parse_post("x", "---\ndate: 2026-01-01\n---\nbody").is_err()); // no title
        assert!(parse_post("x", "---\ntitle: T\ndate: 12/16/2026\n---\n").is_err());
        assert!(parse_post("x", "---\ntitle: T\ndate: 2026-01-01\ntitel: typo\n---\n").is_err());
    }

    #[test]
    fn validates_slugs() {
        assert!(valid_slug("my-first-post-2"));
        assert!(!valid_slug("../etc/passwd"));
        assert!(!valid_slug("My-Post"));
        assert!(!valid_slug(""));
    }

    #[test]
    fn every_real_post_is_valid_and_parses() {
        // A bad file name or header makes the site skip the post silently, so catch it here.
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/blog");
        for entry in std::fs::read_dir(&dir).expect("data/blog exists") {
            let path = entry.unwrap().path();
            let Some(slug) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".md"))
            else {
                continue;
            };
            if slug.starts_with('_') {
                continue;
            }
            assert!(
                valid_slug(slug),
                "{slug}.md: blog file names must be lowercase letters, digits and dashes"
            );
            let text = std::fs::read_to_string(&path).unwrap();
            parse_post(slug, &text).unwrap_or_else(|e| panic!("{slug}.md: {e:#}"));
        }
    }

    #[test]
    fn renders_markdown() {
        assert_eq!(render_markdown("Hi *there*"), "<p>Hi <em>there</em></p>\n");
    }

    #[tokio::test]
    async fn loads_newest_first_skipping_drafts_templates_and_broken_files() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, date: &str, extra: &str| {
            std::fs::write(
                dir.path().join(name),
                format!("---\ntitle: {name}\ndate: {date}\n{extra}---\nBody"),
            )
            .unwrap()
        };
        write("old.md", "2025-01-01", "");
        write("new.md", "2026-06-01", "");
        write("mid.md", "2025-09-01", "");
        write("wip.md", "2026-12-01", "draft: true\n");
        write("_TEMPLATE.md", "2026-12-31", "");
        write("Bad-Name.md", "2026-12-31", "");
        std::fs::write(dir.path().join("broken.md"), "oops").unwrap();
        std::fs::write(dir.path().join("notes.txt"), "ignored").unwrap();

        let slugs: Vec<_> = load_posts(dir.path())
            .await
            .into_iter()
            .map(|p| p.slug)
            .collect();
        assert_eq!(slugs, ["new", "mid", "old"]);
    }
}
