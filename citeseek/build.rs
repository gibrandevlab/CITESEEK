// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use std::io::Write;
use std::path::PathBuf;

const ENGINE_SIGNATURE: &str = "gibrandevlab-citeseek-agpl3-2026";

fn main() {
    println!("cargo:rerun-if-changed=static/assets/logo.png");
    println!("cargo:rerun-if-changed=static/assets/banner.png");
    println!("cargo:rustc-env=CITESEEK_ENGINE_SIGNATURE={ENGINE_SIGNATURE}");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let image = image::open("static/assets/logo.png")
        .expect("static/assets/logo.png must be a valid PNG")
        .resize(256, 256, image::imageops::FilterType::Lanczos3)
        .to_rgba8();
    let (width, height) = image.dimensions();

    let mut icon = Vec::new();
    icon.extend_from_slice(&0u16.to_le_bytes());
    icon.extend_from_slice(&1u16.to_le_bytes());
    icon.extend_from_slice(&1u16.to_le_bytes());
    icon.push(if width == 256 { 0 } else { width as u8 });
    icon.push(if height == 256 { 0 } else { height as u8 });
    icon.extend_from_slice(&[0, 0]);
    icon.extend_from_slice(&1u16.to_le_bytes());
    icon.extend_from_slice(&32u16.to_le_bytes());

    let row_bytes = width as usize * 4;
    let mask_row_bytes = (width as usize).div_ceil(32) * 4;
    let image_bytes = 40 + row_bytes * height as usize + mask_row_bytes * height as usize;
    icon.extend_from_slice(&(image_bytes as u32).to_le_bytes());
    icon.extend_from_slice(&22u32.to_le_bytes());
    icon.extend_from_slice(&40u32.to_le_bytes());
    icon.extend_from_slice(&(width as i32).to_le_bytes());
    icon.extend_from_slice(&((height as i32) * 2).to_le_bytes());
    icon.extend_from_slice(&1u16.to_le_bytes());
    icon.extend_from_slice(&32u16.to_le_bytes());
    icon.extend_from_slice(&0u32.to_le_bytes());
    icon.extend_from_slice(&((row_bytes * height as usize) as u32).to_le_bytes());
    icon.extend_from_slice(&[0; 16]);

    for y in (0..height).rev() {
        for x in 0..width {
            let pixel = image.get_pixel(x, y);
            icon.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
        }
    }
    icon.resize(icon.len() + mask_row_bytes * height as usize, 0);

    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR is set"));
    let icon_path = out.join("citeseek.ico");
    std::fs::File::create(&icon_path)
        .and_then(|mut file| file.write_all(&icon))
        .expect("write generated Windows icon");

    winres::WindowsResource::new()
        .set_icon(icon_path.to_str().expect("icon path is UTF-8"))
        .compile()
        .expect("embed CiteSeek application icon");
}
