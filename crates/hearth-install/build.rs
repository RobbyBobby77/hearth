fn main() {
    // The bundled UnRAR library uses registry and crypto APIs on Windows.
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        println!("cargo:rustc-link-lib=advapi32");
    }
}
