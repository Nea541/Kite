fn main() {
    println!("cargo:rerun-if-changed=assets/kite.ico");
    println!("cargo:rerun-if-env-changed=KITE_RELEASE_TAG");

    let package_version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let build_version = std::env::var("KITE_RELEASE_TAG")
        .ok()
        .map(|tag| tag.trim().trim_start_matches(['v', 'V']).to_string())
        .filter(|version| !version.is_empty())
        .unwrap_or_else(|| package_version.clone());
    let build_channel = if build_version.contains('-') {
        "preview"
    } else {
        "stable"
    };
    println!("cargo:rustc-env=KITE_BUILD_VERSION={build_version}");
    println!("cargo:rustc-env=KITE_BUILD_CHANNEL={build_channel}");

    #[cfg(target_os = "windows")]
    {
        if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
            let mut resource = winresource::WindowsResource::new();
            resource.set_icon("assets/kite.ico");
            resource.set("ProductName", "Kite");
            resource.set("FileDescription", "Kite File Manager");
            resource.set("CompanyName", "Kite contributors");
            resource.set("LegalCopyright", "Copyright (c) 2026 Kite contributors");
            resource
                .compile()
                .expect("failed to compile Windows resources");
        }
    }
}
