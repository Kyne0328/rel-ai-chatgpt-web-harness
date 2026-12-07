fn main() {
    if std::env::var("TARGET").as_deref() == Ok("wasm32-unknown-unknown") {
        // The selector retains at most 5,000 fingerprints and positions.
        println!("cargo:rustc-link-arg=--max-memory=8388608");
    }
}
