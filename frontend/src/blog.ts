import { escapeHtml, formatDate, formatViews, websiteUrl } from "./util";
import { trackView } from "./track";
import { syncTheme, wireThemeControls } from "./theme";

interface PostSummary {
  slug: string;
  title: string;
  date: string; // YYYY-MM-DD
  summary: string;
  views?: number; // absent when analytics isn't configured
}

interface PostFull {
  slug: string;
  title: string;
  date: string;
  html: string;
  views?: number;
}

/** The blog's root: "/" on its own subdomain, "/blog/" on the main site. */
const BLOG_ROOT = window.location.pathname.startsWith("/blog") ? "/blog/" : "/";

const $ = <T extends Element = Element>(sel: string) =>
  document.querySelector(sel) as T | null;

async function getJson<T>(url: string): Promise<T> {
  const res = await fetch(url);
  if (!res.ok) throw new Error(`${url} failed: ${res.status}`);
  return res.json();
}

async function showList() {
  const posts = await getJson<PostSummary[]>("/api/blog");
  const list = $(".post-list");
  if (list) {
    list.innerHTML = posts
      .map(
        (p) => `
          <li class="post-item">
            <a class="post-link" href="${BLOG_ROOT}?post=${encodeURIComponent(p.slug)}">
              <div class="post-item-header">
                <h3 class="post-title">${escapeHtml(p.title)}</h3>
                <span class="post-info">
                  <time class="post-date" datetime="${escapeHtml(p.date)}">${escapeHtml(formatDate(p.date))}</time>${
                    p.views === undefined
                      ? ""
                      : `<span class="post-views">${escapeHtml(formatViews(p.views))}</span>`
                  }
                </span>
              </div>
              <p class="post-summary">${escapeHtml(p.summary)}</p>
            </a>
          </li>`,
      )
      .join("");
  }
  const empty = $<HTMLElement>(".post-empty");
  if (empty) empty.hidden = posts.length > 0;
  trackView("blog");
}

async function showPost(slug: string) {
  $<HTMLElement>("#blog-home")!.hidden = true;
  $<HTMLElement>("#blog-posts")!.hidden = true;
  // The header button leads home from the post list; on a post it leads back to the list.
  const nav = $<HTMLAnchorElement>(".header-nav");
  if (nav) {
    nav.href = BLOG_ROOT;
    nav.textContent = "← All Posts";
  }
  const article = $<HTMLElement>("#blog-post")!;
  article.hidden = false;
  try {
    const post = await getJson<PostFull>(
      `/api/blog/${encodeURIComponent(slug)}`,
    );
    document.title = `${post.title} — Joshua Holmes`;
    article.querySelector(".post-heading")!.textContent = post.title;
    const time = article.querySelector<HTMLTimeElement>(".post-date")!;
    time.dateTime = post.date;
    time.textContent = formatDate(post.date);
    // Post HTML is rendered server-side from Markdown files committed to this repo.
    article.querySelector(".post-content")!.innerHTML = post.html;
    const views = article.querySelector<HTMLElement>(".post-views");
    if (views && post.views !== undefined) {
      // Show the cached count as-is so it matches the blog list (both read the same cache).
      views.textContent = formatViews(post.views);
      views.hidden = false;
    }
    trackView(`blog/${post.slug}`);
  } catch {
    article.querySelector(".post-heading")!.textContent = "Post not found";
    article.querySelector(".post-content")!.innerHTML =
      "<p>That post doesn't exist (or isn't published yet).</p>";
  }
}

async function main() {
  wireThemeControls();
  syncTheme();
  const nav = $<HTMLAnchorElement>(".header-nav");
  if (nav)
    nav.href = websiteUrl(window.location.protocol, window.location.host);
  const slug = new URLSearchParams(window.location.search).get("post");
  if (slug) await showPost(slug);
  else await showList();
}

main().catch((e) => {
  console.error(e);
  document.body.insertAdjacentHTML(
    "afterbegin",
    `<pre style="color:red;padding:1rem">Failed to load: ${escapeHtml(
      String(e),
    )}</pre>`,
  );
});
