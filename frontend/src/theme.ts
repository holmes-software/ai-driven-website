import { cookieDomain, normalizeTheme } from "./util";

/**
 * Theme handling shared by every page: the restyle control, applying generated CSS,
 * and remembering the last theme so it carries across pages and reloads.
 *
 * The saved CSS is applied before first paint by a small inline script at the top of
 * each page's <body> (it reads the same localStorage key), so pages don't flash the
 * default style.
 *
 * localStorage is per origin, so blog.<domain> can't see what the main site saved. The
 * theme's *name* is therefore also kept in a cookie shared across the parent domain
 * (CSS is ~10 KB, too big for a cookie); when a page finds that cookie naming a different
 * theme than its own storage, it fetches that theme, a fast server-cache hit.
 *
 * Reset returns to the default (Windows 98) stylesheet. Themes only *disable* the
 * default <link> rather than removing it, so Reset can switch it back on. A reset is
 * shared with the other subdomain through the cookie value RESET_MARK, which can't
 * collide with a theme name (those are lowercase letters and digits only).
 */

export const STORAGE_KEY = "ai-theme";

interface SavedTheme {
  theme: string;
  css: string;
}

const $ = <T extends Element = Element>(sel: string) =>
  document.querySelector(sel) as T | null;

/** The default stylesheet <link>s. Matched by rel, not id: Vite's build drops ids. */
function defaultStylesheets() {
  return document.querySelectorAll<HTMLLinkElement>("link[rel='stylesheet']");
}

export function applyCss(css: string) {
  // Turn off the default stylesheet and drop any previous theme so each theme starts
  // from nothing, but keep the inline baseline <style> in each page.
  defaultStylesheets().forEach((link) => (link.disabled = true));
  document.querySelectorAll("style#ai-styles").forEach((el) => el.remove());
  const el = document.createElement("style");
  el.id = "ai-styles";
  el.textContent = css;
  document.head.appendChild(el);
}

function saveTheme(saved: SavedTheme) {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(saved));
  } catch {
    // Storage can be full or disabled (private browsing); the theme still applies.
  }
}

const COOKIE = "ai-theme";
const RESET_MARK = "~";

function setThemeCookie(theme: string) {
  const domain = cookieDomain(window.location.hostname);
  document.cookie = [
    `${COOKIE}=${encodeURIComponent(theme)}`,
    "Path=/",
    "Max-Age=31536000",
    "SameSite=Lax",
    ...(domain ? [`Domain=${domain}`] : []),
    ...(window.location.protocol === "https:" ? ["Secure"] : []),
  ].join("; ");
}

function rawThemeCookie(): string | undefined {
  const match = document.cookie.match(/(?:^|;\s*)ai-theme=([^;]*)/);
  return match ? decodeURIComponent(match[1]) : undefined;
}

function themeCookie(): string | undefined {
  const raw = rawThemeCookie();
  const theme = raw ? normalizeTheme(raw) : "";
  return theme || undefined;
}

/** Back to the default style, here and (via the cookie) on the other subdomain. */
export function resetTheme() {
  document.querySelectorAll("style#ai-styles").forEach((el) => el.remove());
  defaultStylesheets().forEach((link) => (link.disabled = false));
  try {
    localStorage.removeItem(STORAGE_KEY);
  } catch {
    // Nothing saved, or storage is unavailable.
  }
  setThemeCookie(RESET_MARK);
}

function savedThemeName(): string | undefined {
  try {
    const saved = JSON.parse(localStorage.getItem(STORAGE_KEY) || "null");
    return saved?.theme;
  } catch {
    return undefined;
  }
}

/** Catch up with a theme chosen on another subdomain (see the comment at the top). */
export function syncTheme() {
  if (rawThemeCookie() === RESET_MARK) {
    if (savedThemeName()) resetTheme();
    return;
  }
  const theme = themeCookie();
  if (theme && theme !== savedThemeName()) {
    loadStyles(theme).catch((e) => console.error(e));
  }
}

async function loadStyles(theme: string) {
  const input = $<HTMLInputElement>("#theme-input");
  const button = $<HTMLButtonElement>("#theme-apply");
  setControlsBusy(true, input, button);
  showMessage(null);
  try {
    let res: Response;
    try {
      res = await fetch("/api/styles", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ theme }),
      });
    } catch (e) {
      showMessage(GENERIC_FAILURE);
      throw e;
    }
    if (!res.ok) {
      // Limits (429) and an unavailable LLM (503) come with a message for visitors.
      const text =
        res.status === 429 || res.status === 503
          ? (await res.text()).trim()
          : "";
      showMessage(text || GENERIC_FAILURE);
      throw new Error(`styles fetch failed: ${res.status}`);
    }
    const { css } = (await res.json()) as { css: string; source: string };
    applyCss(css);
    saveTheme({ theme, css });
    setThemeCookie(theme);
  } finally {
    setControlsBusy(false, input, button);
  }
}

const GENERIC_FAILURE = "Couldn't restyle right now. Please try again.";

/** Shows a message under the restyle controls, or hides it when given null. */
function showMessage(text: string | null) {
  const el = $<HTMLElement>("#theme-message");
  if (!el) return;
  el.textContent = text ?? "";
  el.hidden = !text;
}

function setControlsBusy(
  busy: boolean,
  input: HTMLInputElement | null,
  button: HTMLButtonElement | null,
) {
  if (input) {
    input.disabled = busy;
    input.setAttribute("aria-busy", String(busy));
    if (busy) {
      // Stash the original placeholder so we can restore it after loading.
      input.dataset.defaultPlaceholder = input.placeholder;
      input.value = "";
      input.placeholder = "Loading...";
    } else if (input.dataset.defaultPlaceholder !== undefined) {
      input.placeholder = input.dataset.defaultPlaceholder;
      delete input.dataset.defaultPlaceholder;
    }
  }
  if (button) {
    button.disabled = busy;
    button.setAttribute("aria-busy", String(busy));
  }
}

function flashInvalid(el: HTMLInputElement) {
  // Restart the animation by removing and re-adding the class on the next frame.
  el.classList.remove("invalid");
  // Force reflow so the animation re-triggers reliably.
  void el.offsetWidth;
  el.classList.add("invalid");
  window.setTimeout(() => el.classList.remove("invalid"), 450);
}

/** Wires the restyle input and button present on every page. */
export function wireThemeControls() {
  const input = $<HTMLInputElement>("#theme-input");
  const button = $<HTMLButtonElement>("#theme-apply");

  input?.addEventListener("input", () => {
    const before = input.value;
    const after = normalizeTheme(before);
    if (after !== before) {
      input.value = after;
      flashInvalid(input);
    }
  });

  button?.addEventListener("click", () => {
    const theme = normalizeTheme(input?.value || "");
    if (!theme) {
      if (input) flashInvalid(input);
      return;
    }
    loadStyles(theme).catch((e) => console.error(e));
  });

  $<HTMLButtonElement>("#theme-reset")?.addEventListener("click", () => {
    resetTheme();
    showMessage(null);
    if (input) input.value = "";
  });

  input?.addEventListener("keydown", (e) => {
    if (e.key === "Enter") button?.click();
  });
}
