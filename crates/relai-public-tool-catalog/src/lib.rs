//! The immutable public registration catalog owned by the installed package.
#[cfg(target_arch = "wasm32")]
const CATALOG: &[u8] = env!("RELAI_COMPILED_PUBLIC_TOOL_CATALOG").as_bytes();

#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
extern "C" fn abi_version() -> i32 {
    1
}

#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
extern "C" fn catalog_ptr() -> *const u8 {
    CATALOG.as_ptr()
}

#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
extern "C" fn catalog_len() -> usize {
    CATALOG.len()
}
