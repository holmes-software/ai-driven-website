//! First-party page-view analytics.
//!
//! Each page sends `POST /api/track` after it loads. The server records one row per view in
//! Azure Table Storage with: the page, the visitor's country, the referring site's hostname,
//! and mobile/desktop. No IP address, cookie or visitor ID is stored; the IP is used only
//! to look up the country, in memory, from a bundled DB-IP country database.
//!
//! `GET /api/stats` (with the `STATS_KEY` secret) summarizes the rows.
//!
//! Blog posts also show their view count publicly. Counting raw rows on every page load
//! would get slower as rows pile up, so each post view also increments a running total in
//! a second table (`<table>posts`, one row per post). Those totals are cached in Redis
//! (`REDIS_URL`) for 24 hours as one hash; each new view also bumps the cached count, so
//! the cache stays current without re-reading the table. Without Redis, they're read from
//! the table on each request.
//!
//! Configuration (all optional; without a connection string, views are only logged):
//! - `ANALYTICS_STORAGE_CONNECTION_STRING`: Azure Storage connection string
//! - `ANALYTICS_TABLE`: table name, default `pageviews`
//! - `GEOIP_DB`: path to a country `.mmdb`, default `geo/country.mmdb`
//! - `STATS_KEY`: secret required by `/api/stats`

use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use chrono::{NaiveDate, Utc};
use rocket::http::Status;
use rocket::request::{FromRequest, Outcome};
use rocket::serde::json::Json;
use rocket::{get, post, Request, State};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::tables::TableClient;
use crate::AppState;

/// Views accepted per IP address per minute; more are dropped.
const RATE_LIMIT_PER_MINUTE: u32 = 30;
const MAX_STATS_DAYS: i64 = 366;
/// How long the cached per-post counts live in Redis before being re-read from the table.
const POST_VIEWS_TTL_SECONDS: i64 = 24 * 60 * 60;
const COUNTER_PARTITION: &str = "post";
/// Marks a loaded cache even when no post has views yet (an empty hash can't exist).
const LOADED_FIELD: &str = "__loaded";

/// Adds to a cached count only while the cache exists. Doing the check inside Redis keeps
/// an expired cache from being recreated with just this one post and no expiry.
const INCREMENT_IF_CACHED: &str = r#"
if redis.call('EXISTS', KEYS[1]) == 1 then
  return redis.call('HINCRBY', KEYS[1], ARGV[1], 1)
end
return nil
"#;

pub struct Analytics {
    table: Option<TableClient>,
    /// Running per-post totals, shown publicly on the blog.
    counters: Option<TableClient>,
    /// Redis cache of the per-post totals.
    redis: Option<redis::aio::ConnectionManager>,
    geo: Option<maxminddb::Reader<Vec<u8>>>,
    stats_key: Option<String>,
    limiter: crate::ratelimit::RateLimiter,
    blog_dir: PathBuf,
}

impl Analytics {
    pub async fn from_env(blog_dir: PathBuf) -> Analytics {
        let table = match std::env::var("ANALYTICS_STORAGE_CONNECTION_STRING") {
            Ok(conn) if !conn.trim().is_empty() => {
                let name = std::env::var("ANALYTICS_TABLE").unwrap_or_else(|_| "pageviews".into());
                match TableClient::from_connection_string(&conn, &name) {
                    Ok(client) => {
                        if let Err(e) = client.ensure_table().await {
                            eprintln!("[analytics] could not create table {name}: {e:#}");
                        }
                        println!("[analytics] recording page views to table {name}");
                        Some(client)
                    }
                    Err(e) => {
                        eprintln!("[analytics] bad storage connection string: {e:#}");
                        None
                    }
                }
            }
            _ => {
                println!("[analytics] no storage configured; page views are only logged");
                None
            }
        };
        let geo_path = std::env::var("GEOIP_DB").unwrap_or_else(|_| "geo/country.mmdb".into());
        let geo = match maxminddb::Reader::open_readfile(&geo_path) {
            Ok(reader) => Some(reader),
            Err(e) => {
                eprintln!("[analytics] no country database at {geo_path} ({e}); countries will be unknown");
                None
            }
        };
        let counters = match &table {
            Some(t) => {
                let name = format!(
                    "{}posts",
                    std::env::var("ANALYTICS_TABLE").unwrap_or_else(|_| "pageviews".into())
                );
                let c = t.with_table(&name);
                if let Err(e) = c.ensure_table().await {
                    eprintln!("[analytics] could not create table {name}: {e:#}");
                }
                Some(c)
            }
            None => None,
        };
        let redis = match (&counters, std::env::var("REDIS_URL")) {
            (Some(_), Ok(url)) => match redis::Client::open(url) {
                Ok(client) => match redis::aio::ConnectionManager::new(client).await {
                    Ok(conn) => Some(conn),
                    Err(e) => {
                        eprintln!("[analytics] Redis unavailable; post views read uncached: {e}");
                        None
                    }
                },
                Err(e) => {
                    eprintln!("[analytics] invalid REDIS_URL: {e}");
                    None
                }
            },
            _ => None,
        };
        Analytics {
            table,
            counters,
            redis,
            geo,
            stats_key: std::env::var("STATS_KEY").ok().filter(|k| k.len() >= 16),
            limiter: crate::ratelimit::RateLimiter::new(
                RATE_LIMIT_PER_MINUTE,
                Duration::from_secs(60),
            ),
            blog_dir,
        }
    }

    fn country(&self, ip: Option<IpAddr>) -> String {
        let (Some(geo), Some(ip)) = (&self.geo, ip) else {
            return "unknown".into();
        };
        country_code(geo, ip).unwrap_or_else(|| "unknown".into())
    }

    /// True if this IP may record another view this minute.
    fn allow(&self, ip: Option<IpAddr>) -> bool {
        self.limiter.allow(ip)
    }

    /// Adds one to a post's public view count. Concurrent views are handled with ETags:
    /// a write only succeeds if nobody else wrote since we read, otherwise we retry.
    async fn increment_post(&self, slug: &str) -> anyhow::Result<()> {
        let Some(counters) = &self.counters else {
            return Ok(());
        };
        for _ in 0..8 {
            let done = match counters.get(COUNTER_PARTITION, slug).await? {
                None => {
                    let mut e = Map::new();
                    e.insert("PartitionKey".into(), json!(COUNTER_PARTITION));
                    e.insert("RowKey".into(), json!(slug));
                    e.insert("Views".into(), json!(1));
                    counters.insert_new(&e).await?
                }
                Some((mut e, etag)) => {
                    let views = e.get("Views").and_then(Value::as_u64).unwrap_or(0) + 1;
                    e.insert("Views".into(), json!(views));
                    counters
                        .replace_if_match(COUNTER_PARTITION, slug, &e, &etag)
                        .await?
                }
            };
            if done {
                // Show the new count right away instead of after the cache expires.
                if let (Some(redis), Some(key)) = (&self.redis, self.cache_key()) {
                    let result: redis::RedisResult<Option<i64>> = redis::cmd("EVAL")
                        .arg(INCREMENT_IF_CACHED)
                        .arg(1)
                        .arg(key)
                        .arg(slug)
                        .query_async(&mut redis.clone())
                        .await;
                    if let Err(e) = result {
                        eprintln!("[analytics] could not update cached count for {slug}: {e}");
                    }
                }
                return Ok(());
            }
        }
        Err(anyhow::anyhow!(
            "gave up incrementing {slug} after repeated conflicts"
        ))
    }

    /// The Redis key for the cached per-post totals.
    fn cache_key(&self) -> Option<String> {
        self.counters
            .as_ref()
            .map(|c| format!("postviews:{}", c.table_name()))
    }

    /// Public view count per post slug, or None when analytics isn't configured.
    /// Served from Redis when cached; otherwise read from the table and cached for 24 hours.
    pub async fn post_views(&self) -> Option<HashMap<String, u64>> {
        let counters = self.counters.as_ref()?;
        let key = self.cache_key()?;

        if let Some(redis) = &self.redis {
            let cached: redis::RedisResult<HashMap<String, u64>> = redis::cmd("HGETALL")
                .arg(&key)
                .query_async(&mut redis.clone())
                .await;
            match cached {
                Ok(mut map) => {
                    if map.remove(LOADED_FIELD).is_some() {
                        return Some(map);
                    }
                    // Not cached yet, or expired.
                }
                Err(e) => eprintln!("[analytics] Redis read failed; using the table: {e}"),
            }
        }

        let rows = match counters
            .query(&format!("PartitionKey eq '{COUNTER_PARTITION}'"))
            .await
        {
            Ok(rows) => rows,
            Err(e) => {
                eprintln!("[analytics] could not read post view counts: {e:#}");
                return None;
            }
        };
        let map: HashMap<String, u64> = rows
            .iter()
            .filter_map(|r| {
                Some((
                    r.get("RowKey")?.as_str()?.to_string(),
                    r.get("Views")?.as_u64()?,
                ))
            })
            .collect();

        if let Some(redis) = &self.redis {
            // Replace the whole hash atomically, then start its 24-hour clock.
            let mut fields: Vec<(String, u64)> = map.iter().map(|(k, v)| (k.clone(), *v)).collect();
            fields.push((LOADED_FIELD.to_string(), 1));
            let stored: redis::RedisResult<()> = redis::pipe()
                .atomic()
                .del(&key)
                .hset_multiple(&key, &fields)
                .expire(&key, POST_VIEWS_TTL_SECONDS)
                .query_async(&mut redis.clone())
                .await;
            if let Err(e) = stored {
                eprintln!("[analytics] could not cache post view counts: {e}");
            }
        }
        Some(map)
    }

    /// Accepts `home`, `blog`, and `blog/<slug>` for a post that exists.
    fn valid_page(&self, page: &str) -> bool {
        match page {
            "home" | "blog" => true,
            _ => page.strip_prefix("blog/").is_some_and(|slug| {
                crate::blog::valid_slug(slug) && self.blog_dir.join(format!("{slug}.md")).is_file()
            }),
        }
    }
}

/// What the request reveals about the visitor; never stored as-is.
pub struct Visitor {
    ip: Option<IpAddr>,
    user_agent: String,
}

#[rocket::async_trait]
impl<'r> FromRequest<'r> for Visitor {
    type Error = ();

    async fn from_request(req: &'r Request<'_>) -> Outcome<Self, ()> {
        Outcome::Success(Visitor {
            ip: client_ip(
                req.headers().get_one("X-Forwarded-For"),
                req.remote().map(|a| a.ip()),
            ),
            user_agent: req
                .headers()
                .get_one("User-Agent")
                .unwrap_or("")
                .to_string(),
        })
    }
}

/// The visitor's IP. Behind Azure's ingress the socket address is the proxy, and the
/// client is the last X-Forwarded-For entry (the one the proxy itself appended; earlier
/// entries are whatever the client claimed).
pub fn client_ip(forwarded_for: Option<&str>, remote: Option<IpAddr>) -> Option<IpAddr> {
    forwarded_for
        .and_then(|h| h.rsplit(',').next())
        .and_then(|ip| ip.trim().parse().ok())
        .or(remote)
}

/// "mobile" or "desktop" from a User-Agent; tablets count as mobile.
pub fn device(user_agent: &str) -> &'static str {
    let ua = user_agent.to_ascii_lowercase();
    if ["mobi", "android", "iphone", "ipad", "ipod"]
        .iter()
        .any(|m| ua.contains(m))
    {
        "mobile"
    } else {
        "desktop"
    }
}

/// Crawlers and headless browsers that run JavaScript; their views aren't counted.
pub fn is_bot(user_agent: &str) -> bool {
    let ua = user_agent.to_ascii_lowercase();
    ua.is_empty()
        || [
            "bot",
            "crawl",
            "spider",
            "slurp",
            "headless",
            "lighthouse",
            "preview",
        ]
        .iter()
        .any(|m| ua.contains(m))
}

/// The referring site's hostname, or "direct" when there is none.
pub fn referrer_host(referrer: Option<&str>) -> String {
    referrer
        .and_then(|r| reqwest::Url::parse(r.trim()).ok())
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase()))
        .filter(|h| h.len() <= 253)
        .unwrap_or_else(|| "direct".into())
}

#[derive(Debug, Deserialize)]
pub struct TrackRequest {
    page: String,
    #[serde(default)]
    referrer: Option<String>,
}

fn row_key() -> String {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    // Microsecond timestamp keeps rows in time order; the counter and a per-process salt
    // keep keys unique across requests and replicas.
    let salt = std::process::id();
    format!("{:016}-{salt:08x}-{n:08x}", Utc::now().timestamp_micros())
}

#[post("/track", data = "<req>")]
pub async fn track(req: Json<TrackRequest>, visitor: Visitor, state: &State<AppState>) -> Status {
    let a = &state.analytics;
    let page = req.page.trim();
    if !a.valid_page(page) {
        return Status::BadRequest;
    }
    if is_bot(&visitor.user_agent) || !a.allow(visitor.ip) {
        return Status::NoContent;
    }

    let now = Utc::now();
    let mut entity = Map::new();
    entity.insert(
        "PartitionKey".into(),
        json!(now.format("%Y-%m-%d").to_string()),
    );
    entity.insert("RowKey".into(), json!(row_key()));
    entity.insert("Page".into(), json!(page));
    entity.insert("Country".into(), json!(a.country(visitor.ip)));
    entity.insert(
        "Referrer".into(),
        json!(referrer_host(req.referrer.as_deref())),
    );
    entity.insert("Device".into(), json!(device(&visitor.user_agent)));

    match a.table.clone() {
        // Don't make the visitor wait on storage.
        Some(table) => {
            tokio::spawn(async move {
                if let Err(e) = table.insert(&entity).await {
                    eprintln!("[analytics] failed to record view: {e:#}");
                }
            });
        }
        None => println!("[analytics] view: {}", Value::Object(entity)),
    }
    if let Some(slug) = page.strip_prefix("blog/") {
        if let Err(e) = a.increment_post(slug).await {
            eprintln!("[analytics] failed to count view of {slug}: {e:#}");
        }
    }
    Status::NoContent
}

/// The `key` query parameter or an `Authorization: Bearer` header.
pub struct StatsKey(Option<String>);

#[rocket::async_trait]
impl<'r> FromRequest<'r> for StatsKey {
    type Error = ();

    async fn from_request(req: &'r Request<'_>) -> Outcome<Self, ()> {
        let header = req
            .headers()
            .get_one("Authorization")
            .and_then(|h| h.strip_prefix("Bearer "))
            .map(str::to_string);
        let query = req.query_value::<String>("key").and_then(Result::ok);
        Outcome::Success(StatsKey(header.or(query)))
    }
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

/// Totals for the last `days` days (default 30, UTC), overall and per page.
#[get("/stats?<days>")]
pub async fn stats(
    days: Option<i64>,
    key: StatsKey,
    state: &State<AppState>,
) -> Result<Json<Value>, (Status, String)> {
    let a = &state.analytics;
    match (&a.stats_key, &key.0) {
        (Some(expected), Some(given)) if constant_time_eq(expected, given) => {}
        (None, _) => return Err((Status::NotFound, "stats are not enabled".into())),
        _ => return Err((Status::Unauthorized, "missing or wrong stats key".into())),
    }
    let table = a.table.as_ref().ok_or((
        Status::ServiceUnavailable,
        "analytics storage not configured".into(),
    ))?;
    let days = days.unwrap_or(30).clamp(1, MAX_STATS_DAYS);
    let since = (Utc::now() - chrono::Duration::days(days - 1)).date_naive();
    let rows = table
        .query(&format!("PartitionKey ge '{}'", since.format("%Y-%m-%d")))
        .await
        .map_err(|e| (Status::BadGateway, format!("{e:#}")))?;
    Ok(Json(summarize(&rows, since, days)))
}

/// Builds the stats document from raw view rows.
pub fn summarize(rows: &[Map<String, Value>], since: NaiveDate, days: i64) -> Value {
    let field = |r: &Map<String, Value>, k: &str| {
        r.get(k)
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string()
    };

    #[derive(Default)]
    struct Tally {
        views: u64,
        countries: HashMap<String, u64>,
        referrers: HashMap<String, u64>,
        devices: HashMap<String, u64>,
    }
    impl Tally {
        fn add(&mut self, country: &str, referrer: &str, device: &str) {
            self.views += 1;
            *self.countries.entry(country.into()).or_default() += 1;
            *self.referrers.entry(referrer.into()).or_default() += 1;
            *self.devices.entry(device.into()).or_default() += 1;
        }
        fn json(&self) -> Value {
            json!({
                "views": self.views,
                "countries": ranked(&self.countries),
                "referrers": ranked(&self.referrers),
                "devices": ranked(&self.devices),
            })
        }
    }
    fn ranked(m: &HashMap<String, u64>) -> Value {
        let mut v: Vec<_> = m.iter().collect();
        v.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        Value::Array(
            v.into_iter()
                .map(|(k, n)| json!({ "name": k, "views": n }))
                .collect(),
        )
    }

    let mut overall = Tally::default();
    let mut pages: HashMap<String, Tally> = HashMap::new();
    let mut daily: BTreeMap<String, u64> = BTreeMap::new();
    for r in rows {
        let (country, referrer, device) = (
            field(r, "Country"),
            field(r, "Referrer"),
            field(r, "Device"),
        );
        overall.add(&country, &referrer, &device);
        pages
            .entry(field(r, "Page"))
            .or_default()
            .add(&country, &referrer, &device);
        *daily.entry(field(r, "PartitionKey")).or_default() += 1;
    }
    let mut pages: Vec<_> = pages.into_iter().collect();
    pages.sort_by(|a, b| b.1.views.cmp(&a.1.views).then(a.0.cmp(&b.0)));

    let mut summary = overall.json();
    let obj = summary.as_object_mut().unwrap();
    obj.insert("since".into(), json!(since.to_string()));
    obj.insert("days".into(), json!(days));
    obj.insert(
        "pages".into(),
        Value::Array(
            pages
                .iter()
                .map(|(page, t)| {
                    let mut v = t.json();
                    v.as_object_mut()
                        .unwrap()
                        .insert("page".into(), json!(page));
                    v
                })
                .collect(),
        ),
    );
    obj.insert(
        "daily".into(),
        Value::Array(
            daily
                .into_iter()
                .map(|(d, n)| json!({ "date": d, "views": n }))
                .collect(),
        ),
    );
    obj.insert(
        "attribution".into(),
        json!("IP geolocation by DB-IP (https://db-ip.com), CC BY 4.0"),
    );
    summary
}

/// ISO country code for an IP, if the database knows it.
fn country_code(geo: &maxminddb::Reader<Vec<u8>>, ip: IpAddr) -> Option<String> {
    let found = geo.lookup(ip).ok()?;
    let country = found.decode::<maxminddb::geoip2::Country>().ok()??;
    country.country.iso_code.map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looks_up_countries() {
        let geo = maxminddb::Reader::open_readfile(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/test-country.mmdb"
        ))
        .unwrap();
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        assert_eq!(country_code(&geo, ip("8.8.8.8")).as_deref(), Some("US"));
        assert_eq!(country_code(&geo, ip("81.2.69.160")).as_deref(), Some("GB"));
        assert_eq!(country_code(&geo, ip("10.0.0.1")), None);
        assert_eq!(country_code(&geo, ip("2001:db8::1")), None);
    }

    #[test]
    fn client_ip_uses_last_forwarded_entry() {
        let remote: Option<IpAddr> = Some("10.0.0.1".parse().unwrap());
        assert_eq!(
            client_ip(Some("1.2.3.4, 5.6.7.8"), remote),
            Some("5.6.7.8".parse().unwrap())
        );
        assert_eq!(client_ip(Some("garbage"), remote), remote);
        assert_eq!(client_ip(None, remote), remote);
    }

    #[test]
    fn classifies_devices_and_bots() {
        let iphone = "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) AppleWebKit/605.1.15 Mobile/15E148";
        let android = "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 Chrome/120 Mobile Safari/537.36";
        let mac = "Mozilla/5.0 (Macintosh; Intel Mac OS X 14_0) AppleWebKit/605.1.15 Version/17.0 Safari/605.1.15";
        assert_eq!(device(iphone), "mobile");
        assert_eq!(device(android), "mobile");
        assert_eq!(device(mac), "desktop");
        assert!(!is_bot(mac));
        assert!(is_bot("Mozilla/5.0 (compatible; Googlebot/2.1)"));
        assert!(is_bot("Mozilla/5.0 HeadlessChrome/120"));
        assert!(is_bot(""));
    }

    #[test]
    fn extracts_referrer_hosts() {
        assert_eq!(
            referrer_host(Some("https://www.LinkedIn.com/feed/?x=1")),
            "www.linkedin.com"
        );
        assert_eq!(referrer_host(Some("")), "direct");
        assert_eq!(referrer_host(None), "direct");
        assert_eq!(referrer_host(Some("javascript:alert(1)")), "direct");
        assert_eq!(referrer_host(Some("not a url")), "direct");
    }

    #[test]
    fn row_keys_are_unique_and_time_ordered() {
        let a = row_key();
        let b = row_key();
        assert_ne!(a, b);
        assert!(a[..16] <= b[..16]);
    }

    #[test]
    fn summarizes_rows() {
        let row = |day: &str, page: &str, country: &str, referrer: &str, device: &str| {
            let mut m = Map::new();
            m.insert("PartitionKey".into(), json!(day));
            m.insert("Page".into(), json!(page));
            m.insert("Country".into(), json!(country));
            m.insert("Referrer".into(), json!(referrer));
            m.insert("Device".into(), json!(device));
            m
        };
        let rows = vec![
            row("2026-12-15", "home", "US", "direct", "desktop"),
            row("2026-12-16", "home", "US", "www.linkedin.com", "mobile"),
            row("2026-12-16", "home", "DE", "direct", "desktop"),
            row(
                "2026-12-16",
                "blog/hello",
                "US",
                "news.ycombinator.com",
                "desktop",
            ),
        ];
        let s = summarize(&rows, NaiveDate::from_ymd_opt(2026, 12, 15).unwrap(), 2);
        assert_eq!(s["views"], 4);
        assert_eq!(s["countries"][0], json!({ "name": "US", "views": 3 }));
        assert_eq!(s["devices"][0], json!({ "name": "desktop", "views": 3 }));
        assert_eq!(s["pages"][0]["page"], "home");
        assert_eq!(s["pages"][0]["views"], 3);
        assert_eq!(
            s["pages"][1]["referrers"][0]["name"],
            "news.ycombinator.com"
        );
        assert_eq!(
            s["daily"],
            json!([{ "date": "2026-12-15", "views": 1 }, { "date": "2026-12-16", "views": 3 }])
        );
    }

    #[test]
    fn compares_keys() {
        assert!(constant_time_eq("abc", "abc"));
        assert!(!constant_time_eq("abc", "abd"));
        assert!(!constant_time_eq("abc", "abcd"));
    }
}
