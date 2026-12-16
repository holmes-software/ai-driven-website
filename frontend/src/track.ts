/**
 * Reports one page view to the first-party analytics endpoint (backend/src/analytics.rs).
 * The server stores the page, the visitor's country, the referring site's hostname and
 * mobile/desktop. No cookies or identifiers are sent.
 *
 * `page` is "home", "blog", or "blog/<slug>".
 */
export function trackView(page: string) {
  const body = JSON.stringify({ page, referrer: document.referrer || null });
  try {
    // sendBeacon survives the visitor navigating away and never delays the page.
    const blob = new Blob([body], { type: "application/json" });
    if (navigator.sendBeacon?.("/api/track", blob)) return;
  } catch {
    // Fall through to fetch.
  }
  fetch("/api/track", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body,
    keepalive: true,
  }).catch(() => {});
}
