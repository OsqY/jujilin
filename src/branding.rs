use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use image::imageops::FilterType;
use image::{DynamicImage, GenericImageView};
use regex::Regex;

use crate::config::BrandingConfig;

/// Fully resolved branding & WCAG-safe color tokens ready to inject into HTML/CSS.
#[derive(Debug, Clone)]
pub struct ResolvedBranding {
    pub company_name: Option<String>,
    pub logo_data_uri: Option<String>,
    pub favicon_data_uri: Option<String>,
    pub source: String,
    pub primary: String,
    pub accent: String,
    pub primary_text_light: String,
    pub primary_text_dark: String,
    pub on_primary: String,
    pub on_accent: String,
    pub primary_soft_light: String,
    pub primary_soft_dark: String,
    pub surface_light: String,
    pub surface_dark: String,
    pub bg_light: String,
    pub bg_dark: String,
    pub text_light: String,
    pub text_dark: String,
}

impl ResolvedBranding {
    pub fn default_theme() -> Self {
        let primary = Rgb::new(37, 99, 235); // #2563eb
        let accent = Rgb::new(14, 165, 233); // #0ea5e9
        Self::from_rgb_pair(primary, accent, "default".to_string(), None, None, None)
    }

    fn from_rgb_pair(
        primary: Rgb,
        accent: Rgb,
        source: String,
        company_name: Option<String>,
        logo_data_uri: Option<String>,
        favicon_data_uri: Option<String>,
    ) -> Self {
        let white = Rgb::new(255, 255, 255);
        let dark_bg = Rgb::new(15, 23, 42); // #0f172a

        let primary_text_light = ensure_contrast_darken(primary, white, 4.5);
        let primary_text_dark = ensure_contrast_lighten(primary, dark_bg, 4.5);
        let on_primary = best_text_on(primary);
        let on_accent = best_text_on(accent);

        Self {
            company_name,
            logo_data_uri,
            favicon_data_uri,
            source,
            primary: primary.to_hex(),
            accent: accent.to_hex(),
            primary_text_light: primary_text_light.to_hex(),
            primary_text_dark: primary_text_dark.to_hex(),
            on_primary: on_primary.to_hex(),
            on_accent: on_accent.to_hex(),
            primary_soft_light: format!("rgba({}, {}, {}, 0.10)", primary.r, primary.g, primary.b),
            primary_soft_dark: format!("rgba({}, {}, {}, 0.18)", primary.r, primary.g, primary.b),
            surface_light: "#ffffff".to_string(),
            surface_dark: "#111827".to_string(),
            bg_light: "#f8fafc".to_string(),
            bg_dark: "#0b1120".to_string(),
            text_light: "#0f172a".to_string(),
            text_dark: "#e2e8f0".to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    pub fn from_hex(s: &str) -> Option<Self> {
        let hex = s.trim().trim_start_matches('#');
        match hex.len() {
            3 => {
                let mut chars = hex.chars();
                let r = u8::from_str_radix(&chars.next()?.to_string().repeat(2), 16).ok()?;
                let g = u8::from_str_radix(&chars.next()?.to_string().repeat(2), 16).ok()?;
                let b = u8::from_str_radix(&chars.next()?.to_string().repeat(2), 16).ok()?;
                Some(Self::new(r, g, b))
            }
            6 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                Some(Self::new(r, g, b))
            }
            _ => None,
        }
    }

    pub fn distance(self, other: Self) -> f32 {
        let dr = f32::from(self.r) - f32::from(other.r);
        let dg = f32::from(self.g) - f32::from(other.g);
        let db = f32::from(self.b) - f32::from(other.b);
        (dr * dr + dg * dg + db * db).sqrt()
    }

    pub fn to_hsl(self) -> (f32, f32, f32) {
        let r = f32::from(self.r) / 255.0;
        let g = f32::from(self.g) / 255.0;
        let b = f32::from(self.b) / 255.0;
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let l = (max + min) * 0.5;
        let delta = max - min;

        if delta <= 1e-5 {
            return (0.0, 0.0, l);
        }

        let s = if l > 0.5 {
            delta / (2.0 - max - min)
        } else {
            delta / (max + min)
        };

        let h = if (max - r).abs() <= 1e-5 {
            60.0 * (((g - b) / delta).rem_euclid(6.0))
        } else if (max - g).abs() <= 1e-5 {
            60.0 * (((b - r) / delta) + 2.0)
        } else {
            60.0 * (((r - g) / delta) + 4.0)
        };

        (h, s, l)
    }

    pub fn from_hsl(h: f32, s: f32, l: f32) -> Self {
        let h = h.rem_euclid(360.0);
        let s = s.clamp(0.0, 1.0);
        let l = l.clamp(0.0, 1.0);

        let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
        let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
        let m = l - c * 0.5;

        let (r1, g1, b1) = if h < 60.0 {
            (c, x, 0.0)
        } else if h < 120.0 {
            (x, c, 0.0)
        } else if h < 180.0 {
            (0.0, c, x)
        } else if h < 240.0 {
            (0.0, x, c)
        } else if h < 300.0 {
            (x, 0.0, c)
        } else {
            (c, 0.0, x)
        };

        Self::new(
            ((r1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
            ((g1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
            ((b1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        )
    }
}

/// Relative luminance according to WCAG 2.1.
pub fn relative_luminance(rgb: Rgb) -> f64 {
    fn channel(c: u8) -> f64 {
        let v = f64::from(c) / 255.0;
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * channel(rgb.r) + 0.7152 * channel(rgb.g) + 0.0722 * channel(rgb.b)
}

/// WCAG contrast ratio between two RGB colors (1.0 to 21.0).
pub fn contrast_ratio(a: Rgb, b: Rgb) -> f64 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

fn best_text_on(bg: Rgb) -> Rgb {
    let white = Rgb::new(255, 255, 255);
    let dark = Rgb::new(15, 23, 42);
    if contrast_ratio(bg, white) >= contrast_ratio(bg, dark) {
        white
    } else {
        dark
    }
}

fn ensure_contrast_darken(color: Rgb, bg: Rgb, min_ratio: f64) -> Rgb {
    if contrast_ratio(color, bg) >= min_ratio {
        return color;
    }
    let (h, s, mut l) = color.to_hsl();
    while l > 0.05 {
        l = (l - 0.03).max(0.05);
        let candidate = Rgb::from_hsl(h, s, l);
        if contrast_ratio(candidate, bg) >= min_ratio {
            return candidate;
        }
    }
    Rgb::from_hsl(h, s, 0.05)
}

fn ensure_contrast_lighten(color: Rgb, bg: Rgb, min_ratio: f64) -> Rgb {
    if contrast_ratio(color, bg) >= min_ratio {
        return color;
    }
    let (h, s, mut l) = color.to_hsl();
    while l < 0.92 {
        l = (l + 0.03).min(0.92);
        let candidate = Rgb::from_hsl(h, s.min(0.85), l);
        if contrast_ratio(candidate, bg) >= min_ratio {
            return candidate;
        }
    }
    Rgb::from_hsl(h, s.min(0.5), 0.92)
}

#[derive(Debug, Clone)]
struct Bucket {
    sum_r: u64,
    sum_g: u64,
    sum_b: u64,
    count: u64,
}

impl Bucket {
    fn avg(&self) -> Rgb {
        Rgb::new(
            (self.sum_r / self.count) as u8,
            (self.sum_g / self.count) as u8,
            (self.sum_b / self.count) as u8,
        )
    }
}

/// Extract a harmonious `(primary, accent)` palette from a raster logo image.
pub fn extract_palette_from_image(img: &DynamicImage) -> (Rgb, Rgb, bool) {
    let thumb = img.resize(64, 64, FilterType::Triangle);
    let mut bins = std::collections::BTreeMap::<(u8, u8, u8), Bucket>::new();
    let mut opaque_count: u64 = 0;
    let mut chromatic_count: u64 = 0;

    for (_x, _y, px) in thumb.pixels() {
        let [r, g, b, a] = px.0;
        if a < 128 {
            continue;
        }
        opaque_count += 1;
        let rgb = Rgb::new(r, g, b);
        let (_h, s, l) = rgb.to_hsl();
        if l > 0.94 || l < 0.08 || s < 0.12 {
            continue;
        }
        chromatic_count += 1;
        let key = (r >> 3, g >> 3, b >> 3);
        let entry = bins.entry(key).or_insert(Bucket {
            sum_r: 0,
            sum_g: 0,
            sum_b: 0,
            count: 0,
        });
        entry.sum_r += u64::from(r);
        entry.sum_g += u64::from(g);
        entry.sum_b += u64::from(b);
        entry.count += 1;
    }

    // Monochrome / grayscale / empty logo fallback.
    if opaque_count == 0 || chromatic_count * 20 < opaque_count {
        return (Rgb::new(30, 41, 59), Rgb::new(71, 85, 105), true);
    }

    let mut clusters: Vec<Bucket> = bins.into_values().collect();
    clusters.sort_by_key(|a| std::cmp::Reverse(a.count));

    // Merge nearby clusters (Euclidean distance < 36).
    let mut merged: Vec<Bucket> = Vec::new();
    for bucket in clusters {
        let color = bucket.avg();
        if let Some(existing) = merged.iter_mut().find(|m| m.avg().distance(color) < 36.0) {
            existing.sum_r += bucket.sum_r;
            existing.sum_g += bucket.sum_g;
            existing.sum_b += bucket.sum_b;
            existing.count += bucket.count;
        } else {
            merged.push(bucket);
        }
    }

    let total: f32 = merged.iter().map(|b| b.count as f32).sum::<f32>().max(1.0);
    let score = |b: &Bucket| -> f32 {
        let rgb = b.avg();
        let (_h, s, l) = rgb.to_hsl();
        let weight = b.count as f32 / total;
        weight * (0.35 + 0.65 * s) * (1.0 - (l - 0.48).abs()).max(0.1)
    };

    merged.sort_by(|a, b| score(b).total_cmp(&score(a)));
    let primary = merged[0].avg();
    let (ph, ps, pl) = primary.to_hsl();

    let accent = merged
        .iter()
        .skip(1)
        .map(Bucket::avg)
        .find(|cand| {
            let (ch, _cs, _cl) = cand.to_hsl();
            let raw_delta = (ch - ph).abs();
            let hue_delta = raw_delta.min(360.0 - raw_delta);
            cand.distance(primary) >= 70.0 || hue_delta >= 35.0
        })
        .unwrap_or_else(|| Rgb::from_hsl(ph + 28.0, (ps * 0.95).clamp(0.35, 0.9), pl.clamp(0.35, 0.62)));

    (primary, accent, false)
}

fn extract_palette_from_svg(svg_bytes: &[u8]) -> Option<(Rgb, Rgb)> {
    let text = std::str::from_utf8(svg_bytes).ok()?;
    let re = Regex::new(r"(?i)#([0-9a-f]{6}|[0-9a-f]{3})\b").ok()?;
    let mut colors: Vec<Rgb> = Vec::new();
    for cap in re.captures_iter(text) {
        if let Some(rgb) = Rgb::from_hex(&cap[0]) {
            let (_h, s, l) = rgb.to_hsl();
            if l > 0.94 || l < 0.08 || s < 0.12 {
                continue;
            }
            if !colors.iter().any(|c| c.distance(rgb) < 28.0) {
                colors.push(rgb);
            }
        }
    }
    let primary = *colors.first()?;
    let (ph, ps, pl) = primary.to_hsl();
    let accent = colors
        .iter()
        .skip(1)
        .copied()
        .find(|c| c.distance(primary) >= 60.0)
        .unwrap_or_else(|| Rgb::from_hsl(ph + 28.0, ps.clamp(0.35, 0.9), pl.clamp(0.35, 0.62)));
    Some((primary, accent))
}

fn detect_mime(path: &Path, bytes: &[u8]) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("svg") => "image/svg+xml",
        Some("ico") => "image/x-icon",
        _ => {
            if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
                "image/png"
            } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
                "image/jpeg"
            } else if bytes.starts_with(b"GIF8") {
                "image/gif"
            } else if bytes.starts_with(b"RIFF") && bytes.len() > 12 && &bytes[8..12] == b"WEBP" {
                "image/webp"
            } else {
                "application/octet-stream"
            }
        }
    }
}

fn resolve_asset_path(base_dir: &Path, p: &Path) -> std::path::PathBuf {
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        base_dir.join(p)
    }
}

fn to_data_uri(path: &Path, bytes: &[u8]) -> String {
    let mime = detect_mime(path, bytes);
    format!("data:{mime};base64,{}", BASE64.encode(bytes))
}

/// Resolve branding from optional config + optional CLI overrides.
pub fn resolve_branding(
    base_dir: &Path,
    cfg: Option<&BrandingConfig>,
    cli_logo: Option<&Path>,
    cli_favicon: Option<&Path>,
) -> Result<ResolvedBranding> {
    let company_name = cfg.and_then(|c| c.company_name.clone()).filter(|s| !s.trim().is_empty());
    let palette_mode = cfg
        .map(|c| c.palette_mode.as_str())
        .unwrap_or("auto");

    let logo_path = cli_logo
        .map(|p| resolve_asset_path(base_dir, p))
        .or_else(|| cfg.and_then(|c| c.logo.as_deref()).map(|p| resolve_asset_path(base_dir, p)));

    let favicon_path = cli_favicon
        .map(|p| resolve_asset_path(base_dir, p))
        .or_else(|| {
            cfg.and_then(|c| c.favicon.as_deref())
                .map(|p| resolve_asset_path(base_dir, p))
        });

    let mut primary = Rgb::new(37, 99, 235);
    let mut accent = Rgb::new(14, 165, 233);
    let mut source = "default".to_string();
    let mut logo_data_uri = None;
    let mut favicon_data_uri = None;

    if let Some(lp) = &logo_path {
        let bytes = fs::read(lp)
            .with_context(|| format!("Failed to read logo file {}", lp.display()))?;
        let mime = detect_mime(lp, &bytes);
        logo_data_uri = Some(to_data_uri(lp, &bytes));

        if palette_mode.eq_ignore_ascii_case("auto") {
            if mime == "image/svg+xml" {
                if let Some((p, a)) = extract_palette_from_svg(&bytes) {
                    primary = p;
                    accent = a;
                    source = "logo:svg-auto".to_string();
                } else {
                    source = "logo:svg-default-palette".to_string();
                }
            } else if let Ok(img) = image::load_from_memory(&bytes) {
                let (p, a, is_mono) = extract_palette_from_image(&img);
                primary = p;
                accent = a;
                source = if is_mono {
                    "logo:monochrome-fallback".to_string()
                } else {
                    "logo:auto".to_string()
                };
            }
        }
    }

    if let Some(fp) = &favicon_path {
        let bytes = fs::read(fp)
            .with_context(|| format!("Failed to read favicon file {}", fp.display()))?;
        favicon_data_uri = Some(to_data_uri(fp, &bytes));
    } else if logo_data_uri.is_some() {
        favicon_data_uri = logo_data_uri.clone();
    }

    let mut resolved = ResolvedBranding::from_rgb_pair(
        primary,
        accent,
        source,
        company_name,
        logo_data_uri,
        favicon_data_uri,
    );

    // Apply optional manual color overrides.
    if let Some(overrides) = cfg.and_then(|c| c.colors.as_ref()) {
        let mut overridden = false;
        let p = overrides
            .primary
            .as_deref()
            .and_then(Rgb::from_hex)
            .unwrap_or(primary);
        let a = overrides
            .accent
            .as_deref()
            .and_then(Rgb::from_hex)
            .unwrap_or(accent);
        if overrides.primary.is_some() || overrides.accent.is_some() {
            overridden = true;
            resolved = ResolvedBranding::from_rgb_pair(
                p,
                a,
                if resolved.source == "default" {
                    "manual".to_string()
                } else {
                    format!("{}+override", resolved.source)
                },
                resolved.company_name,
                resolved.logo_data_uri,
                resolved.favicon_data_uri,
            );
        }
        if let Some(s) = &overrides.surface {
            resolved.surface_light = s.clone();
            overridden = true;
        }
        if let Some(b) = &overrides.background {
            resolved.bg_light = b.clone();
            overridden = true;
        }
        if let Some(t) = &overrides.text {
            resolved.text_light = t.clone();
            overridden = true;
        }
        if overridden && resolved.source == "default" {
            resolved.source = "manual".to_string();
        }
    }

    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgba};

    #[test]
    fn extracts_dual_color_palette_from_png() {
        let img: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::from_fn(64, 64, |x, _y| {
            if x < 42 {
                Rgba([220, 38, 38, 255]) // crimson red
            } else {
                Rgba([16, 185, 129, 255]) // emerald green
            }
        });
        let (primary, accent, is_mono) = extract_palette_from_image(&DynamicImage::ImageRgba8(img));
        assert!(!is_mono);
        assert!(primary.r > 180 && primary.g < 80, "expected red primary, got {primary:?}");
        assert!(accent.g > 140 && accent.r < 60, "expected green accent, got {accent:?}");
    }

    #[test]
    fn monochrome_logo_falls_back_cleanly() {
        let img: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::from_fn(32, 32, |x, _y| {
            if x % 2 == 0 {
                Rgba([20, 20, 20, 255])
            } else {
                Rgba([245, 245, 245, 255])
            }
        });
        let (primary, accent, is_mono) = extract_palette_from_image(&DynamicImage::ImageRgba8(img));
        assert!(is_mono);
        assert_eq!(primary.to_hex(), "#1e293b");
        assert_eq!(accent.to_hex(), "#475569");
    }

    #[test]
    fn contrast_adjustment_meets_wcag_aa() {
        let yellow = Rgb::new(250, 204, 21);
        let white = Rgb::new(255, 255, 255);
        let dark_bg = Rgb::new(15, 23, 42);

        let light_text = ensure_contrast_darken(yellow, white, 4.5);
        let dark_text = ensure_contrast_lighten(yellow, dark_bg, 4.5);

        assert!(contrast_ratio(light_text, white) >= 4.5);
        assert!(contrast_ratio(dark_text, dark_bg) >= 4.5);
    }
}
