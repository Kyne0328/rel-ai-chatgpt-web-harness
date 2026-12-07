fn main() {
    if std::env::var("TARGET").as_deref() == Ok("wasm32-unknown-unknown") {
        // The standard allocator can grow into the remaining finite pages.
        // ABI buffers are fixed offsets; hosts refresh their view after calls.
        println!("cargo:rustc-link-arg=--max-memory=2097152");
    }
}
