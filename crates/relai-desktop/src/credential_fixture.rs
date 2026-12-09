//! Isolated Windows smoke only. Never touches an existing user profile or
//! returns secret/ciphertext to WebView, CLI, logs or a public connector.
use relai_mcp::desktop_credential_owner::{Migration, RuntimeKey, Vault};
use std::{fs, io, os::windows::fs::OpenOptionsExt, path::Path};
fn check(b: bool) -> io::Result<()> {
    b.then_some(())
        .ok_or_else(|| io::Error::other("native credential fixture failed"))
}
pub(super) fn run(home: &Path) -> io::Result<()> {
    let p = home.join("native-vault-fixture");
    fs::create_dir(&p)?;
    let q = home.join("foreign-vault-fixture");
    fs::create_dir(&q)?;
    let v = Vault::start(&p)?;
    let foreign = Vault::start(&q)?;
    check(Vault::start(&p).is_err() && v.migrate("")? == Migration::Missing)?;
    let a = "tunnel_AlphaFixture";
    let b = "tunnel_alphaFixture";
    let c = "tunnel_RenamedFixture";
    let fresh = || RuntimeKey::take(b"fake-fixture-only-secret".to_vec());
    v.store(a, fresh())?;
    v.store(b, RuntimeKey::take(vec![b'q'; 4096]))?;
    check(v.rebind(a, b).is_err() && v.status(a)? && v.status(b)?)?;
    let index = p.join("native-windows-tunnel-vault.v3");
    {
        let before = fs::read(&index)?;
        // Refuse replace on a file with no delete sharing; old bytes and slots stay.
        let _locked = fs::OpenOptions::new()
            .read(true)
            .share_mode(3)
            .open(&index)?;
        check(
            v.rebind(a, c).is_err()
                && fs::read(&index)? == before
                && v.status(a)?
                && !v.status(c)?,
        )?;
    }
    v.rebind(a, c)?;
    v.with_runtime_key(c, |k| check(k == b"fake-fixture-only-secret"))?;
    v.with_runtime_key(b, |k| {
        check(k.len() == 4096 && k.iter().all(|x| *x == b'q'))
    })?;
    let legacy = br#"{"version":1,"encryptedApiKey":"djEwZml4dHVyZQ=="}"#;
    let old = p.join("openai-tunnel-credentials.json");
    fs::write(&old, legacy)?;
    check(v.migrate("")? == Migration::ReentryRequired && !v.status("")?)?;
    v.store("", fresh())?;
    check(v.migrate("")? == Migration::AlreadyConfigured && fs::read(&old)? == legacy)?;
    check(v.delete("")? && !v.delete("")?)?;
    v.rebind(c, "")?;
    let cipher = fs::read(&index)?;
    check(
        !cipher
            .windows(16)
            .any(|x| x == b"fake-fixture-only".get(..16).unwrap()),
    )?;
    fs::write(q.join("native-windows-tunnel-vault.v3"), &cipher)?;
    check(foreign.status("").is_err())?;
    let mut damaged = cipher.clone();
    let end = damaged.len() - 1;
    damaged[end] ^= 1;
    fs::write(&index, &damaged)?;
    check(v.status("").is_err() && v.delete("").is_err() && fs::read(&index)? == damaged)?;
    fs::write(&index, cipher)?;
    drop(v);
    let v = Vault::start(&p)?;
    check(v.status("")? && v.status(b)? && v.delete("")? && v.delete(b)?)?;
    // This handoff is present in the dedicated Windows smoke only. The
    // independent two-launch lifecycle harness creates no previous-writer fixture.
    let path = home
        .parent()
        .ok_or_else(|| io::Error::other("fixture scope"))?
        .join("synthetic-rvk2-handoff");
    if path.try_exists()? {
        let v = Vault::start(&path)?;
        let a = path.join("openai-tunnel-credentials.json");
        let b = path.join("openai-additional-tunnels.json");
        let before = (fs::read(&a)?, fs::read(&b)?);
        let peer = "tunnel_AlphaHandoff";
        check(v.migrate("")? == Migration::Imported && v.migrate(peer)? == Migration::Imported)?;
        v.with_runtime_key("", |k| check(k == b"fixture-only-primary-v2-handoff"))?;
        v.with_runtime_key(peer, |k| check(k == b"fixture-only-peer-v2-handoff"))?;
        check(
            !v.status("tunnel_alphaHandoff")? && v.migrate(peer)? == Migration::AlreadyConfigured,
        )?;
        check(before == (fs::read(&a)?, fs::read(&b)?))?;
        check(v.delete("")? && v.delete(peer)?)?;
        println!("RELAI_NATIVE_WINDOWS_VAULT legacy-v2-handoff-and-lifecycle-passed");
    }
    Ok(())
}
