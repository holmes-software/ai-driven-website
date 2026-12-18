//! Theme tokens: the small JSON document the LLM produces, and its rendering to CSS.
//!
//! Asking a model for a whole stylesheet means thousands of output tokens, which takes
//! 30+ seconds. Instead the model picks ~20 design tokens (colors, fonts, shapes, effects),
//! which is a few hundred tokens and returns in about a second. `templates/theme.css`
//! turns those tokens into a full stylesheet.
//!
//! Every value is validated here: colors must be hex, everything else comes from an
//! allowlist or a clamped number. Nothing the model writes reaches the CSS verbatim, so
//! it can't `@import`, `url(...)` or otherwise inject arbitrary CSS.

use serde_json::Value;

const TEMPLATE: &str = include_str!("../templates/theme.css");

/// Describes the JSON the model must return. Interpolated into the prompt.
pub const SCHEMA_PROMPT: &str = r##"Return ONLY a JSON object with exactly these keys:
{
  "background":      hex color, page background,
  "backgroundAlt":   hex color, second background color used by the background pattern,
  "backgroundStyle": "solid" | "gradient" | "radial" | "dots" | "grid" | "stripes",
  "surface":         hex color, card/panel background,
  "text":            hex color, body text (must be readable on surface and background),
  "muted":           hex color, secondary text,
  "accent":          hex color, buttons, badges, highlights,
  "accentText":      hex color, text drawn on top of accent,
  "borderColor":     hex color,
  "headingColor":    "text" | "accent",
  "headingFont":     one of FONTS,
  "bodyFont":        one of FONTS,
  "headingCase":     "none" | "uppercase" | "lowercase",
  "headingWeight":   integer 300-900,
  "radius":          integer 0-40 (px corner radius),
  "borderWidth":     integer 0-8 (px),
  "borderStyle":     "solid" | "dashed" | "dotted" | "double",
  "shadow":          "none" | "soft" | "layered" | "hard" | "glow",
  "headerStyle":     "plain" | "centered" | "banner" | "card" | "gradient",
  "avatarShape":     "circle" | "rounded" | "square",
  "animation":       "none" | "float" | "pulse" | "glow" | "wobble" | "rainbow",
  "density":         "compact" | "normal" | "airy"
}
FONTS = "sans" | "serif" | "mono" | "rounded" | "display" | "handwritten" | "slab" | "elegant" | "typewriter"
Colors are 6-digit hex like "#1a2b3c"."##;

/// A fully validated theme. Every string field is safe to interpolate into CSS.
#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    pub background: Rgb,
    pub background_alt: Rgb,
    pub background_style: &'static str,
    pub surface: Rgb,
    pub text: Rgb,
    pub muted: Rgb,
    pub accent: Rgb,
    pub accent_text: Rgb,
    pub border_color: Rgb,
    pub heading_color: &'static str,
    pub heading_font: &'static str,
    pub body_font: &'static str,
    pub heading_case: &'static str,
    pub heading_weight: u32,
    pub radius: u32,
    pub border_width: u32,
    pub border_style: &'static str,
    pub shadow: &'static str,
    pub header_style: &'static str,
    pub avatar_shape: &'static str,
    pub animation: &'static str,
    pub density: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub fn parse(s: &str) -> Option<Rgb> {
        let hex = s.trim().strip_prefix('#')?;
        if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let expanded: String = match hex.len() {
            3 => hex.chars().flat_map(|c| [c, c]).collect(),
            6 => hex.to_string(),
            _ => return None,
        };
        let byte = |i: usize| u8::from_str_radix(&expanded[i..i + 2], 16).ok();
        Some(Rgb(byte(0)?, byte(2)?, byte(4)?))
    }

    fn hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.0, self.1, self.2)
    }

    /// WCAG relative luminance.
    fn luminance(self) -> f64 {
        let ch = |c: u8| {
            let c = c as f64 / 255.0;
            if c <= 0.03928 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * ch(self.0) + 0.7152 * ch(self.1) + 0.0722 * ch(self.2)
    }

    /// WCAG contrast ratio, 1.0..=21.0.
    pub fn contrast(self, other: Rgb) -> f64 {
        let (a, b) = (self.luminance(), other.luminance());
        let (hi, lo) = if a > b { (a, b) } else { (b, a) };
        (hi + 0.05) / (lo + 0.05)
    }
}

const BLACK: Rgb = Rgb(0x11, 0x11, 0x11);
const WHITE: Rgb = Rgb(0xff, 0xff, 0xff);

/// Keep `fg` if it is readable on every background, else the more readable of black/white.
fn readable(fg: Rgb, bgs: &[Rgb], min: f64) -> Rgb {
    let worst = |c: Rgb| bgs.iter().map(|b| c.contrast(*b)).fold(f64::MAX, f64::min);
    if worst(fg) >= min {
        fg
    } else if worst(BLACK) >= worst(WHITE) {
        BLACK
    } else {
        WHITE
    }
}

fn color(v: &Value, key: &str, default: Rgb) -> Rgb {
    v.get(key)
        .and_then(Value::as_str)
        .and_then(Rgb::parse)
        .unwrap_or(default)
}

/// Picks `v[key]` if it is in `allowed`, else `allowed[0]`. Returns the allowlist's own
/// `&'static str`, so the model's string never reaches the output.
fn choice(v: &Value, key: &str, allowed: &[&'static str]) -> &'static str {
    let got = v
        .get(key)
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase());
    allowed
        .iter()
        .find(|a| got.as_deref() == Some(**a))
        .copied()
        .unwrap_or(allowed[0])
}

fn number(v: &Value, key: &str, min: u32, max: u32, default: u32) -> u32 {
    let n = match v.get(key) {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => s.trim().trim_end_matches("px").parse::<f64>().ok(),
        _ => None,
    };
    match n {
        Some(n) if n.is_finite() => (n.round().max(min as f64).min(max as f64)) as u32,
        _ => default,
    }
}

const FONTS: &[&str] = &[
    "sans",
    "serif",
    "mono",
    "rounded",
    "display",
    "handwritten",
    "slab",
    "elegant",
    "typewriter",
];

fn font_stack(name: &str) -> &'static str {
    match name {
        "serif" => r#"Georgia, "Times New Roman", Times, serif"#,
        "mono" => {
            r#"ui-monospace, "SFMono-Regular", Menlo, Consolas, "Liberation Mono", monospace"#
        }
        "rounded" => {
            r#"ui-rounded, "SF Pro Rounded", "Nunito", "Varela Round", "Trebuchet MS", sans-serif"#
        }
        "display" => {
            r#"Impact, "Haettenschweiler", "Arial Narrow Bold", "Arial Black", sans-serif"#
        }
        "handwritten" => {
            r#""Comic Sans MS", "Comic Neue", "Chalkboard SE", "Bradley Hand", cursive"#
        }
        "slab" => r#"Rockwell, "Roboto Slab", "Courier Bold", "Courier New", serif"#,
        "elegant" => r#""Palatino Linotype", Palatino, "Book Antiqua", "Baskerville", serif"#,
        "typewriter" => r#""American Typewriter", "Courier New", Courier, monospace"#,
        _ => r#"system-ui, -apple-system, "Segoe UI", Roboto, Helvetica, Arial, sans-serif"#,
    }
}

impl Theme {
    /// Builds a theme from the model's JSON. Missing or invalid fields fall back to
    /// defaults individually, so one bad value never fails the whole restyle.
    pub fn from_json(v: &Value) -> Theme {
        let background = color(v, "background", Rgb(0xf7, 0xf7, 0xfb));
        let surface = color(v, "surface", WHITE);
        let accent = color(v, "accent", Rgb(0x4f, 0x46, 0xe5));
        let text = readable(
            color(v, "text", Rgb(0x1f, 0x29, 0x37)),
            &[surface, background],
            4.5,
        );
        let muted = color(v, "muted", Rgb(0x6b, 0x72, 0x80));
        let muted = if muted.contrast(surface) >= 3.0 {
            muted
        } else {
            text
        };
        let accent_text = readable(color(v, "accentText", WHITE), &[accent], 4.5);

        Theme {
            background,
            background_alt: color(v, "backgroundAlt", Rgb(0xe0, 0xe7, 0xff)),
            background_style: choice(
                v,
                "backgroundStyle",
                &["solid", "gradient", "radial", "dots", "grid", "stripes"],
            ),
            surface,
            text,
            muted,
            accent,
            accent_text,
            border_color: color(v, "borderColor", Rgb(0xe5, 0xe7, 0xeb)),
            heading_color: choice(v, "headingColor", &["text", "accent"]),
            heading_font: choice(v, "headingFont", FONTS),
            body_font: choice(v, "bodyFont", FONTS),
            heading_case: choice(v, "headingCase", &["none", "uppercase", "lowercase"]),
            heading_weight: number(v, "headingWeight", 300, 900, 700) / 100 * 100,
            radius: number(v, "radius", 0, 40, 12),
            border_width: number(v, "borderWidth", 0, 8, 1),
            border_style: choice(v, "borderStyle", &["solid", "dashed", "dotted", "double"]),
            shadow: choice(v, "shadow", &["soft", "none", "layered", "hard", "glow"]),
            header_style: choice(
                v,
                "headerStyle",
                &["plain", "centered", "banner", "card", "gradient"],
            ),
            avatar_shape: choice(v, "avatarShape", &["circle", "rounded", "square"]),
            animation: choice(
                v,
                "animation",
                &["none", "float", "pulse", "glow", "wobble", "rainbow"],
            ),
            density: choice(v, "density", &["normal", "compact", "airy"]),
        }
    }

    /// The full stylesheet: a `:root` block of custom properties, then the static template.
    pub fn to_css(&self) -> String {
        let bg = self.background.hex();
        let bg_alt = self.background_alt.hex();
        let accent = self.accent.hex();
        let accent_text = self.accent_text.hex();
        let border = self.border_color.hex();
        let surface = self.surface.hex();
        let text = self.text.hex();

        let (bg_image, bg_size) = match self.background_style {
            "gradient" => (
                format!("linear-gradient(135deg, {bg} 0%, {bg_alt} 100%)"),
                "auto",
            ),
            "radial" => (
                format!("radial-gradient(circle at 50% 0%, {bg_alt} 0%, {bg} 70%)"),
                "auto",
            ),
            "dots" => (
                format!("radial-gradient({bg_alt} 1.5px, transparent 1.6px)"),
                "22px 22px",
            ),
            "grid" => (
                format!(
                    "linear-gradient({bg_alt} 1px, transparent 1px), \
                     linear-gradient(90deg, {bg_alt} 1px, transparent 1px)"
                ),
                "28px 28px",
            ),
            "stripes" => (
                format!("repeating-linear-gradient(45deg, {bg_alt} 0 12px, transparent 12px 24px)"),
                "auto",
            ),
            _ => ("none".to_string(), "auto"),
        };

        let (shadow, shadow_hover) = match self.shadow {
            "none" => ("none".to_string(), "none".to_string()),
            "layered" => (
                "0 1px 2px rgba(0,0,0,.08), 0 6px 20px rgba(0,0,0,.10)".to_string(),
                "0 2px 4px rgba(0,0,0,.10), 0 14px 34px rgba(0,0,0,.16)".to_string(),
            ),
            "hard" => (format!("4px 4px 0 {border}"), format!("7px 7px 0 {border}")),
            "glow" => (
                format!("0 0 14px {accent}66"),
                format!("0 0 28px {accent}aa"),
            ),
            _ => (
                "0 4px 14px rgba(0,0,0,.10)".to_string(),
                "0 10px 28px rgba(0,0,0,.18)".to_string(),
            ),
        };

        let heading_color = if self.heading_color == "accent"
            && self.accent.contrast(self.surface) >= 3.0
            && self.accent.contrast(self.background) >= 3.0
        {
            accent.clone()
        } else {
            text.clone()
        };

        let frame = format!("{}px {} {border}", self.border_width, self.border_style);
        // (align, background, text color, name color, border, shadow, button bg, button text)
        let header = match self.header_style {
            "centered" => (
                "center", "transparent".to_string(), text.clone(), heading_color.clone(),
                "none".to_string(), "none".to_string(), accent.clone(), accent_text.clone(),
            ),
            "banner" => (
                "center", accent.clone(), accent_text.clone(), accent_text.clone(),
                frame.clone(), shadow.clone(), surface.clone(), text.clone(),
            ),
            "card" => (
                "center", surface.clone(), text.clone(), heading_color.clone(),
                frame.clone(), shadow.clone(), accent.clone(), accent_text.clone(),
            ),
            "gradient" => (
                "left",
                format!("linear-gradient(135deg, {accent} 0%, color-mix(in srgb, {accent} 60%, #000) 100%)"),
                accent_text.clone(), accent_text.clone(),
                "none".to_string(), shadow.clone(), surface.clone(), text.clone(),
            ),
            _ => (
                "left", "transparent".to_string(), text.clone(), heading_color.clone(),
                "none".to_string(), "none".to_string(), accent.clone(), accent_text.clone(),
            ),
        };

        let (card_animation, hero_animation) = match self.animation {
            "float" => ("theme-float 4s ease-in-out infinite", "none"),
            "pulse" => (
                "theme-pulse 3s ease-in-out infinite",
                "theme-pulse 4s ease-in-out infinite",
            ),
            "glow" => ("theme-glow 2.5s ease-in-out infinite", "none"),
            "wobble" => (
                "theme-wobble 2.5s ease-in-out infinite",
                "theme-wobble 3s ease-in-out infinite",
            ),
            "rainbow" => (
                "theme-hue 8s linear infinite",
                "theme-hue 8s linear infinite",
            ),
            _ => ("none", "none"),
        };

        let (space, font_size) = match self.density {
            "compact" => ("0.7", "15px"),
            "airy" => ("1.35", "17px"),
            _ => ("1", "16px"),
        };

        let avatar_radius = match self.avatar_shape {
            "circle" => "50%".to_string(),
            "square" => "0".to_string(),
            _ => format!("{}px", self.radius),
        };
        let badge_radius = if self.radius >= 12 {
            "999px".to_string()
        } else {
            format!("{}px", self.radius)
        };
        let heading_spacing = if self.heading_case == "uppercase" {
            "0.06em"
        } else {
            "-0.01em"
        };

        let vars = [
            ("bg", bg.clone()),
            ("bg-image", bg_image),
            ("bg-size", bg_size.to_string()),
            ("surface", surface),
            ("text", text),
            ("muted", self.muted.hex()),
            ("accent", accent),
            ("accent-text", accent_text),
            ("border-color", border),
            ("heading-color", heading_color),
            ("font-heading", font_stack(self.heading_font).to_string()),
            ("font-body", font_stack(self.body_font).to_string()),
            ("font-size", font_size.to_string()),
            ("heading-transform", self.heading_case.to_string()),
            ("heading-weight", self.heading_weight.to_string()),
            ("heading-spacing", heading_spacing.to_string()),
            ("radius", format!("{}px", self.radius)),
            ("badge-radius", badge_radius),
            ("avatar-radius", avatar_radius),
            ("border-width", format!("{}px", self.border_width)),
            ("border-style", self.border_style.to_string()),
            ("shadow", shadow),
            ("shadow-hover", shadow_hover),
            ("header-align", header.0.to_string()),
            ("header-bg", header.1),
            ("header-text", header.2),
            ("header-name", header.3),
            ("header-border", header.4),
            ("header-shadow", header.5),
            ("hero-btn-bg", header.6),
            ("hero-btn-text", header.7),
            ("card-animation", card_animation.to_string()),
            ("hero-animation", hero_animation.to_string()),
            ("space", space.to_string()),
        ];

        let mut css = String::from(":root {\n");
        for (name, value) in vars {
            css.push_str(&format!("  --{name}: {value};\n"));
        }
        css.push_str("}\n\n");
        css.push_str(TEMPLATE);
        css
    }
}

/// Extracts the JSON object from a model reply, tolerating code fences or stray prose.
pub fn extract_json(s: &str) -> Option<Value> {
    let start = s.find('{')?;
    let end = s.rfind('}')?;
    if end < start {
        return None;
    }
    serde_json::from_str(&s[start..=end]).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_hex_colors() {
        assert_eq!(Rgb::parse("#fff"), Some(Rgb(255, 255, 255)));
        assert_eq!(Rgb::parse("#1A2b3C"), Some(Rgb(0x1a, 0x2b, 0x3c)));
        assert_eq!(Rgb::parse("red"), None);
        assert_eq!(Rgb::parse("#12345"), None);
        assert_eq!(Rgb::parse("#ggg"), None);
    }

    #[test]
    fn invalid_values_fall_back_to_defaults() {
        let t = Theme::from_json(&json!({
            "accent": "url(https://evil.example/x.png)",
            "headingFont": "\"; } body { display:none } /*",
            "radius": 9999,
            "borderWidth": "3px",
            "shadow": "HARD",
        }));
        assert_eq!(t.accent, Rgb(0x4f, 0x46, 0xe5));
        assert_eq!(t.heading_font, "sans");
        assert_eq!(t.radius, 40);
        assert_eq!(t.border_width, 3);
        assert_eq!(t.shadow, "hard");
    }

    #[test]
    fn output_contains_no_model_text() {
        let css = Theme::from_json(&json!({
            "background": "#000000",
            "backgroundStyle": "@import url(x)",
            "animation": "evil; } * { color: red",
        }))
        .to_css();
        assert!(!css.contains("@import"));
        assert!(!css.contains("evil"));
        assert!(!css.contains("url("));
    }

    #[test]
    fn fixes_unreadable_text() {
        let t = Theme::from_json(&json!({
            "background": "#ffffff",
            "surface": "#ffffff",
            "text": "#fefefe",
            "accent": "#ffff00",
            "accentText": "#ffffff",
        }));
        assert_eq!(t.text, BLACK);
        assert_eq!(t.accent_text, BLACK);
    }

    #[test]
    fn renders_full_stylesheet() {
        let css = Theme::from_json(&json!({})).to_css();
        assert!(css.starts_with(":root {"));
        assert!(css.contains("--accent: #4f46e5;"));
        assert!(css.contains(".project-card"));
        assert!(css.contains(".book-cover"));
    }

    #[test]
    fn extracts_json_from_fenced_reply() {
        let v = extract_json("```json\n{\"accent\": \"#ff0000\"}\n```").unwrap();
        assert_eq!(v["accent"], "#ff0000");
        assert!(extract_json("no json here").is_none());
    }
}
