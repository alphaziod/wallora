//! Dumps one file of a `.pkg` as raw bytes to stdout: `pkgraw FILE.pkg path`.
use std::io::Write;
fn main() {
    let mut a = std::env::args().skip(1);
    let pkg_path = a.next().unwrap();
    let name = a.next().unwrap();
    let pkg = wallora_formats::pkg::Package::open(&pkg_path).unwrap();
    let d = pkg.get(&name).unwrap_or_else(|| panic!("not found: {name}"));
    std::io::stdout().write_all(d).unwrap();
}
