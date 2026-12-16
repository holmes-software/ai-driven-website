#[macro_use]
extern crate rocket;

use std::path::PathBuf;
use std::sync::Arc;

mod analytics;
mod blog;
mod cache;
mod hosts;
mod llm;
mod profile;
mod ratelimit;
mod resume;
mod security;
mod styles;
mod tables;
mod theme;

pub struct AppState {
    pub profile_path: PathBuf,
    pub blog_dir: PathBuf,
    pub analytics: analytics::Analytics,
    pub cache: Arc<dyn cache::StyleCache>,
    /// New themes cost an LLM call: limit them per visitor and site-wide.
    pub llm_per_ip: ratelimit::RateLimiter,
    pub llm_global: ratelimit::RateLimiter,
}

#[options("/<_..>")]
fn options() -> rocket::http::Status {
    rocket::http::Status::NoContent
}

#[launch]
async fn rocket() -> _ {
    let base = std::env::current_dir().expect("cwd");
    let images_dir = base.join("data/images");
    let cache_dir = base.join("cache");
    if let Err(e) = std::fs::create_dir_all(&cache_dir) {
        eprintln!("could not create cache dir: {e}");
    }

    let state = AppState {
        profile_path: base.join("data/profile.json"),
        blog_dir: base.join("data/blog"),
        analytics: analytics::Analytics::from_env(base.join("data/blog")).await,
        cache: cache::build(cache_dir).await,
        llm_per_ip: ratelimit::RateLimiter::new(6, std::time::Duration::from_secs(60)),
        llm_global: ratelimit::RateLimiter::new(60, std::time::Duration::from_secs(60)),
    };

    let r = rocket::build()
        .attach(security::SecurityHeaders)
        .manage(state)
        .mount(
            "/api",
            routes![
                profile::get_profile,
                blog::list_posts,
                blog::get_post,
                analytics::track,
                analytics::stats,
                resume::get_resume,
                styles::post_styles,
                options,
            ],
        )
        .mount("/", routes![hosts::redirect_to_blog_host])
        .mount(
            "/api/images",
            rocket::fs::FileServer::from(images_dir).rank(10),
        );

    // Serve the blog as the home page of its own subdomain, if one is configured.
    let r = match hosts::blog_host() {
        Some(blog_host) => r.attach(hosts::BlogHostRewrite { blog_host }),
        None => r,
    };

    // In release builds, also serve the bundled SPA from PUBLIC_DIR (default
    // `./public`). In dev we let Vite serve the frontend on its own port.
    #[cfg(not(debug_assertions))]
    let r = {
        let public_dir = std::env::var("PUBLIC_DIR").unwrap_or_else(|_| "./public".to_string());
        r.mount("/", rocket::fs::FileServer::from(public_dir).rank(20))
    };

    r
}
