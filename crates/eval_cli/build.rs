fn main() {
    let cargo_toml = std::fs::read_to_string("../intendo/Cargo.toml")
        .expect("Failed to read crates/intendo/Cargo.toml");
    let version = cargo_toml
        .lines()
        .find(|line| line.starts_with("version = "))
        .expect("Version not found in crates/intendo/Cargo.toml")
        .split('=')
        .nth(1)
        .expect("Invalid version format")
        .trim()
        .trim_matches('"');
    println!("cargo:rerun-if-changed=../intendo/Cargo.toml");
    println!("cargo:rustc-env=INTENDO_PKG_VERSION={}", version);
}
