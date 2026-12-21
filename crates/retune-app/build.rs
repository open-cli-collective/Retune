fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=src/artwork/thumbnail.c");
        cc::Build::new()
            .file("src/artwork/thumbnail.c")
            .compile("retune_thumbnail");
        for framework in ["ImageIO", "CoreGraphics", "CoreFoundation"] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    }
}
