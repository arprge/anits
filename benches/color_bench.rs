use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use image::{DynamicImage, ImageBuffer, Rgba, RgbaImage};

use anits::color::{adaptive_accent_with_options, extract_cover_accent};
use anits::config::ThemePalette;

fn synthetic_cover_image(width: u32, height: u32) -> DynamicImage {
    let mut img: RgbaImage = ImageBuffer::new(width, height);
    for (x, y, pixel) in img.enumerate_pixels_mut() {
        // Multi-band anime-cover-like gradients with dark shadows, sky highlights, and vivid focal colors.
        let r = ((x * 255) / width.max(1)) as u8;
        let g = ((y * 180) / height.max(1)) as u8;
        let b = (((x + y) * 255) / (width + height).max(1)) as u8;
        *pixel = Rgba([r, g, b, 255]);
    }
    DynamicImage::ImageRgba8(img)
}

fn bench_extract_cover_accent(c: &mut Criterion) {
    let cover = synthetic_cover_image(460, 650);
    c.bench_function("color/extract_cover_accent_460x650", |b| {
        b.iter(|| extract_cover_accent(black_box(&cover)));
    });
}

fn bench_adaptive_accent(c: &mut Criterion) {
    let themes = [
        ("anilist", ThemePalette::from_name("anilist")),
        (
            "catppuccin-mocha",
            ThemePalette::from_name("catppuccin-mocha"),
        ),
        ("tokyo-night", ThemePalette::from_name("tokyo-night")),
        ("nord", ThemePalette::from_name("nord")),
        ("gruvbox", ThemePalette::from_name("gruvbox")),
        ("dracula", ThemePalette::from_name("dracula")),
    ];
    let cover_rgb = [228, 74, 118];

    let mut group = c.benchmark_group("color/adaptive_accent");
    for (name, palette) in themes {
        group.bench_function(name, |b| {
            b.iter(|| {
                adaptive_accent_with_options(black_box(cover_rgb), black_box(palette), true, false)
            });
        });
    }
    group.finish();
}

criterion_group!(benches, bench_extract_cover_accent, bench_adaptive_accent);
criterion_main!(benches);
