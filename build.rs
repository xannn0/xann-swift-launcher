use base64::Engine as _;
use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=assets/swift-icon.png.b64");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let encoded = include_str!("assets/swift-icon.png.b64").trim();
    let png = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .expect("embedded Swift Launcher icon must be valid base64");
    let image = image::load_from_memory(&png)
        .expect("embedded Swift Launcher icon must be a valid PNG")
        .to_rgba8();
    let (width, height) = image.dimensions();

    let icon_image = ico::IconImage::from_rgba_data(width, height, image.into_raw());
    let entry = ico::IconDirEntry::encode(&icon_image)
        .expect("could not encode Swift Launcher Windows icon");
    let mut icon_dir = ico::IconDir::new(ico::ResourceType::Icon);
    icon_dir.add_entry(entry);

    let mut icon_bytes = Vec::new();
    icon_dir.write(&mut icon_bytes)
        .expect("could not write Swift Launcher Windows icon");

    let out_icon = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"))
        .join("swift-launcher.ico");
    fs::write(&out_icon, &icon_bytes).expect("could not write generated icon");
    fs::write("assets/swift-launcher.ico", &icon_bytes)
        .expect("could not write installer icon");

    winres::WindowsResource::new()
        .set_icon(out_icon.to_str().expect("icon path is valid UTF-8"))
        .compile()
        .expect("could not embed Swift Launcher icon into the Windows executable");
}
