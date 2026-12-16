/**
 * Normalize a raw theme string to the slug format the backend accepts:
 * lowercase ASCII letters and digits, single token, max 10 chars.
 *
 * Mirrors `validate_theme` in `backend/src/styles.rs`. The frontend uses this
 * to filter input live and to surface validation feedback (shake animation).
 */
export function normalizeTheme(raw: string): string {
  return raw
    .toLowerCase()
    .replace(/[^a-z0-9]/g, "")
    .slice(0, 10);
}

export function escapeHtml(s: string): string {
  return s
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

/** "2026-12-16" -> "December 16, 2026", without the local timezone shifting the day. */
export function formatDate(iso: string): string {
  const d = new Date(`${iso}T00:00:00Z`);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleDateString("en-US", {
    year: "numeric",
    month: "long",
    day: "numeric",
    timeZone: "UTC",
  });
}

/**
 * The domain to share the theme cookie across, so a theme picked on the main site
 * carries over to blog.<domain> (and back). Returns undefined for hosts where a
 * Domain attribute would be rejected (localhost, IP addresses), giving a host-only cookie.
 */
export function cookieDomain(hostname: string): string | undefined {
  const host = hostname.toLowerCase();
  if (!host.includes(".") || /^[\d.]+$/.test(host) || host.includes(":")) {
    return undefined;
  }
  return host.replace(/^(blog|www)\./, "");
}

/** The main site's address as seen from the blog subdomain, or "/" when not on it. */
export function websiteUrl(protocol: string, host: string): string {
  return host.toLowerCase().startsWith("blog.")
    ? `${protocol}//${host.slice("blog.".length)}/`
    : "/";
}

/** "1 view", "1,234 views". */
export function formatViews(n: number): string {
  return `${n.toLocaleString("en-US")} ${n === 1 ? "view" : "views"}`;
}
