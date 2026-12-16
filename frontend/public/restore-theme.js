// Re-applies the last generated theme before first paint (see src/theme.ts).
// Loaded at the top of <body>, not in <head>: the production build appends the
// default stylesheet's <link> to the end of <head>, and it must exist here to be
// disabled.
try {
  const saved = JSON.parse(localStorage.getItem("ai-theme") || "null");
  // A "~" cookie means the theme was reset on the other subdomain.
  const reset = /(?:^|;\s*)ai-theme=~/.test(document.cookie);
  if (saved && saved.css && !reset) {
    document
      .querySelectorAll("link[rel='stylesheet']")
      .forEach((el) => (el.disabled = true));
    const el = document.createElement("style");
    el.id = "ai-styles";
    el.textContent = saved.css;
    document.head.appendChild(el);
  }
} catch {
  // No saved theme, or storage is unavailable: keep the default style.
}
