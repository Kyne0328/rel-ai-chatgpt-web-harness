fn main() {
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() != Ok("wasm32") {
        return;
    }
    println!("cargo:rerun-if-env-changed=RELAI_BUILD_PUBLIC_TOOL_CATALOG");
    println!("cargo:rustc-link-arg=--max-memory=2097152");
    let input = std::env::var_os("RELAI_BUILD_PUBLIC_TOOL_CATALOG")
        .expect("canonical staged public tool catalog input");
    let input = std::path::PathBuf::from(input);
    let info = std::fs::symlink_metadata(&input).expect("read only the build-owned input");
    assert!(info.is_file() && (2..=65536).contains(&info.len()));
    let bytes = std::fs::read(input).expect("read the staged catalog");
    assert_eq!(bytes.len() as u64, info.len());
    let catalog = std::str::from_utf8(&bytes).expect("the staged catalog must be UTF-8");
    // The staged SDK generator emits compact JSON, not Cargo directives.
    // Preserve its exact bytes; reject anything that isn't one env value.
    assert!(!bytes.iter().any(|b| matches!(*b, b'\0' | b'\r' | b'\n')));
    println!("cargo:rustc-env=RELAI_COMPILED_PUBLIC_TOOL_CATALOG={catalog}");
}
