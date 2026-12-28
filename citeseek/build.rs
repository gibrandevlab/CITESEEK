// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use std::io::Cursor;
use std::path::PathBuf;

const ENGINE_SIGNATURE: &str = "gibrandevlab-citeseek-agpl3-2026";
const ICON_SIZES: [u32; 4] = [16, 32, 48, 256];

fn find_logo() -> PathBuf {
    let candidates = [
        PathBuf::from("static/assets/logo.webp"),
        PathBuf::from("assets/logo.webp"),
        PathBuf::from("static/assets/logo.png"),
        PathBuf::from("assets/logo.png"),
    ];
    candidates
        .iter()
        .find(|path| path.is_file())
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "logo CiteSeek tidak ditemukan; periksa salah satu dari: {}",
                candidates
                    .iter()
                    .map(|path| path.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
}

fn encode_png(image: &image::DynamicImage) -> Vec<u8> {
    let mut bytes = Vec::new();
    image
        .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
        .expect("gagal mengonversi logo menjadi PNG untuk ikon");
    bytes
}

/// Encode a 32-bit BMP/DIB frame for the smaller icon sizes. Keeping 16-48 px
/// frames as DIBs (and only the 256 px frame as PNG) matches the classic ICO
/// layout Windows and the shell expect.
fn encode_dib(image: &image::RgbaImage) -> Vec<u8> {
    let (width, height) = image.dimensions();
    let row_bytes = width as usize * 4;
    let mask_row_bytes = (width as usize).div_ceil(32) * 4;
    let mut out = Vec::with_capacity(
        40 + row_bytes * height as usize + mask_row_bytes * height as usize,
    );
    out.extend_from_slice(&40u32.to_le_bytes()); // BITMAPINFOHEADER size
    out.extend_from_slice(&(width as i32).to_le_bytes());
    out.extend_from_slice(&((height as i32) * 2).to_le_bytes()); // XOR + AND mask
    out.extend_from_slice(&1u16.to_le_bytes()); // planes
    out.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
    out.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    out.extend_from_slice(&((row_bytes * height as usize) as u32).to_le_bytes());
    out.extend_from_slice(&[0; 16]); // resolution + palette fields
    for y in (0..height).rev() {
        for x in 0..width {
            let pixel = image.get_pixel(x, y);
            out.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
        }
    }
    out.resize(out.len() + mask_row_bytes * height as usize, 0);
    out
}

fn build_ico(logo_path: &PathBuf) -> Vec<u8> {
    let source = image::open(logo_path)
        .unwrap_or_else(|err| panic!("{} bukan PNG yang valid: {err}", logo_path.display()));
    let frames: Vec<(u32, Vec<u8>)> = ICON_SIZES
        .iter()
        .map(|&size| {
            let resized = source.resize(size, size, image::imageops::FilterType::Lanczos3);
            let data = if size >= 256 {
                encode_png(&resized)
            } else {
                encode_dib(&resized.to_rgba8())
            };
            (size, data)
        })
        .collect();

    let mut icon = Vec::new();
    icon.extend_from_slice(&0u16.to_le_bytes()); // reserved
    icon.extend_from_slice(&1u16.to_le_bytes()); // type: icon
    icon.extend_from_slice(&(frames.len() as u16).to_le_bytes());

    let mut offset = 6u32 + 16u32 * frames.len() as u32;
    for (size, data) in &frames {
        let dimension = if *size >= 256 { 0 } else { *size as u8 };
        icon.push(dimension);
        icon.push(dimension);
        icon.push(0); // color count
        icon.push(0); // reserved
        icon.extend_from_slice(&1u16.to_le_bytes()); // planes
        icon.extend_from_slice(&32u16.to_le_bytes()); // bit count
        icon.extend_from_slice(&(data.len() as u32).to_le_bytes());
        icon.extend_from_slice(&offset.to_le_bytes());
        offset += data.len() as u32;
    }
    for (_, data) in &frames {
        icon.extend_from_slice(data);
    }
    icon
}

fn main() {
    println!("cargo:rerun-if-changed=static/assets/banner.webp");
    println!("cargo:rustc-env=CITESEEK_ENGINE_SIGNATURE={ENGINE_SIGNATURE}");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    // Only embed the Windows icon/version resource for the standalone binary
    // (`cargo build --release --features embed-static`). When this crate is
    // linked into src-tauri, tauri-winres already contributes a resource.lib;
    // a second one from winres makes CVTRES fail with CVT1100 (duplicate
    // VERSION resource) and LNK1123.
    if std::env::var_os("CARGO_FEATURE_EMBED_STATIC").is_none() {
        return;
    }

    let logo_path = find_logo();
    println!("cargo:rerun-if-changed={}", logo_path.display());
    let icon = build_ico(&logo_path);

    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR is set"));
    let icon_path = out.join("citeseek.ico");
    std::fs::write(&icon_path, &icon)
        .unwrap_or_else(|err| panic!("gagal menulis ikon {}: {err}", icon_path.display()));

    winres::WindowsResource::new()
        .set_icon(icon_path.to_str().expect("path ikon harus UTF-8"))
        .compile()
        .expect("gagal menyematkan ikon CiteSeek ke binary Windows");

    // On the GNU toolchain winres puts the resource into a static archive.
    // The linker does not pull archive members that export no symbols, so the
    // icon would be dropped silently. Link the resource object directly.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") {
        let resource_object = out.join("resource.o");
        assert!(
            resource_object.is_file(),
            "resource object {} tidak dihasilkan oleh windres",
            resource_object.display()
        );
        println!("cargo:rustc-link-arg-bins={}", resource_object.display());
    }
}
