//! The icon and version information, as trunk-pro's build.rs.
fn main() {
    println!("cargo:rerun-if-changed=../../packaging/icons/trunk-pro.ico");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../packaging/icons/trunk-pro.ico");
        res.set("ProductName", "Trunk Recorder Pro");
        res.set("FileDescription", "Trunk Recorder Pro launcher");
        res.set("LegalCopyright", "GPL-3.0-or-later");
        if let Err(e) = res.compile() {
            println!("cargo:warning=no Windows resources (icon, version info): {e}");
        }
    }
}
