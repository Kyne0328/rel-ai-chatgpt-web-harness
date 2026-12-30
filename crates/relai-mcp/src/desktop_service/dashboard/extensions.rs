//! Only the installed-only, cookie-authenticated projection belongs here.
//! The ordinary catalog route can fetch and repair packages, so it is never
//! a fallback, including when a prior service version lacks this endpoint.
use super::{Checked, Dashboard, Route, ServiceSupervisor, Unavailable};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeSet, path::Path};

pub(super) const LIMIT: usize = 48 * 1024;

#[derive(Deserialize, Serialize, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct InstalledExtension {
    name: String,
    version: String,
    status: String,
}

fn number(token: &str) -> bool {
    (1..=16).contains(&token.len())
        && (token.len() == 1 || !token.starts_with('0'))
        && token.bytes().all(|b| b.is_ascii_digit())
}

fn valid_version(version: &str) -> bool {
    let (core, label) = version
        .split_once('-')
        .map_or((version, None), |(core, label)| (core, Some(label)));
    version.len() <= 80
        && core.split('.').count() == 3
        && core.split('.').all(number)
        && label.is_none_or(|label| {
            let (tag, suffix) = label
                .split_once('.')
                .map_or((label, None), |(tag, suffix)| (tag, Some(suffix)));
            matches!(tag, "alpha" | "beta" | "rc" | "dev") && suffix.is_none_or(number)
        })
}

fn project(mut data: Value) -> Checked<Vec<InstalledExtension>> {
    if data["ok"] != true || data["installed"].as_array().is_none_or(|a| a.len() > 100) {
        return Err(Unavailable);
    }
    let rows: Vec<InstalledExtension> =
        serde_json::from_value(data["installed"].take()).map_err(|_| Unavailable)?;
    let mut names = BTreeSet::new();
    for row in &rows {
        // Use the manifest ID (the public name used by skill reads), never
        // the free-form publisher fields, display name, URLs or descriptions.
        let valid = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
        if !(1..=80).contains(&row.name.len())
            || !valid(row.name.as_bytes()[0])
            || !row
                .name
                .bytes()
                .all(|b| valid(b) || matches!(b, b'.' | b'-'))
            || row.name.contains("..")
            || !names.insert(&row.name)
            || !valid_version(&row.version)
            || row.status != "installed"
        {
            return Err(Unavailable);
        }
    }
    Ok(rows)
}

impl ServiceSupervisor {
    pub fn installed_extensions(&mut self, state: &Path) -> Checked<Vec<InstalledExtension>> {
        let session = Dashboard::login(self, state)?;
        let (_, body) = session
            .owner
            .exchange(self, Route::Extensions(&session.cookie))?;
        let rows = project(body)?;
        session.reauthorize(self, state)?;
        session.owner.check(self)?;
        Ok(rows)
    }
}

#[cfg(test)]
#[test]
fn installed_only_cookie_route_and_display_contract() {
    use serde_json::json;
    let sid = "s".repeat(43);
    let route = Route::Extensions(&sid);
    assert!(route.body().is_none());
    assert_eq!(
        route.encode(4321).unwrap(),
        format!(
            "GET /api/extensions/installed HTTP/1.1\r\nCookie: relai_dashboard_session={sid}\r\nHost: 127.0.0.1:4321\r\nConnection: close\r\n\r\n"
        )
    );
    let valid = json!({"name":"local.skill-2","version":"1.0.0-rc.3","status":"installed"});
    let reply = |items| json!({"ok":true,"installed":items});
    assert_eq!(
        serde_json::to_value(project(reply(json!([valid]))).unwrap()).unwrap(),
        json!([valid])
    );
    assert!(project(reply(json!([]))).unwrap().is_empty());
    assert!(project(json!({"ok":true})).is_err());
    assert!(project(reply(json!([valid, valid]))).is_err());
    assert!(project(reply(json!(vec![valid.clone(); 101]))).is_err());
    for (key, value) in [
        ("name", "/secret"),
        ("name", "alpha..beta"),
        ("name", "abc\n"),
        ("version", "1.0.0+secret"),
        ("version", "01.2.3"),
        ("version", "1.2.3-beta.2.1"),
        ("status", "ready"),
        ("command", "private"),
        ("repository", "secret"),
    ] {
        let mut bad = valid.clone();
        bad[key] = json!(value);
        assert!(project(reply(json!([bad]))).is_err());
    }
    let wrong = "x".repeat(43);
    let wire = format!(
        "HTTP/1.1 200 OK\r\nSet-Cookie: relai_dashboard_session={wrong}; HttpOnly; SameSite=Strict; Path=/; Max-Age=43200\r\n\
        Content-Type: application/json\r\nContent-Length: 11\r\n\r\n{{\"ok\":true}}"
    );
    assert!(route.decode(wire.as_bytes(), Unavailable).is_err());
    assert!(
        route
            .decode(wire.replace(&wrong, &sid).as_bytes(), Unavailable)
            .is_ok()
    );
}

#[cfg(all(test, unix))]
pub(super) fn exercise(owner: &mut ServiceSupervisor, state: &Path) {
    use serde_json::json;
    use std::fs;
    let port = super::Owner::current(owner).unwrap().port;
    for bearer in [None, Some("dashboard-demo-test-token")] {
        assert_eq!(
            super::super::request_status(port, "/api/extensions/installed", bearer),
            Ok(401)
        );
    }
    assert!(owner.installed_extensions(state).unwrap().is_empty());
    let root = state.join("extensions");
    let folder = root.join("demo-tool");
    fs::create_dir_all(&folder).unwrap();
    let skill = folder.join("SKILL.md");
    let bytes = b"Private extension contents.\n";
    fs::write(&skill, bytes).unwrap();
    let manifest = json!({
        "schemaVersion":1,"id":"demo-tool","name":"Private display /path","version":"1.2.3",
        "description":"private description","kind":"cli","compatibility":{"relai":">=1.0.0"},
        "publisher":{"name":"private"},"repository":"https://example.invalid/repo",
        "permissions":["command.execute"],"requires":{"commands":["not-installed-demo"],"platforms":[]},
        "entrypoints":{"skill":"SKILL.md","command":"not-installed-demo"},
        "files":[{"path":"SKILL.md","sha256":"30d4d5cfa3beb416ba14591b9131f71b7806c42c1607f784bef6c445b6aa5c1d"}]
    });
    fs::write(folder.join("relai-extension.json"), manifest.to_string()).unwrap();
    let rows = owner.installed_extensions(state).unwrap();
    assert_eq!(
        serde_json::to_value(rows).unwrap(),
        json!([
            {"name":"demo-tool","version":"1.2.3","status":"installed"}
        ])
    );
    let pending = root.join(".install-transaction-demo-tool.json");
    fs::write(&pending, b"not a transaction").unwrap();
    assert_eq!(owner.installed_extensions(state), Err(Unavailable));
    assert_eq!(fs::read(&pending).unwrap(), b"not a transaction");
    fs::remove_file(&pending).unwrap();
    fs::write(&skill, b"Changed extension contents.\n").unwrap();
    assert_eq!(owner.installed_extensions(state), Err(Unavailable));
    fs::remove_file(&skill).unwrap();
    let elsewhere = state.join("outside.txt");
    fs::write(&elsewhere, bytes).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &skill).unwrap();
    assert_eq!(owner.installed_extensions(state), Err(Unavailable));
    assert!(skill.is_symlink());
    assert_eq!(fs::read(&elsewhere).unwrap(), bytes);
    // Leave a valid inventory for the following authorization/stop controls.
    fs::remove_file(&skill).unwrap();
    fs::write(&skill, bytes).unwrap();
    assert_eq!(owner.installed_extensions(state).unwrap().len(), 1);
}
