//! Embeds the icon and version info in the Windows exe, so Explorer, the
//! taskbar pin and shortcuts show the app icon even when it isn't running.
//! The icon is `assets/icon.ico`; regenerate it from `assets/icon.png` if that
//! changes (any tool that writes a multi-size .ico, 16 to 256 px).

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    // The version info comes from Cargo.toml's version: re-embed when it changes.
    println!("cargo:rerun-if-changed=Cargo.toml");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/icon.ico")
        .set("ProductName", "dropflash")
        .set("FileDescription", "dropflash: STM32 programmer GUI")
        .set("CompanyName", "Dakota McGilton")
        .set("LegalCopyright", "Dakota McGilton");
    // A missing Windows SDK (rc.exe) shouldn't stop the build: the exe just
    // gets the generic icon.
    if let Err(e) = res.compile() {
        println!("cargo:warning=icon/version resource not embedded: {e}");
    }
}
