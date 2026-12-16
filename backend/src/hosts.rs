//! Serving the blog from its own subdomain (e.g. `blog.holmes-software.com`) out of the
//! same app as the main site.
//!
//! When `BLOG_HOST` is set:
//! - requests for that host have `/` rewritten to `/blog/`, so the blog is its home page;
//! - `/blog/...` on any other host redirects to the blog host, so links to `/blog/` keep
//!   working and there is one canonical address.
//!
//! When it is unset (local development, `just run-docker`), the blog is just `/blog/`.

use rocket::fairing::{Fairing, Info, Kind};
use rocket::http::uri::Origin;
use rocket::request::{FromRequest, Outcome};
use rocket::response::Redirect;
use rocket::{get, Data, Request};

pub fn blog_host() -> Option<String> {
    std::env::var("BLOG_HOST")
        .ok()
        .map(|h| h.trim().to_ascii_lowercase())
        .filter(|h| !h.is_empty())
}

/// The host the client asked for, without port, lowercased. Prefers X-Forwarded-Host,
/// which a reverse proxy sets when it rewrites Host, then the Host header.
fn request_host(req: &Request<'_>) -> Option<String> {
    let raw = req
        .headers()
        .get_one("X-Forwarded-Host")
        .map(|h| h.split(',').next().unwrap_or(h).trim().to_string())
        .or_else(|| req.headers().get_one("Host").map(str::to_string))
        .or_else(|| req.host().map(|h| h.domain().to_string()))?;
    let host = raw.split(':').next().unwrap_or(&raw);
    Some(host.to_ascii_lowercase())
}

/// Where a main-site `/blog/...` request should go on the blog host, keeping the query.
pub fn blog_redirect_target(blog_host: &str, query: Option<&str>) -> String {
    match query {
        Some(q) if !q.is_empty() => format!("https://{blog_host}/?{q}"),
        _ => format!("https://{blog_host}/"),
    }
}

/// Rewrites `/` (and `/index.html`) to `/blog/` for requests to the blog host.
pub struct BlogHostRewrite {
    pub blog_host: String,
}

#[rocket::async_trait]
impl Fairing for BlogHostRewrite {
    fn info(&self) -> Info {
        Info {
            name: "Blog subdomain rewrite",
            kind: Kind::Request,
        }
    }

    async fn on_request(&self, req: &mut Request<'_>, _: &mut Data<'_>) {
        if request_host(req).as_deref() != Some(self.blog_host.as_str()) {
            return;
        }
        let path = req.uri().path().as_str();
        if path != "/" && path != "/index.html" {
            return;
        }
        let target = match req.uri().query() {
            Some(q) => format!("/blog/?{}", q.as_str()),
            None => "/blog/".to_string(),
        };
        if let Ok(uri) = Origin::parse_owned(target) {
            req.set_uri(uri);
        }
    }
}

/// Request guard that succeeds only for hosts other than the blog host, when one is set.
pub struct NotBlogHost(String);

#[rocket::async_trait]
impl<'r> FromRequest<'r> for NotBlogHost {
    type Error = ();

    async fn from_request(req: &'r Request<'_>) -> Outcome<Self, ()> {
        match blog_host() {
            Some(blog) if request_host(req).as_deref() != Some(blog.as_str()) => {
                Outcome::Success(NotBlogHost(blog))
            }
            _ => Outcome::Forward(rocket::http::Status::NotFound),
        }
    }
}

/// `/blog/...` on the main site: send the visitor to the blog subdomain. Forwards (and the
/// file server answers) on the blog host itself, or when no blog host is configured.
#[get("/blog/<_..>", rank = 1)]
pub fn redirect_to_blog_host(guard: NotBlogHost, uri: &Origin<'_>) -> Redirect {
    Redirect::permanent(blog_redirect_target(
        &guard.0,
        uri.query().map(|q| q.as_str()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rocket::http::{Header, Status};
    use rocket::local::blocking::Client;

    #[test]
    fn redirect_target_keeps_query() {
        assert_eq!(
            blog_redirect_target("blog.example.com", Some("post=hello")),
            "https://blog.example.com/?post=hello"
        );
        assert_eq!(
            blog_redirect_target("blog.example.com", None),
            "https://blog.example.com/"
        );
    }

    #[get("/blog/<_..>", rank = 2)]
    fn blog_page(uri: &Origin<'_>) -> String {
        format!("blog page {uri}")
    }

    #[get("/", rank = 2)]
    fn home_page() -> &'static str {
        "home page"
    }

    // One test covers every case: BLOG_HOST is process-wide, so parallel tests that set
    // it differently would race.
    #[test]
    fn routes_by_host() {
        std::env::set_var("BLOG_HOST", "blog.example.com");
        let rocket = rocket::build()
            .attach(BlogHostRewrite {
                blog_host: "blog.example.com".into(),
            })
            .mount(
                "/",
                rocket::routes![redirect_to_blog_host, blog_page, home_page],
            );
        let client = Client::tracked(rocket).unwrap();
        let get = |host: &str, path: &str| {
            client
                .get(path.to_string())
                .header(Header::new("Host", host.to_string()))
                .dispatch()
        };

        // Blog host: `/` serves the blog, with the query intact.
        let r = get("blog.example.com", "/?post=hello");
        assert_eq!(r.status(), Status::Ok);
        assert_eq!(r.into_string().unwrap(), "blog page /blog/?post=hello");
        assert_eq!(
            get("Blog.Example.com:443", "/").into_string().unwrap(),
            "blog page /blog/"
        );

        // Main host: `/` is the home page and `/blog/` redirects to the subdomain.
        assert_eq!(get("example.com", "/").into_string().unwrap(), "home page");
        let r = get("example.com", "/blog/?post=hello");
        assert_eq!(r.status(), Status::PermanentRedirect);
        assert_eq!(
            r.headers().get_one("Location"),
            Some("https://blog.example.com/?post=hello")
        );

        // A proxy's X-Forwarded-Host wins over Host.
        let r = client
            .get("/")
            .header(Header::new("Host", "internal.azurecontainerapps.io"))
            .header(Header::new("X-Forwarded-Host", "blog.example.com"))
            .dispatch();
        assert_eq!(r.into_string().unwrap(), "blog page /blog/");

        // No BLOG_HOST: /blog/ is served normally.
        std::env::remove_var("BLOG_HOST");
        assert_eq!(
            get("example.com", "/blog/").into_string().unwrap(),
            "blog page /blog/"
        );
    }
}
