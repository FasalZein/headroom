//! Prints the MSI ProductVersion for a release version (scripts/package-windows.sh).
fn main() {
    let arg = std::env::args()
        .nth(1)
        .unwrap_or_else(|| panic!("usage: msi_version <version>"));
    let v = headroom_core::update::Version::parse(&arg).unwrap_or_else(|| panic!("{arg:?} is not a version"));
    let m = headroom_core::update::msi_version(&v)
        .unwrap_or_else(|| panic!("{v} has no MSI version (alpha.N, beta.N, rc.N or a release)"));
    println!("{m}");
}
