import { describe, expect, test } from "vitest";
import {
  cookieDomain,
  escapeHtml,
  formatDate,
  formatViews,
  normalizeTheme,
  websiteUrl,
} from "./util";

describe("normalizeTheme", () => {
  test("lowercases", () => {
    expect(normalizeTheme("DARK")).toBe("dark");
    expect(normalizeTheme("MoDeRn")).toBe("modern");
  });

  test("strips disallowed characters", () => {
    expect(normalizeTheme("dark mode!")).toBe("darkmode");
    expect(normalizeTheme("dark-mode")).toBe("darkmode");
    expect(normalizeTheme("../../etc")).toBe("etc");
    expect(normalizeTheme("forest 🌲")).toBe("forest");
  });

  test("truncates to 10 chars", () => {
    expect(normalizeTheme("abcdefghijklmnop")).toBe("abcdefghij");
    expect(normalizeTheme("dark".repeat(5))).toBe("darkdarkda");
  });

  test("handles empty / whitespace", () => {
    expect(normalizeTheme("")).toBe("");
    expect(normalizeTheme("    ")).toBe("");
  });

  test("preserves valid digits", () => {
    expect(normalizeTheme("retro80")).toBe("retro80");
    expect(normalizeTheme("0123456789")).toBe("0123456789");
  });
});

describe("escapeHtml", () => {
  test("escapes HTML metacharacters", () => {
    expect(escapeHtml('<script>alert("x")</script>')).toBe(
      "&lt;script&gt;alert(&quot;x&quot;)&lt;/script&gt;",
    );
    expect(escapeHtml("a & b")).toBe("a &amp; b");
    expect(escapeHtml("'quote'")).toBe("&#39;quote&#39;");
  });

  test("leaves plain text unchanged", () => {
    expect(escapeHtml("hello world")).toBe("hello world");
  });
});

describe("formatDate", () => {
  test("formats ISO dates without timezone drift", () => {
    expect(formatDate("2026-12-16")).toBe("December 16, 2026");
    expect(formatDate("2026-01-01")).toBe("January 1, 2026");
  });

  test("returns unparseable input unchanged", () => {
    expect(formatDate("someday")).toBe("someday");
  });
});

describe("cookieDomain", () => {
  test("shares across the main site, www and blog", () => {
    expect(cookieDomain("holmes-software.com")).toBe("holmes-software.com");
    expect(cookieDomain("blog.holmes-software.com")).toBe(
      "holmes-software.com",
    );
    expect(cookieDomain("www.holmes-software.com")).toBe("holmes-software.com");
  });

  test("uses host-only cookies where Domain is invalid", () => {
    expect(cookieDomain("localhost")).toBeUndefined();
    expect(cookieDomain("127.0.0.1")).toBeUndefined();
  });
});

describe("websiteUrl", () => {
  test("points from the blog subdomain to the main site", () => {
    expect(websiteUrl("https:", "blog.holmes-software.com")).toBe(
      "https://holmes-software.com/",
    );
    expect(websiteUrl("http:", "localhost:5173")).toBe("/");
  });
});

describe("formatViews", () => {
  test("pluralizes and groups digits", () => {
    expect(formatViews(0)).toBe("0 views");
    expect(formatViews(1)).toBe("1 view");
    expect(formatViews(1234)).toBe("1,234 views");
  });
});
