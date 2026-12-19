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
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("build output"));
    std::fs::write(out.join("public-tool-catalog.json"), bytes).expect("embed the canonical catalog");
}
