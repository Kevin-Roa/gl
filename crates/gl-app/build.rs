//! Embeds the Windows icon and version info into the exe. Skipped on other targets, and non-fatal if
//! the resource compiler is unavailable (the exe just has no icon).
fn main() {
    println!("cargo:rerun-if-changed=../../assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(windows)]
    {
        if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
            let mut res = winresource::WindowsResource::new();
            res.set_icon("../../assets/icon.ico");
            res.set("ProductName", "gl");
            res.set("FileDescription", "gl game launcher");
            res.set("LegalCopyright", "GPL-3.0-or-later");
            if let Err(e) = res.compile() {
                println!("cargo:warning=could not embed the Windows icon: {e}");
            }
        }
    }
}
