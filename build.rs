use std::{env, fs::File, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=assets/app_icon_1024.png");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    if let Err(err) = build_windows_resources() {
        panic!("failed to build Windows resources: {err}");
    }

    // Windows: increase default stack size to 16 MB to prevent stack overflow
    // when rendering deeply nested GPUI element trees (e.g. Settings page).
    println!("cargo:rustc-link-arg=/STACK:16777216");
}

fn build_windows_resources() -> Result<(), Box<dyn std::error::Error>> {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?);
    let out_dir = PathBuf::from(env::var("OUT_DIR")?);
    let src_png = manifest_dir.join("assets/app_icon_1024.png");
    let out_ico = out_dir.join("videounbox.ico");

    let image = image::open(&src_png)?.into_rgba8();
    let mut icon_dir = ico::IconDir::new(ico::ResourceType::Icon);

    for size in [16, 24, 32, 48, 64, 128, 256] {
        let resized =
            image::imageops::resize(&image, size, size, image::imageops::FilterType::Lanczos3);
        let icon = ico::IconImage::from_rgba_data(size, size, resized.into_raw());
        icon_dir.add_entry(ico::IconDirEntry::encode(&icon)?);
    }

    let mut file = File::create(&out_ico)?;
    icon_dir.write(&mut file)?;

    let mut res = winresource::WindowsResource::new();
    res.set_icon(out_ico.to_string_lossy().as_ref());
    res.set("ProductName", "VideoUnbox");
    res.set("FileDescription", "VideoUnbox");
    res.set("OriginalFilename", "VideoUnbox.exe");
    res.compile()?;

    Ok(())
}
