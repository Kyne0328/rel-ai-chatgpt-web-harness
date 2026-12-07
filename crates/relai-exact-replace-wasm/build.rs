fn main() {
    if std::env::var("TARGET").as_deref() == Ok("wasm32-unknown-unknown") {
        // Only the needle and KMP prefix table scale; each subject chunk is
        // consumed in place and never retained by the matcher.
        println!("cargo:rustc-link-arg=--max-memory=8388608");
    }
}
