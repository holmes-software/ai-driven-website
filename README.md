# AI-Driven Website

## Live demo

This website is hosted here:

https://holmes-software.com

## About project

A personal-resume website where the visual style is generated on demand by an LLM. The page content (about, experience, projects) is served from a small Rust/Rocket backend, and the styles are produced by an LLM hosted on Microsoft Foundry from a theme prompt. The model picks a small set of design tokens (colors, fonts, shapes, effects) as JSON, which the backend validates and renders into a full stylesheet from a template, so a restyle takes about a second instead of generating a whole stylesheet token by token. A "Download Resume" button generates a PDF on the fly from the same data using Typst.

This repo is a replacement of my [personal website](https://github.com/holmes-software/personal-website).

## Project layout

```
backend/                  Rust + Rocket API
  src/main.rs             Rocket launch + route mounting + AppState
  src/profile.rs          GET /api/profile handler
  src/styles.rs           POST /api/styles handler + theme validation
  src/llm.rs              Microsoft Foundry chat-completions client
  src/theme.rs            Theme-token validation + rendering to CSS
  src/blog.rs             GET /api/blog and /api/blog/<slug> (Markdown posts)
  src/hosts.rs            Serves the blog from its own subdomain (BLOG_HOST)
  src/analytics.rs        Page-view tracking, public post view counts, private stats
  src/tables.rs           Minimal Azure Table Storage REST client
  src/cache.rs            StyleCache trait + Redis and disk implementations
  src/resume.rs           GET /api/resume.pdf (Typst -> PDF)
  src/cors.rs             CORS fairing
  data/profile.json       Static profile data served at GET /api/profile
  data/images/            Profile pic & project images (served via Rocket FileServer)
  data/blog/              Blog posts, one Markdown file each (see _TEMPLATE.md)
  templates/resume.typ    Typst template used by GET /api/resume.pdf
  templates/theme.css     Stylesheet template driven by the theme tokens
  cache/                  Disk-backed cache (debug builds only): <datetime>-<theme>-styles.css
frontend/                 Vite + TypeScript (no framework)
  index.html              Home page
  blog/index.html         Blog: intro, post list, and single-post view (?post=<slug>)
  src/main.ts             Home page: fetch data, render content, download PDF
  src/blog.ts             Blog page: list posts newest first, render a post
  src/theme.ts            Restyle/Reset controls shared by all pages; remembers the theme
  src/track.ts            Sends one page-view beacon per page load
  src/util.ts             Shared helpers (e.g. theme normalization)
  src/util.test.ts        Vitest unit tests for util.ts
```

## API

| Method | Path | Description |
| --- | --- | --- |
| GET | `/api/profile` | Returns the JSON in `backend/data/profile.json`. |
| GET | `/api/images/<path>` | Serves files from `backend/data/images/` via Rocket's `FileServer`. |
| GET | `/api/resume.pdf` | Renders the resume PDF via Typst from `profile.json`: about, experience, projects, and `education` (resume only; the website does not show it). |
| GET | `/api/blog` | Published posts, newest first: `[{ slug, title, date, summary, views? }]`. |
| GET | `/api/blog/<slug>` | One post: `{ slug, title, date, html, views? }`. |
| POST | `/api/track` | Body `{ "page": "home" \| "blog" \| "blog/<slug>", "referrer": string \| null }`. Records one page view (204). |
| GET | `/api/stats?days=30` | Private analytics summary. Needs `STATS_KEY` as `?key=` or `Authorization: Bearer`. |
| POST | `/api/styles` | Body `{ "theme": string }`. Returns `{ "css": string, "theme": string, "source": "cache"\|"llm" }`. Themes not yet cached cost an LLM call and are limited (see below); over a limit it returns 429 with a message for the visitor. |

### Theme slug

`theme` is validated server-side as `^[a-z0-9]{1,10}$` (lowercase alphanumeric, single token, max 10 chars). The frontend mirrors this normalization. Rationale:

- **Prompt-injection surface.** The slug is interpolated into the LLM prompt; restricting the alphabet defangs it as an instruction-injection vector.
- **Cache-key safety.** The slug becomes part of disk filenames and Redis keys; the alphabet keeps it filesystem- and Redis-safe and forecloses path traversal.
- **Cache-cardinality cap.** Per-theme caching invites enumeration; the length cap bounds growth.

The LLM never writes CSS directly: it returns JSON tokens, and `src/theme.rs` accepts only hex colors, allowlisted keywords and clamped numbers, falling back to a default for any invalid field. Text and accent colors that fail WCAG contrast are swapped for black or white. So model output can't `@import`, `url(...)` or otherwise inject CSS.

### Caching

Two backends, selected at startup:

- **Azure Cache for Redis** when `REDIS_URL` is set, e.g. `rediss://:<access-key>@<name>.redis.cache.windows.net:6380`. Keys are `styles:<CACHE_VERSION>:<theme>` with a TTL of 24 hours. Locally, the `CACHE_VERSION` is "dev", but deployed it is the commit hash, so that the cache is invalidated every push. This is necessary if I change HTML structure, which would mess up caches CSS styles. **Required in release builds** — the backend panics on startup if `REDIS_URL` is unset or unreachable.
- **Disk** — debug builds only. Files at `backend/cache/<datetime>-<theme>-styles.css`; on lookup, the most recent non-stale file matching the requested theme wins. Used as a fallback in debug builds when `REDIS_URL` is unset or unreachable.

Only successful LLM responses are cached; built-in fallbacks are not (so a transient outage doesn't poison the cache).

### LLM provider

The styles endpoint calls **Microsoft Foundry** via its OpenAI-compatible chat-completions API. It uses a non-reasoning model (`gpt-4.1-mini` by default; the name must match a deployment in your Foundry project) with a 10 s timeout, since the reply is only a few hundred tokens of JSON. If the call fails (or no credentials are set), the endpoint returns a built-in default stylesheet so the site still works locally.

- `AZURE_FOUNDRY_URL` — full request URL for your Foundry deployment's chat-completions endpoint.
- `AZURE_FOUNDRY_API_KEY` — API key for the deployment.
- `AZURE_FOUNDRY_MODEL` — optional; overrides the model name sent in the request.

## Writing a blog post

Add `backend/data/blog/<slug>.md` (lowercase letters, digits and dashes), starting from `backend/data/blog/_TEMPLATE.md`:

```markdown
---
title: My post
date: 2026-12-16
summary: Optional teaser for the post list (defaults to the first paragraph).
draft: true      # optional; remove to publish
---
Post body in Markdown.
```

Commit it to `main` (the GitHub web editor works fine) and the deploy publishes it. Images go in `backend/data/images/blog/` and are linked as `/api/images/blog/<file>`. A post with a broken header is skipped and logged rather than breaking the blog.

### Blog subdomain

In production the blog lives at `https://blog.holmes-software.com`, served by the same container. Set `BLOG_HOST=blog.holmes-software.com` and the backend:

- serves the blog page at `/` for requests to that host (`/?post=<slug>` for a post);
- permanently redirects `/blog/...` on any other host to it, keeping the query string.

Without `BLOG_HOST` (local dev, `just run-docker`) the blog is simply at `/blog/`. The domain also needs a DNS CNAME to the Container App, an `asuid.blog` TXT record, and a managed certificate on the app.

The chosen theme carries between the main site and the blog via an `ai-theme` cookie on the parent domain (localStorage is per subdomain, so it can't).

## Analytics

Each page (home, the blog list, and every post) sends one beacon to `POST /api/track` after it loads. The backend drops bots and requests over 30 per IP per minute, then writes one row to Azure Table Storage (table `pageviews`, partitioned by UTC date) with the page, country, referring site (host only, or `direct`), and `mobile`/`desktop`. IP addresses and user agents are not stored.

Per-post totals are kept in a second table (`pageviewsposts`) and shown publicly on the blog. They're cached in Redis (`postviews:*` hash, 24h TTL) and incremented in place while cached.

Country comes from the free [DB-IP Country Lite](https://db-ip.com/db/lite.php) database (CC BY 4.0), downloaded when the Docker image is built.

| Env var | Purpose |
| --- | --- |
| `ANALYTICS_STORAGE_CONNECTION_STRING` | Storage account connection string. Unset: views are only logged. |
| `ANALYTICS_TABLE` | Table name (default `pageviews`; post totals use `<name>posts`). |
| `STATS_KEY` | Secret (at least 16 characters) for `GET /api/stats`. Unset: stats are disabled. |
| `GEOIP_DB` | Path to the `.mmdb` file (default `geo/country.mmdb`). |

To see the numbers: `curl -H "Authorization: Bearer $STATS_KEY" https://holmes-software.com/api/stats?days=30`

### New-theme limits

Each theme that isn't cached yet costs one LLM call (roughly $0.001 with gpt-4.1-mini). Cached themes are never limited. Periods are calendar periods in UTC.

| Limit | Applies to |
| --- | --- |
| 100 per minute | whole site |
| 100,000 per month | whole site |
| 1,000 per day | each visitor |
| 10,000 per month | each visitor |

A visitor is an IP address (IPv6 by /64). Counters live in Redis (`llmlimit:*`) so they survive deploys; visitors appear there only as a hash of their address, kept up to 32 days. Without Redis the same limits are counted in memory. Limits and messages are in `backend/src/limits.rs`.

## Security

- Every response carries a strict Content-Security-Policy (scripts, styles, fonts and API calls only from this site; images also from any HTTPS host), plus `nosniff`, `X-Frame-Options: DENY`, HSTS, and a Referrer-Policy (`src/security.rs`). Keep scripts in files (e.g. `frontend/public/restore-theme.js`): inline `<script>` is blocked.
- Secrets (`AZURE_FOUNDRY_API_KEY`, `REDIS_URL`, `ANALYTICS_STORAGE_CONNECTION_STRING`, `STATS_KEY`) live only in Container App secrets, never in the repo.
- LLM errors are logged, not returned to the client.

## Running locally

This repo uses [`just`](https://github.com/casey/just) as the task runner.

| Command | Description |
| --- | --- |
| `just run` | Runs backend + frontend dev servers in parallel; Ctrl-C kills both. |
| `just kill` | Force-kills any leaked backend/Vite dev servers from a previous `just run`. |
| `just run-docker` | Runs backend + frontend dev servers in a docker container in release mode; Must run `just build-docker` first. |
| `just test` | Runs backend tests (`cargo test`) then frontend tests (`vitest run`). |
| `just build` | `cargo build` + `cargo build --release` + `npm run build`, for testing compilation. |
| `just build-docker` | `docker build` of the production image (frontend bundled into backend); Necessary to run `just run-docker`. |
| `just fmt` | `cargo fmt` + `prettier --write`. |
| `just fmt-check` | `cargo fmt -- --check` + `prettier --check`. |

Backend listens on `:8000`, Vite on `:5173` (proxies `/api` → backend). Open http://localhost:5173.
