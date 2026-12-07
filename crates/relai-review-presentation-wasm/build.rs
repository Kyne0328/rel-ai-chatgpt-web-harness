fn main() {
    if std::env::var("TARGET").as_deref() == Ok("wasm32-unknown-unknown") {
        // The host checks this declared limit before instantiation.
        println!("cargo:rustc-link-arg=--max-memory=33554432");
    }
}
