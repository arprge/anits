//! Perceptual OKLCH cover-accent extraction and contrast-constrained adaptation.

use image::{DynamicImage, GenericImageView, Pixel};
use ratatui::style::Color;

use crate::config::{TerminalTintMode, ThemePalette};

const SAMPLE_GRID_COLS: u32 = 24;
const SAMPLE_GRID_ROWS: u32 = 36;
const HUE_SECTORS: usize = 18;
const MAX_ADAPTIVE_CHROMA: f64 = 0.12;
const MAX_HSL_SATURATION: f64 = 0.44;
const TERMINAL_MAX_HSL_SATURATION: f64 = 0.50;
const MIN_BG_CONTRAST: f64 = 4.5;
const MIN_SURFACE_CONTRAST: f64 = 3.0;
const MIN_ON_ACCENT_CONTRAST: f64 = 3.0;
const COVER_TINT_DARK_CHROMA: f64 = 0.024;
const COVER_TINT_LIGHT_CHROMA: f64 = 0.015;
const COVER_TINT_CHROMA_SCALE: f64 = 0.22;
const COVER_TINT_MIN_CHROMA: f64 = 0.010;
const COVER_TINT_BLEND: f64 = 0.50;
const TERMINAL_DARK_TINT_L: f64 = 0.21;
const TERMINAL_LIGHT_TINT_L: f64 = 0.94;
const MIN_TINT_TEXT_CONTRAST: f64 = 4.5;

#[inline]
fn srgb_u8_to_linear(value: u8) -> f64 {
    let c = f64::from(value) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

#[inline]
fn linear_to_srgb_u8(linear: f64) -> u8 {
    let c = linear.clamp(0.0, 1.0);
    let srgb = if c <= 0.003_130_8 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (srgb * 255.0).round().clamp(0.0, 255.0) as u8
}

/// Converts sRGB `[r, g, b]` to Björn Ottosson's OKLab `(L, a, b)`.
#[inline]
fn srgb_to_oklab(rgb: [u8; 3]) -> (f64, f64, f64) {
    let r = srgb_u8_to_linear(rgb[0]);
    let g = srgb_u8_to_linear(rgb[1]);
    let b = srgb_u8_to_linear(rgb[2]);

    let l = 0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b;
    let m = 0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b;
    let s = 0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b;

    let l_ = l.cbrt();
    let m_ = m.cbrt();
    let s_ = s.cbrt();

    let ok_l = 0.210_454_255_3 * l_ + 0.793_617_785_0 * m_ - 0.004_072_046_8 * s_;
    let ok_a = 1.977_998_495_1 * l_ - 2.428_592_205_0 * m_ + 0.450_593_709_9 * s_;
    let ok_b = 0.025_904_037_1 * l_ + 0.782_771_766_2 * m_ - 0.808_675_766_0 * s_;

    (ok_l, ok_a, ok_b)
}

/// Converts OKLab `(L, a, b)` to unclamped linear sRGB `(r, g, b)`.
#[inline]
fn oklab_to_linear_rgb(ok_l: f64, ok_a: f64, ok_b: f64) -> (f64, f64, f64) {
    let l_ = ok_l + 0.396_337_777_4 * ok_a + 0.215_803_757_3 * ok_b;
    let m_ = ok_l - 0.105_561_345_8 * ok_a - 0.063_854_172_8 * ok_b;
    let s_ = ok_l - 0.089_484_177_5 * ok_a - 1.291_485_548_0 * ok_b;

    let l = l_ * l_ * l_;
    let m = m_ * m_ * m_;
    let s = s_ * s_ * s_;

    let r = 4.076_741_662_1 * l - 3.307_711_591_3 * m + 0.230_969_929_2 * s;
    let g = -1.268_438_004_6 * l + 2.609_757_401_1 * m - 0.341_319_396_5 * s;
    let b = -0.004_196_086_3 * l - 0.703_418_614_7 * m + 1.707_614_701_0 * s;

    (r, g, b)
}

#[inline]
fn oklab_to_srgb_clamped(ok_l: f64, ok_a: f64, ok_b: f64) -> [u8; 3] {
    let (r, g, b) = oklab_to_linear_rgb(ok_l, ok_a, ok_b);
    [
        linear_to_srgb_u8(r),
        linear_to_srgb_u8(g),
        linear_to_srgb_u8(b),
    ]
}

#[inline]
fn oklab_to_oklch(ok_l: f64, ok_a: f64, ok_b: f64) -> (f64, f64, f64) {
    let c = ok_a.hypot(ok_b);
    let h = ok_b.atan2(ok_a);
    (ok_l, c, h)
}

#[inline]
fn oklch_to_oklab(l: f64, c: f64, h_rad: f64) -> (f64, f64, f64) {
    (l, c * h_rad.cos(), c * h_rad.sin())
}

#[inline]
fn is_in_srgb_gamut(r: f64, g: f64, b: f64) -> bool {
    const EPS: f64 = 5e-4;
    (-EPS..=1.0 + EPS).contains(&r)
        && (-EPS..=1.0 + EPS).contains(&g)
        && (-EPS..=1.0 + EPS).contains(&b)
}

#[inline]
fn relative_luminance(color: Color) -> Option<f64> {
    let Color::Rgb(r, g, b) = color else {
        return None;
    };
    Some(
        0.2126 * srgb_u8_to_linear(r)
            + 0.7152 * srgb_u8_to_linear(g)
            + 0.0722 * srgb_u8_to_linear(b),
    )
}

#[inline]
fn contrast_ratio_lum(lum_a: f64, lum_b: f64) -> f64 {
    let (lighter, darker) = if lum_a > lum_b {
        (lum_a, lum_b)
    } else {
        (lum_b, lum_a)
    };
    (lighter + 0.05) / (darker + 0.05)
}

/// Computes the WCAG 2.x relative-luminance contrast ratio for a pair of `Color::Rgb` colors.
///
/// Returns `None` if either color is not `Color::Rgb` (e.g. `Color::Reset` or `Color::Indexed`).
#[must_use]
pub fn contrast_ratio_rgb(a: Color, b: Color) -> Option<f64> {
    let (lum_a, lum_b) = (relative_luminance(a)?, relative_luminance(b)?);
    Some(contrast_ratio_lum(lum_a, lum_b))
}

#[inline]
fn hsl_saturation_rgb(r: u8, g: u8, b: u8) -> f64 {
    let (r, g, b) = (
        f64::from(r) / 255.0,
        f64::from(g) / 255.0,
        f64::from(b) / 255.0,
    );
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    if d <= f64::EPSILON {
        return 0.0;
    }
    let l = f64::midpoint(max, min);
    if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    }
}

#[derive(Clone, Copy, Default)]
struct SectorAccum {
    weight: f64,
    sum_l: f64,
    sum_a: f64,
    sum_b: f64,
}

#[inline]
fn sample_rgba_pixel(img: &DynamicImage, x: u32, y: u32) -> [u8; 4] {
    if let Some(rgba) = img.as_rgba8() {
        rgba.get_pixel(x, y).0
    } else if let Some(rgb) = img.as_rgb8() {
        let p = rgb.get_pixel(x, y).0;
        [p[0], p[1], p[2], 255]
    } else {
        img.get_pixel(x, y).to_rgba().0
    }
}

/// Extracts a perceptual dominant accent color from cover artwork in OKLab/OKLCH space.
///
/// Samples up to `24x36` pixels across the image, skips transparent (`alpha < 128`),
/// deep shadows (`L < 0.25`), near-white highlights (`L > 0.94`), and low-chroma
/// (`C < 0.05`) pixels, bins chromatic pixels into 18 hue sectors (`20°` each) with
/// quadratic chroma weighting (`C²`) so vivid focal colors beat large muted shadows,
/// uses a circular 3-sector window to avoid hue-boundary splitting, and returns the
/// weighted OKLab centroid of the winning hue peak. Returns `None` for monochrome,
/// transparent, all-dark, or all-white images.
#[must_use]
pub fn extract_cover_accent(img: &DynamicImage) -> Option<[u8; 3]> {
    let (width, height) = img.dimensions();
    if width == 0 || height == 0 {
        return None;
    }

    let cols = SAMPLE_GRID_COLS.min(width);
    let rows = SAMPLE_GRID_ROWS.min(height);
    let mut sectors = [SectorAccum::default(); HUE_SECTORS];
    let sector_width = 360.0 / (HUE_SECTORS as f64);

    for row in 0..rows {
        let y = (((u64::from(row) * u64::from(height) + u64::from(height) / 2) / u64::from(rows))
            as u32)
            .min(height - 1);

        for col in 0..cols {
            let x = (((u64::from(col) * u64::from(width) + u64::from(width) / 2) / u64::from(cols))
                as u32)
                .min(width - 1);

            let [r, g, b, a] = sample_rgba_pixel(img, x, y);
            if a < 128 {
                continue;
            }

            let (ok_l, ok_a, ok_b) = srgb_to_oklab([r, g, b]);
            let chroma = ok_a.hypot(ok_b);
            if !(0.25..=0.94).contains(&ok_l) || chroma < 0.05 {
                continue;
            }

            let lightness_weight = (1.0 - (ok_l - 0.65).abs()).max(0.2);
            let weight = chroma * chroma * lightness_weight;
            if weight <= 0.0 {
                continue;
            }

            let hue_deg = ok_b.atan2(ok_a).to_degrees().rem_euclid(360.0);
            let sector = ((hue_deg / sector_width).floor() as usize).min(HUE_SECTORS - 1);

            sectors[sector].weight += weight;
            sectors[sector].sum_l += ok_l * weight;
            sectors[sector].sum_a += ok_a * weight;
            sectors[sector].sum_b += ok_b * weight;
        }
    }

    // Score each sector with a circular 3-bin kernel so focal hues straddling a bin
    // boundary (e.g. orange-gold around 60°) are not split in half.
    let mut best_idx = None;
    let mut best_score = 0.0_f64;
    for i in 0..HUE_SECTORS {
        if sectors[i].weight <= 0.0 {
            continue;
        }
        let prev = (i + HUE_SECTORS - 1) % HUE_SECTORS;
        let next = (i + 1) % HUE_SECTORS;
        let score = sectors[i].weight + 0.5 * sectors[prev].weight + 0.5 * sectors[next].weight;
        if score > best_score {
            best_score = score;
            best_idx = Some(i);
        }
    }

    let peak = best_idx?;
    let prev = (peak + HUE_SECTORS - 1) % HUE_SECTORS;
    let next = (peak + 1) % HUE_SECTORS;

    let total_weight =
        sectors[peak].weight + 0.5 * sectors[prev].weight + 0.5 * sectors[next].weight;
    let sum_l = sectors[peak].sum_l + 0.5 * sectors[prev].sum_l + 0.5 * sectors[next].sum_l;
    let sum_a = sectors[peak].sum_a + 0.5 * sectors[prev].sum_a + 0.5 * sectors[next].sum_a;
    let sum_b = sectors[peak].sum_b + 0.5 * sectors[prev].sum_b + 0.5 * sectors[next].sum_b;

    let inv_weight = 1.0 / total_weight;
    Some(oklab_to_srgb_clamped(
        sum_l * inv_weight,
        sum_a * inv_weight,
        sum_b * inv_weight,
    ))
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct AdaptiveAccentCacheEntry {
    cover_rgb: [u8; 3],
    background: Color,
    surface: Color,
    fallback_accent: Color,
    adapted: Color,
}

thread_local! {
    static LAST_ADAPTIVE_ACCENT: std::cell::Cell<Option<AdaptiveAccentCacheEntry>> =
        const { std::cell::Cell::new(None) };
}

/// Adapts a cover RGB accent to harmonize with `palette` while preserving WCAG contrast
/// and calm TUI saturation, respecting `NO_COLOR`.
#[must_use]
pub fn adaptive_accent(cover_rgb: [u8; 3], palette: ThemePalette) -> Color {
    let no_color = !std::env::var_os("NO_COLOR").unwrap_or_default().is_empty();
    if no_color {
        return palette.accent;
    }

    if let Some(cached) = LAST_ADAPTIVE_ACCENT.with(std::cell::Cell::get)
        && cached.cover_rgb == cover_rgb
        && cached.background == palette.background
        && cached.surface == palette.surface
        && cached.fallback_accent == palette.accent
    {
        return cached.adapted;
    }

    let adapted = adaptive_accent_with_options(cover_rgb, palette, true, false);
    LAST_ADAPTIVE_ACCENT.with(|cell| {
        cell.set(Some(AdaptiveAccentCacheEntry {
            cover_rgb,
            background: palette.background,
            surface: palette.surface,
            fallback_accent: palette.accent,
            adapted,
        }));
    });
    adapted
}

/// Detects whether `COLORFGBG` hints at a light terminal background (ANSI bg index >= 7).
#[must_use]
fn terminal_is_light_bg() -> bool {
    std::env::var("COLORFGBG").is_ok_and(|val| {
        val.rsplit(';')
            .next()
            .and_then(|bg| bg.trim().parse::<u8>().ok())
            .is_some_and(|idx| idx >= 7)
    })
}

/// Adapts a cover RGB accent for transparent/non-RGB themes (such as `terminal`),
/// preserving the exact OKLCH hue as a balanced truecolor `Color::Rgb` so hues like
/// orange, gold, teal, or lavender stay accurate instead of collapsing into 6 ANSI bins.
///
/// Falls back to `fallback` for low-chroma/achromatic colors (`C < 0.035`).
#[must_use]
fn terminal_adaptive_accent(cover_rgb: [u8; 3], fallback: Color) -> Color {
    let (ok_l, ok_a, ok_b) = srgb_to_oklab(cover_rgb);
    let (_, orig_c, hue_rad) = oklab_to_oklch(ok_l, ok_a, ok_b);
    if orig_c < 0.035 {
        return fallback;
    }

    let target_l = if terminal_is_light_bg() { 0.50 } else { 0.74 };
    let mut c = orig_c.clamp(0.07, MAX_ADAPTIVE_CHROMA);
    const C_STEP: f64 = 0.005;

    loop {
        let (l, a, b) = oklch_to_oklab(target_l, c, hue_rad);
        let (lin_r, lin_g, lin_b) = oklab_to_linear_rgb(l, a, b);
        if is_in_srgb_gamut(lin_r, lin_g, lin_b) {
            let r = linear_to_srgb_u8(lin_r);
            let g = linear_to_srgb_u8(lin_g);
            let b = linear_to_srgb_u8(lin_b);
            if hsl_saturation_rgb(r, g, b) <= TERMINAL_MAX_HSL_SATURATION {
                return Color::Rgb(r, g, b);
            }
        }
        if c <= 0.0 {
            return fallback;
        }
        c = (c - C_STEP).max(0.0);
    }
}

/// Pure variant of [`adaptive_accent`] with explicit `enabled` and `no_color` toggles.
///
/// For RGB themes, steps OKLCH chroma `C` downward from `min(C_orig, 0.12)` and searches
/// lightness `L` for an in-gamut sRGB color that simultaneously satisfies:
/// - `hsl_saturation <= 0.44`
/// - `contrast_ratio_rgb(accent, palette.background) >= 4.5`
/// - `contrast_ratio_rgb(accent, palette.surface) >= 3.0`
/// - `contrast_ratio_rgb(palette.background, accent) >= 3.0`
///
/// For transparent/non-RGB themes (such as `terminal` with `Color::Reset` background/surface),
/// preserves the cover's exact OKLCH hue as a balanced truecolor `Color::Rgb` calibrated for
/// dark (or light via `COLORFGBG`) terminal backgrounds.
///
/// Falls back to `palette.accent` when disabled, `no_color` is set, or no `(L, C)` pair
/// satisfies all RGB contrast constraints.
#[must_use]
pub fn adaptive_accent_with_options(
    cover_rgb: [u8; 3],
    palette: ThemePalette,
    enabled: bool,
    no_color: bool,
) -> Color {
    if !enabled || no_color {
        return palette.accent;
    }

    let (Some(lum_bg), Some(lum_surface)) = (
        relative_luminance(palette.background),
        relative_luminance(palette.surface),
    ) else {
        return terminal_adaptive_accent(cover_rgb, palette.accent);
    };

    let (orig_l, orig_a, orig_b) = srgb_to_oklab(cover_rgb);
    let (_, orig_c, hue_rad) = oklab_to_oklch(orig_l, orig_a, orig_b);
    let (sin_h, cos_h) = hue_rad.sin_cos();
    let start_c = orig_c.min(MAX_ADAPTIVE_CHROMA);

    const C_STEP: f64 = 0.005;
    const L_MIN: f64 = 0.10;
    const L_MAX: f64 = 0.98;
    const L_STEP: f64 = 0.005;

    let l_steps = ((L_MAX - L_MIN) / L_STEP).round() as usize;
    let center = ((orig_l - L_MIN) / L_STEP)
        .round()
        .clamp(0.0, l_steps as f64) as usize;
    let max_d = center.max(l_steps - center);

    let check_candidate = |idx: usize, c: f64| -> Option<(f64, Color)> {
        let l = L_MIN + (idx as f64) * L_STEP;
        let ok_a = c * cos_h;
        let ok_b = c * sin_h;
        let (lin_r, lin_g, lin_b) = oklab_to_linear_rgb(l, ok_a, ok_b);
        if !is_in_srgb_gamut(lin_r, lin_g, lin_b) {
            return None;
        }

        let r = linear_to_srgb_u8(lin_r);
        let g = linear_to_srgb_u8(lin_g);
        let b = linear_to_srgb_u8(lin_b);
        if hsl_saturation_rgb(r, g, b) > MAX_HSL_SATURATION {
            return None;
        }

        let lum_cand = 0.2126 * srgb_u8_to_linear(r)
            + 0.7152 * srgb_u8_to_linear(g)
            + 0.0722 * srgb_u8_to_linear(b);
        let bg_contrast = contrast_ratio_lum(lum_cand, lum_bg);
        let surface_contrast = contrast_ratio_lum(lum_cand, lum_surface);
        if bg_contrast >= MIN_BG_CONTRAST
            && surface_contrast >= MIN_SURFACE_CONTRAST
            && bg_contrast >= MIN_ON_ACCENT_CONTRAST
        {
            Some(((l - orig_l).abs(), Color::Rgb(r, g, b)))
        } else {
            None
        }
    };

    let mut c = start_c;
    loop {
        let mut best_for_c: Option<(f64, Color)> = None;

        for d in 0..=max_d {
            if d == 0 {
                best_for_c = check_candidate(center, c);
                if best_for_c.is_some() {
                    break;
                }
                continue;
            }

            if let Some((best_dist, _)) = best_for_c {
                // Both center - d and center + d are strictly farther than best_dist
                // once d * L_STEP - L_STEP / 2 > best_dist.
                if (d as f64 - 0.5) * L_STEP > best_dist {
                    break;
                }
            }

            for idx in [
                center.checked_sub(d),
                (center + d <= l_steps).then_some(center + d),
            ]
            .into_iter()
            .flatten()
            {
                if let Some((dist, candidate)) = check_candidate(idx, c)
                    && best_for_c.is_none_or(|(best_dist, _)| dist < best_dist)
                {
                    best_for_c = Some((dist, candidate));
                }
            }
        }

        if let Some((_, color)) = best_for_c {
            return color;
        }

        if c <= 0.0 {
            break;
        }
        c = (c - C_STEP).max(0.0);
    }

    palette.accent
}

/// Computes an optional RGB color for `OSC 11` terminal background tinting,
/// respecting `NO_COLOR` and `COLORFGBG`.
#[must_use]
pub fn terminal_tint_rgb(
    mode: TerminalTintMode,
    theme_name: &str,
    palette: ThemePalette,
    cover_rgb: Option<[u8; 3]>,
) -> Option<[u8; 3]> {
    let no_color = !std::env::var_os("NO_COLOR").unwrap_or_default().is_empty();
    terminal_tint_rgb_with_options(
        mode,
        theme_name,
        palette,
        cover_rgb,
        no_color,
        terminal_is_light_bg(),
    )
}

/// Computes an optional RGB color for `OSC 11` terminal background tinting with explicit
/// `no_color` and `terminal_light_bg` flags for deterministic testing.
#[must_use]
pub fn terminal_tint_rgb_with_options(
    mode: TerminalTintMode,
    theme_name: &str,
    palette: ThemePalette,
    cover_rgb: Option<[u8; 3]>,
    no_color: bool,
    terminal_light_bg: bool,
) -> Option<[u8; 3]> {
    if mode == TerminalTintMode::Off || no_color {
        return None;
    }

    let base_rgb = match palette.background {
        Color::Rgb(r, g, b) => Some([r, g, b]),
        _ => match ThemePalette::from_name(theme_name).background {
            Color::Rgb(r, g, b) => Some([r, g, b]),
            _ => None,
        },
    };

    if mode == TerminalTintMode::Theme {
        return base_rgb;
    }

    let Some(cover) = cover_rgb else {
        return base_rgb;
    };

    let (orig_l, orig_a, orig_b) = srgb_to_oklab(cover);
    let (_, cover_c, hue_rad) = oklab_to_oklch(orig_l, orig_a, orig_b);
    if cover_c < 0.035 {
        return base_rgb;
    }

    if let Some(base) = base_rgb {
        Some(tint_over_base_rgb(base, palette.text, cover_c, hue_rad))
    } else {
        tint_for_terminal_bg(cover_c, hue_rad, terminal_light_bg)
    }
}

fn cover_tint_chroma(cover_c: f64, is_light_bg: bool) -> f64 {
    let max_c = if is_light_bg {
        COVER_TINT_LIGHT_CHROMA
    } else {
        COVER_TINT_DARK_CHROMA
    };
    (cover_c * COVER_TINT_CHROMA_SCALE).clamp(COVER_TINT_MIN_CHROMA, max_c)
}

fn tint_over_base_rgb(base: [u8; 3], text_color: Color, cover_c: f64, hue_rad: f64) -> [u8; 3] {
    let (base_l, base_a, base_b) = srgb_to_oklab(base);
    let target_c = cover_tint_chroma(cover_c, base_l > 0.65);
    let (_, hue_a, hue_b) = oklch_to_oklab(base_l, target_c, hue_rad);

    let min_text_contrast = if matches!(text_color, Color::Rgb(_, _, _)) {
        contrast_ratio_rgb(text_color, Color::Rgb(base[0], base[1], base[2]))
            .map_or(MIN_TINT_TEXT_CONTRAST, |c| c.min(MIN_TINT_TEXT_CONTRAST))
    } else {
        MIN_TINT_TEXT_CONTRAST
    };

    let mut blend = COVER_TINT_BLEND;
    while blend > 0.0 {
        let cand_a = base_a + (hue_a - base_a) * blend;
        let cand_b = base_b + (hue_b - base_b) * blend;
        let (lin_r, lin_g, lin_b) = oklab_to_linear_rgb(base_l, cand_a, cand_b);
        if is_in_srgb_gamut(lin_r, lin_g, lin_b) {
            let rgb = [
                linear_to_srgb_u8(lin_r),
                linear_to_srgb_u8(lin_g),
                linear_to_srgb_u8(lin_b),
            ];
            let text_ok = !matches!(text_color, Color::Rgb(_, _, _))
                || contrast_ratio_rgb(text_color, Color::Rgb(rgb[0], rgb[1], rgb[2]))
                    .is_some_and(|ratio| ratio >= min_text_contrast);
            if text_ok {
                return rgb;
            }
        }
        blend -= 0.08;
    }

    base
}

fn tint_for_terminal_bg(cover_c: f64, hue_rad: f64, terminal_light_bg: bool) -> Option<[u8; 3]> {
    let target_l = if terminal_light_bg {
        TERMINAL_LIGHT_TINT_L
    } else {
        TERMINAL_DARK_TINT_L
    };
    let mut c = cover_tint_chroma(cover_c, terminal_light_bg);
    while c > 0.0 {
        let (l, a, b) = oklch_to_oklab(target_l, c, hue_rad);
        let (lin_r, lin_g, lin_b) = oklab_to_linear_rgb(l, a, b);
        if is_in_srgb_gamut(lin_r, lin_g, lin_b) {
            return Some([
                linear_to_srgb_u8(lin_r),
                linear_to_srgb_u8(lin_g),
                linear_to_srgb_u8(lin_b),
            ]);
        }
        c = (c - 0.004).max(0.0);
    }
    None
}

#[cfg(test)]
mod tests {
    use image::{ImageBuffer, Rgba, RgbaImage};

    use super::*;

    const RGB_THEMES: &[&str] = &[
        "anilist",
        "catppuccin-mocha",
        "tokyo-night",
        "nord",
        "gruvbox",
        "dracula",
    ];

    const EXTREME_COVERS: &[([u8; 3], &str)] = &[
        ([255, 0, 0], "neon_red"),
        ([0, 16, 64], "dark_navy"),
        ([255, 250, 120], "pastel_yellow"),
        ([0, 255, 255], "bright_cyan"),
        ([0, 255, 0], "pure_green"),
        ([255, 0, 255], "magenta"),
    ];

    fn solid_rgba_image(width: u32, height: u32, pixel: [u8; 4]) -> DynamicImage {
        let buf: RgbaImage = ImageBuffer::from_pixel(width, height, Rgba(pixel));
        DynamicImage::ImageRgba8(buf)
    }

    #[test]
    fn oklab_oklch_roundtrip_is_accurate_within_one_channel_step() {
        let samples = [
            [0, 0, 0],
            [255, 255, 255],
            [128, 128, 128],
            [255, 0, 0],
            [0, 255, 0],
            [0, 0, 255],
            [255, 255, 0],
            [0, 255, 255],
            [255, 0, 255],
            [105, 166, 198],
            [191, 134, 88],
            [30, 30, 46],
            [248, 248, 242],
        ];

        for rgb in samples {
            let (l, a, b) = srgb_to_oklab(rgb);
            let (lch_l, c, h) = oklab_to_oklch(l, a, b);
            let (rt_l, rt_a, rt_b) = oklch_to_oklab(lch_l, c, h);
            let out = oklab_to_srgb_clamped(rt_l, rt_a, rt_b);

            for ch in 0..3 {
                assert!(
                    rgb[ch].abs_diff(out[ch]) <= 1,
                    "roundtrip delta > 1 for {rgb:?} -> {out:?}"
                );
            }
        }
    }

    #[test]
    fn extract_cover_accent_returns_none_for_monochrome_transparent_dark_and_white() {
        let transparent = solid_rgba_image(64, 96, [255, 0, 128, 0]);
        let half_transparent = solid_rgba_image(64, 96, [255, 0, 128, 127]);
        let pure_black = solid_rgba_image(64, 96, [0, 0, 0, 255]);
        let near_black = solid_rgba_image(64, 96, [12, 6, 8, 255]);
        let pure_white = solid_rgba_image(64, 96, [255, 255, 255, 255]);
        let near_white = solid_rgba_image(64, 96, [250, 248, 252, 255]);
        let dull_gray = solid_rgba_image(64, 96, [128, 129, 127, 255]);

        assert_eq!(extract_cover_accent(&transparent), None);
        assert_eq!(extract_cover_accent(&half_transparent), None);
        assert_eq!(extract_cover_accent(&pure_black), None);
        assert_eq!(extract_cover_accent(&near_black), None);
        assert_eq!(extract_cover_accent(&pure_white), None);
        assert_eq!(extract_cover_accent(&near_white), None);
        assert_eq!(extract_cover_accent(&dull_gray), None);
    }

    #[test]
    fn extract_cover_accent_extracts_dominant_vivid_hue() {
        // Mostly vivid cobalt blue with a small muted corner patch.
        let mut img: RgbaImage = ImageBuffer::from_pixel(96, 144, Rgba([40, 120, 235, 255]));
        for y in 0..20 {
            for x in 0..20 {
                img.put_pixel(x, y, Rgba([190, 90, 80, 255]));
            }
        }

        let extracted = extract_cover_accent(&DynamicImage::ImageRgba8(img))
            .expect("vivid cover should yield an accent");
        assert!(
            extracted[2] > extracted[0] && extracted[2] > extracted[1],
            "expected blue-dominant accent, got {extracted:?}"
        );
    }

    #[test]
    fn extract_cover_accent_prefers_vivid_orange_focal_over_large_muted_mauve_shadows() {
        // Models posters like Vinland Saga S2: ~70% dark muted mauve shadows surrounding
        // a vivid golden-orange focal region that spans the 60° hue boundary.
        let mut img: RgbaImage = ImageBuffer::from_pixel(96, 144, Rgba([78, 56, 68, 255]));
        for y in 24..128 {
            for x in 32..64 {
                let pixel = if (x + y) % 2 == 0 {
                    Rgba([235, 135, 35, 255]) // fiery orange (~55°)
                } else {
                    Rgba([245, 185, 55, 255]) // golden yellow-orange (~78°)
                };
                img.put_pixel(x, y, pixel);
            }
        }

        let extracted = extract_cover_accent(&DynamicImage::ImageRgba8(img))
            .expect("vivid orange focal region should yield an accent");
        assert!(
            extracted[0] > extracted[1] && extracted[1] > extracted[2],
            "expected warm orange (r > g > b), not mauve/pink, got {extracted:?}"
        );
    }

    #[test]
    fn adaptive_accent_satisfies_wcag_and_saturation_across_all_rgb_themes_and_extreme_covers() {
        for &theme in RGB_THEMES {
            let palette = ThemePalette::from_name(theme);
            for &(cover_rgb, cover_name) in EXTREME_COVERS {
                let adapted = adaptive_accent_with_options(cover_rgb, palette, true, false);
                let Color::Rgb(r, g, b) = adapted else {
                    panic!(
                        "{theme}/{cover_name}: adapted accent must be Color::Rgb, got {adapted:?}"
                    );
                };

                let sat = hsl_saturation_rgb(r, g, b);
                let bg_contrast = contrast_ratio_rgb(adapted, palette.background)
                    .expect("RGB background contrast");
                let surface_contrast =
                    contrast_ratio_rgb(adapted, palette.surface).expect("RGB surface contrast");
                let on_accent_contrast = contrast_ratio_rgb(palette.background, adapted)
                    .expect("RGB on-accent contrast");

                assert!(
                    sat <= MAX_HSL_SATURATION,
                    "{theme}/{cover_name}: saturation {sat:.3} > {MAX_HSL_SATURATION} ({adapted:?})"
                );
                assert!(
                    bg_contrast >= MIN_BG_CONTRAST,
                    "{theme}/{cover_name}: bg contrast {bg_contrast:.2} < {MIN_BG_CONTRAST} ({adapted:?})"
                );
                assert!(
                    surface_contrast >= MIN_SURFACE_CONTRAST,
                    "{theme}/{cover_name}: surface contrast {surface_contrast:.2} < {MIN_SURFACE_CONTRAST} ({adapted:?})"
                );
                assert!(
                    on_accent_contrast >= MIN_ON_ACCENT_CONTRAST,
                    "{theme}/{cover_name}: on-accent contrast {on_accent_contrast:.2} < {MIN_ON_ACCENT_CONTRAST} ({adapted:?})"
                );
            }
        }
    }

    #[test]
    fn adaptive_accent_respects_disabled_no_color_terminal_and_impossible_fallback() {
        let anilist = ThemePalette::from_name("anilist");
        let terminal = ThemePalette::from_name("terminal");

        assert_eq!(
            adaptive_accent_with_options([255, 0, 0], anilist, false, false),
            anilist.accent
        );
        assert_eq!(
            adaptive_accent_with_options([255, 0, 0], anilist, true, true),
            anilist.accent
        );
        assert_eq!(
            adaptive_accent_with_options([255, 0, 0], terminal, false, false),
            terminal.accent
        );
        assert_eq!(
            adaptive_accent_with_options([255, 0, 0], terminal, true, true),
            terminal.accent
        );
        // Terminal theme preserves exact OKLCH hue as balanced truecolor RGB (e.g. orange stays warm orange)
        // within TERMINAL_MAX_HSL_SATURATION across all vivid covers, and falls back for monochrome covers.
        let orange = adaptive_accent_with_options([235, 145, 45], terminal, true, false);
        match orange {
            Color::Rgb(r, g, b) => {
                assert!(
                    r > g && g > b,
                    "expected warm orange (r > g > b) on terminal theme, got rgb({r}, {g}, {b})"
                );
            },
            other => panic!("expected Color::Rgb for terminal adaptive accent, got {other:?}"),
        }
        for &(cover_rgb, cover_name) in EXTREME_COVERS {
            let adapted = adaptive_accent_with_options(cover_rgb, terminal, true, false);
            let Color::Rgb(r, g, b) = adapted else {
                panic!("terminal/{cover_name}: expected Color::Rgb, got {adapted:?}");
            };
            let sat = hsl_saturation_rgb(r, g, b);
            assert!(
                sat <= TERMINAL_MAX_HSL_SATURATION,
                "terminal/{cover_name}: saturation {sat:.3} > {TERMINAL_MAX_HSL_SATURATION}"
            );
        }
        assert_eq!(
            adaptive_accent_with_options([128, 128, 128], terminal, true, false),
            terminal.accent
        );

        // Background #737373 (lum ~ 0.168) + bright surface #ffffff cannot simultaneously
        // satisfy 4.5:1 vs background and 3.0:1 vs surface -> clean fallback.
        let impossible = ThemePalette {
            background: Color::Rgb(115, 115, 115),
            surface: Color::Rgb(255, 255, 255),
            ..anilist
        };
        assert_eq!(
            adaptive_accent_with_options([255, 0, 0], impossible, true, false),
            impossible.accent
        );

        // Non-RGB colors return None from contrast_ratio_rgb.
        assert_eq!(contrast_ratio_rgb(Color::Reset, anilist.background), None);
        assert_eq!(contrast_ratio_rgb(anilist.accent, Color::Cyan), None);
    }

    #[test]
    fn terminal_tint_respects_modes_no_color_wcag_and_terminal_theme() {
        let tokyo = ThemePalette::from_name("tokyo-night");
        let Color::Rgb(tr, tg, tb) = tokyo.background else {
            panic!("tokyo-night background must be RGB");
        };

        assert_eq!(
            terminal_tint_rgb_with_options(
                TerminalTintMode::Off,
                "tokyo-night",
                tokyo,
                Some([255, 0, 0]),
                false,
                false
            ),
            None
        );
        assert_eq!(
            terminal_tint_rgb_with_options(
                TerminalTintMode::Theme,
                "tokyo-night",
                tokyo,
                Some([255, 0, 0]),
                true,
                false
            ),
            None
        );
        assert_eq!(
            terminal_tint_rgb_with_options(
                TerminalTintMode::Cover,
                "tokyo-night",
                tokyo,
                Some([255, 0, 0]),
                true,
                false
            ),
            None
        );

        // Theme mode uses active palette background, falling back to theme base when background is transparent.
        assert_eq!(
            terminal_tint_rgb_with_options(
                TerminalTintMode::Theme,
                "tokyo-night",
                tokyo,
                None,
                false,
                false
            ),
            Some([tr, tg, tb])
        );
        let transparent_tokyo = ThemePalette {
            background: Color::Reset,
            ..tokyo
        };
        assert_eq!(
            terminal_tint_rgb_with_options(
                TerminalTintMode::Theme,
                "tokyo-night",
                transparent_tokyo,
                None,
                false,
                false
            ),
            Some([tr, tg, tb])
        );

        // Terminal theme has no RGB background of its own -> None in Theme mode.
        let terminal = ThemePalette::from_name("terminal");
        assert_eq!(
            terminal_tint_rgb_with_options(
                TerminalTintMode::Theme,
                "terminal",
                terminal,
                None,
                false,
                false
            ),
            None
        );

        // Cover mode across all RGB themes + extreme covers maintains >= 4.5:1 text contrast and shifts hue.
        for &theme in RGB_THEMES {
            let palette = ThemePalette::from_name(theme);
            let Color::Rgb(br, bg, bb) = palette.background else {
                panic!("{theme} background must be RGB");
            };
            assert_eq!(
                terminal_tint_rgb_with_options(
                    TerminalTintMode::Cover,
                    theme,
                    palette,
                    Some([128, 128, 128]),
                    false,
                    false
                ),
                Some([br, bg, bb])
            );
            for &(cover_rgb, cover_name) in EXTREME_COVERS {
                let tinted = terminal_tint_rgb_with_options(
                    TerminalTintMode::Cover,
                    theme,
                    palette,
                    Some(cover_rgb),
                    false,
                    false,
                )
                .expect("cover tint should return RGB");
                let ratio =
                    contrast_ratio_rgb(palette.text, Color::Rgb(tinted[0], tinted[1], tinted[2]))
                        .expect("RGB contrast");
                assert!(
                    ratio >= MIN_TINT_TEXT_CONTRAST,
                    "{theme}/{cover_name}: text contrast {ratio:.2} < {MIN_TINT_TEXT_CONTRAST}"
                );
                assert_ne!(
                    tinted,
                    [br, bg, bb],
                    "{theme}/{cover_name}: expected cover tint to shift background hue"
                );
            }
        }

        // Terminal theme in Cover mode synthesizes subtle dark/light background tint.
        let dark_term = terminal_tint_rgb_with_options(
            TerminalTintMode::Cover,
            "terminal",
            terminal,
            Some([235, 135, 35]),
            false,
            false,
        )
        .expect("dark terminal cover tint");
        let light_term = terminal_tint_rgb_with_options(
            TerminalTintMode::Cover,
            "terminal",
            terminal,
            Some([235, 135, 35]),
            false,
            true,
        )
        .expect("light terminal cover tint");
        assert!(dark_term[0] > dark_term[2] && dark_term[0] < 90);
        assert!(light_term[0] > 200 && light_term[1] > 200);
    }

    #[test]
    fn adaptive_accent_cache_updates_on_cover_and_palette_changes() {
        let nord = ThemePalette::from_name("nord");
        let dracula = ThemePalette::from_name("dracula");

        let a1 = adaptive_accent([228, 74, 118], nord);
        let a2 = adaptive_accent([228, 74, 118], nord);
        assert_eq!(a1, a2);
        assert_eq!(
            a1,
            adaptive_accent_with_options([228, 74, 118], nord, true, false)
        );

        let b1 = adaptive_accent([45, 190, 120], nord);
        assert_eq!(
            b1,
            adaptive_accent_with_options([45, 190, 120], nord, true, false)
        );
        assert_ne!(a1, b1);

        let c1 = adaptive_accent([45, 190, 120], dracula);
        assert_eq!(
            c1,
            adaptive_accent_with_options([45, 190, 120], dracula, true, false)
        );
    }
}
