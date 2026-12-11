//! On Windows, gives prune.exe its icon and version info, which Explorer, Settings > Apps and the
//! install script read. The version is the root Cargo.toml's, which `scripts/release-version.sh`
//! writes for a release.

fn main() {
    println!("cargo:rerun-if-changed=assets/prune.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon("assets/prune.ico")
        .set("ProductName", "Prune")
        .set("FileDescription", "Prune")
        .set("CompanyName", "Prune")
        .set("LegalCopyright", "MIT License. Not affiliated with Google or YouTube.")
        .set("OriginalFilename", "prune.exe")
        .set("ProductVersion", &version)
        .set("FileVersion", &version);
    if let Err(error) = resource.compile() {
        println!("cargo:warning=The icon and version info weren't embedded: {error}");
    }
}
