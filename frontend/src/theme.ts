import { normalizeTheme } from "./util";

/**
 * Theme handling shared by every page: the restyle control, applying generated CSS,
 * and remembering the last theme so it carries across pages and reloads.
 *
 * The saved CSS is applied before first paint by a small inline script in each page's
 * <head> (it reads the same localStorage key), so pages don't flash the default style.
 */

export const STORAGE_KEY = "ai-theme";

interface SavedTheme {
  theme: string;
  css: string;
}

const $ = <T extends Element = Element>(sel: string) =>
  document.querySelector(sel) as T | null;

export function applyCss(css: string) {
  // Remove the default stylesheet and any previous theme so each theme starts from
  // nothing, but keep the inline baseline <style> in each page. The default <link>
  // is matched by rel, not id: Vite's production build drops its id attribute.
  document
    .querySelectorAll("link[rel='stylesheet'], style#ai-styles")
    .forEach((el) => el.remove());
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

async function loadStyles(theme: string) {
  const input = $<HTMLInputElement>("#theme-input");
  const button = $<HTMLButtonElement>("#theme-apply");
  setControlsBusy(true, input, button);
  try {
    const res = await fetch("/api/styles", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ theme }),
    });
    if (!res.ok) throw new Error(`styles fetch failed: ${res.status}`);
    const { css } = (await res.json()) as { css: string; source: string };
    applyCss(css);
    saveTheme({ theme, css });
  } finally {
    setControlsBusy(false, input, button);
  }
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

  input?.addEventListener("keydown", (e) => {
    if (e.key === "Enter") button?.click();
  });
}
