// Embeds Windows version-info (Author / Copyright / Description) into the .exe,
// visible under right-click -> Properties -> Details. Only runs when building
// for Windows; if the resource compiler isn't available it warns instead of
// failing the build.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set("ProductName", "thaikeyfix");
    res.set("FileDescription", "thaikeyfix - Thai <-> English keyboard layout fixer");
    res.set("CompanyName", "nitichote@dev");
    res.set("LegalCopyright", "(c) nitichote@dev");
    res.set("OriginalFilename", "thaikeyfix.exe");
    if let Err(e) = res.compile() {
        println!("cargo:warning=could not embed version info: {e}");
    }
}
