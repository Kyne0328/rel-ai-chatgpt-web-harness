//! Existing, authenticated Dashboard GET lane, read-only contract.
//! No catalog fetch, source selection, installation, mutation or executable
//! metadata. A future independently verified owner may attach an inventory.
use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
const MAX_ENTRIES: usize = 256;
#[derive(Debug, Clone, Copy)]
pub(super) enum Kind {
    Skill,
    Cli,
}
#[derive(Debug, Clone)]
pub(super) struct Entry {
    id: String,
    name: String,
    version: String,
    kind: Kind,
    description: String,
}
impl Entry {
    pub(super) fn from_owner(
        id: String,
        name: String,
        version: String,
        kind: Kind,
        description: String,
    ) -> Option<Self> {
        let version_ok = || {
            if version.len() > 80
                || !version
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'))
            {
                return false;
            }
            let core = version.split(['-', '+']).next().unwrap_or("");
            let n: Vec<_> = core.split('.').collect();
            n.len() == 3
                && n.iter().all(|x| {
                    !x.is_empty()
                        && x.bytes().all(|b| b.is_ascii_digit())
                        && (x.len() == 1 || !x.starts_with('0'))
                })
        };
        let valid_text = |s: &str, n| {
            s.len() <= n
                && !s
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '<' | '>' | '/' | '\\' | '\u{202E}'))
        };
        if id.len() > 96
            || !id
                .bytes()
                .next()
                .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            || !id.bytes().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.')
            })
            || id.contains("..")
            || name.trim().is_empty()
            || !valid_text(&name, 128)
            || !version_ok()
            || !valid_text(&description, 512)
        {
            return None;
        }
        Some(Self {
            id,
            name,
            version,
            kind,
            description,
        })
    }
}
/// Construct only from a complete owned snapshot, never partial results.
pub(super) struct Inventory(Vec<Entry>);
impl Inventory {
    pub(super) fn from_owner(entries: Vec<Entry>) -> Option<Self> {
        if entries.len() > MAX_ENTRIES {
            return None;
        }
        let mut names = BTreeSet::new();
        if !entries.iter().all(|row| names.insert(row.id.as_str())) {
            return None;
        }
        Some(Self(entries))
    }
}
pub(super) struct OwnedRead {
    reading: AtomicBool,
    read: Box<dyn Fn() -> Option<Inventory> + Send + Sync>,
}
impl OwnedRead {
    /// A trusted application owner supplies this closure. No paths or other
    /// renderer input, and callers must enforce the exact release descriptor.
    pub(super) fn new(read: impl Fn() -> Option<Inventory> + Send + Sync + 'static) -> Self {
        Self {
            reading: AtomicBool::new(false),
            read: Box::new(read),
        }
    }
    async fn snapshot(
        self: Arc<Self>,
        guard: Arc<dyn Fn() -> bool + Send + Sync>,
    ) -> Option<Inventory> {
        if self
            .reading
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            return None;
        }
        struct Lease(Arc<OwnedRead>);
        impl Drop for Lease {
            fn drop(&mut self) {
                self.0.reading.store(false, Ordering::Release);
            }
        }
        let lease = Lease(self);
        tokio::time::timeout(
            Duration::from_secs(2),
            tokio::task::spawn_blocking(move || {
                // Owner source is separately bounded; hold the one-flight slot
                // until it really returns, even after HTTP timeout or cancellation.
                let value = if guard() { (lease.0.read)() } else { None };
                let value = value.filter(|_| guard());
                drop(lease);
                value
            }),
        )
        .await
        .ok()?
        .ok()?
    }
}
pub(super) fn from_owned_default_profile(
    location: relai_rust::normal_config::ConfigLocation,
    cfg: serde_json::Value,
) -> OwnedRead {
    use relai_extensions_owned_read::{InstalledView, Kind as SrcKind, Owner};
    use relai_rust::normal_config::OwnedDefaultStorage;
    // No filesystem reads at startup; first fully authorized projection is
    // moved to a blocking job and verifies the location before opening files.
    let lease: OnceLock<OwnedDefaultStorage> = OnceLock::new();
    OwnedRead::new(move || {
        if lease.get().is_none() {
            let fresh = OwnedDefaultStorage::admit(&location, &cfg).ok()?;
            let _ = lease.set(fresh);
        }
        lease
            .get()?
            .with_installed_extensions(|root| {
                let owner = Owner::default();
                let Some(ticket) = owner.bind(root) else {
                    return Ok(None);
                };
                let InstalledView::Available { entries } =
                    owner.inventory(&ticket).installed_view()
                else {
                    return Ok(None);
                };
                let rows = entries
                    .into_iter()
                    .map(|r| {
                        Entry::from_owner(
                            r.id,
                            r.name,
                            r.version,
                            match r.kind {
                                SrcKind::Skill => Kind::Skill,
                                SrcKind::Cli => Kind::Cli,
                            },
                            r.description,
                        )
                    })
                    .collect::<Option<Vec<_>>>();
                Ok(rows.and_then(Inventory::from_owner))
            })
            .ok()
            .flatten()
    })
}

pub(super) fn supports_query(query: Option<&str>) -> bool {
    matches!(query, None | Some("refresh=1"))
}
fn envelope(complete: Option<Inventory>) -> Value {
    let installed = match complete {
        Some(Inventory(rows)) => {
            json!({"state":"available","entries":rows.into_iter().map(|row|json!({
            "id":row.id, "name":row.name, "version":row.version,
            "kind":match row.kind{Kind::Skill=>"skill",Kind::Cli=>"cli"}, "description":row.description
        })).collect::<Vec<_>>()})
        }
        None => json!({"state":"unavailable"}),
    };
    json!({"ok":true,"extensionReadView":{"schema":1,"mode":"installed-read-only",
        "installed":installed,"discover":{"state":"unavailable"}}})
}
pub(super) async fn get(
    query: Option<&str>,
    owner: Option<Arc<OwnedRead>>,
    current: impl Fn() -> bool,
    native_scope: Arc<dyn Fn() -> bool + Send + Sync>,
) -> Response {
    if !supports_query(query) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"ok":false,"error":"Unsupported Extensions request."})),
        )
            .into_response();
    }
    let verified = match owner.filter(|_| current()) {
        Some(read) if native_scope() => read.snapshot(Arc::clone(&native_scope)).await,
        _ => None,
    };
    if !current() {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"ok":false,"error":"Extensions session expired."})),
        )
            .into_response();
    }
    Json(envelope(verified.filter(|_| native_scope()))).into_response()
}
#[cfg(test)]
mod tests {
    use super::*;
    fn row(kind: Kind, id: &str) -> Entry {
        Entry::from_owner(
            id.to_owned(),
            "Project helper".into(),
            "1.3.2".into(),
            kind,
            "Tools for this project".into(),
        )
        .unwrap()
    }
    #[test]
    fn unavailable_empty_populated_have_distinct_states() {
        assert_eq!(
            envelope(None)["extensionReadView"]["installed"],
            json!({"state":"unavailable"})
        );
        assert_eq!(
            envelope(Inventory::from_owner(vec![]))["extensionReadView"]["installed"],
            json!({"state":"available","entries":[]})
        );
        let rows = vec![row(Kind::Cli, "first"), row(Kind::Skill, "second")];
        let p = envelope(Inventory::from_owner(rows));
        assert_eq!(
            p["extensionReadView"]["installed"]["entries"][0]["kind"],
            "cli"
        );
        assert_eq!(
            p["extensionReadView"]["installed"]["entries"][1]["kind"],
            "skill"
        );
        assert_eq!(
            p["extensionReadView"]["discover"],
            json!({"state":"unavailable"})
        );
        assert!(
            Inventory::from_owner(vec![
                row(Kind::Cli, "duplicate"),
                row(Kind::Skill, "duplicate")
            ])
            .is_none()
        );
    }
    #[test]
    fn unknown_read_inputs_do_not_select_origin_or_paths() {
        for q in [
            Some("refresh=1&source=https://example.org"),
            Some("refresh=%31"),
            Some("refresh=1&refresh=1"),
            Some(""),
            Some("path=/tmp"),
        ] {
            assert!(!supports_query(q));
        }
        assert!(supports_query(None));
        assert!(supports_query(Some("refresh=1")));
        assert!(
            Entry::from_owner(
                "ok".into(),
                "One".into(),
                "1.0.0".into(),
                Kind::Skill,
                "file /tmp/debug".into()
            )
            .is_none()
        );
        assert!(
            Entry::from_owner(
                "directory..file".into(),
                "One".into(),
                "1.0.0".into(),
                Kind::Skill,
                "".into()
            )
            .is_none()
        );
    }
    #[tokio::test]
    async fn successful_fetch_cannot_outlive_owner_scope() {
        let live = Arc::new(AtomicBool::new(true));
        let t = Arc::clone(&live);
        let owner = OwnedRead::new(move || {
            t.store(false, Ordering::Release);
            Inventory::from_owner(vec![row(Kind::Skill, "stored")])
        });
        assert_eq!(
            get(
                None,
                Some(Arc::new(owner)),
                || live.load(Ordering::Acquire),
                Arc::new(|| true)
            )
            .await
            .status(),
            StatusCode::UNAUTHORIZED
        );
    }
}
