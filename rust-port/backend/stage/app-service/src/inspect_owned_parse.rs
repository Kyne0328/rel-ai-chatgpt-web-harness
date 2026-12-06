//! Small private lifetime fence for span-bearing Rust parsing. This module has
//! no filesystem, process, routing, or public invocation capability. The owner
//! must admit a bounded request before calling it; only owned facts may return.
use std::thread;

/// Run one trusted parse on a fresh OS thread and synchronously retire it.
/// No ambient thread-local span state is read, invalidated, or reused.
/// Ordinary parser refusal, thread creation failure, and a worker unwind all
/// become the owner's same fixed unavailable error; there is no retry/fallback.
///
/// The caller must keep its existing read permit until this function returns.
/// Rust keeps scoped borrows valid until the joined worker finishes. Only a
/// sendable result may cross the join, excluding proc-macro tokens and spans.
pub(crate) fn once<T: Send>(
    unavailable: &'static str,
    parse: impl FnOnce() -> Result<T, &'static str> + Send,
) -> Result<T, &'static str> {
    thread::scope(|scope| {
        let worker = thread::Builder::new()
            .name("relai-owned-rust-parse".to_owned())
            .spawn_scoped(scope, parse)
            .map_err(|_| unavailable)?;
        match worker.join() {
            Ok(Ok(facts)) => Ok(facts),
            Ok(Err(_)) | Err(_) => Err(unavailable),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::RefCell,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
    };

    const UNAVAILABLE: &str = "Owned Rust inspection unavailable.";
    const INERT_CANDIDATE: &str = "fn synthetic() {}";

    struct State {
        label: &'static str,
        drops: Arc<AtomicUsize>,
    }

    impl Drop for State {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::SeqCst);
        }
    }

    thread_local! {
        static LOCAL: RefCell<Option<State>> = const { RefCell::new(None) };
    }

    fn install(label: &'static str, drops: Arc<AtomicUsize>) {
        LOCAL.with(|slot| {
            assert!(slot.borrow().is_none(), "worker did not start clean");
            *slot.borrow_mut() = Some(State { label, drops });
        });
    }

    fn installed_label() -> Option<&'static str> {
        LOCAL.with(|slot| slot.borrow().as_ref().map(|state| state.label))
    }

    #[test]
    fn borrowed_selected_snapshot_returns_owned_facts_after_join_and_tls_drop() {
        let current = thread::current().id();
        let source = INERT_CANDIDATE.to_owned();
        let worker_drops = Arc::new(AtomicUsize::new(0));
        let ambient_drops = Arc::new(AtomicUsize::new(0));
        install("ambient parser witness", Arc::clone(&ambient_drops));

        let facts = once(UNAVAILABLE, || {
            assert_ne!(thread::current().id(), current);
            install("worker parser witness", Arc::clone(&worker_drops));
            if source.as_str() != INERT_CANDIDATE {
                return Err("inert parse mismatch");
            }
            Ok((1_u16, "synthetic".to_owned()))
        });
        assert_eq!(facts, Ok((1, "synthetic".to_owned())));
        assert_eq!(worker_drops.load(Ordering::SeqCst), 1);
        assert_eq!(installed_label(), Some("ambient parser witness"));
        assert_eq!(ambient_drops.load(Ordering::SeqCst), 0);
        LOCAL.with(|slot| drop(slot.borrow_mut().take()));
    }

    #[test]
    fn repeat_refusal_has_no_facts_fallback_or_retained_worker() {
        let worker_drops = Arc::new(AtomicUsize::new(0));
        let attempted = AtomicUsize::new(0);
        for expected in 1..=2 {
            let result = once(UNAVAILABLE, || {
                attempted.fetch_add(1, Ordering::SeqCst);
                install("ordinary inert refusal", Arc::clone(&worker_drops));
                Err::<String, _>("internal-only ordinary parse refusal")
            });
            assert_eq!(result, Err(UNAVAILABLE));
            assert_eq!(worker_drops.load(Ordering::SeqCst), expected);
            assert_eq!(attempted.load(Ordering::SeqCst), expected);
        }
        assert_eq!(installed_label(), None);
    }

    #[test]
    fn worker_unwind_joins_cleans_up_and_does_not_poison_next_parse() {
        let worker_drops = Arc::new(AtomicUsize::new(0));
        let refused: Result<(), _> = once(UNAVAILABLE, || {
            install("inert unwind witness", Arc::clone(&worker_drops));
            panic!("internal synthetic worker signal; no source content");
        });
        assert_eq!(refused, Err(UNAVAILABLE));
        assert_eq!(worker_drops.load(Ordering::SeqCst), 1);
        assert_eq!(installed_label(), None);
        assert_eq!(
            once(UNAVAILABLE, || {
                install("new parser", Arc::clone(&worker_drops));
                Ok(2)
            }),
            Ok(2)
        );
        assert_eq!(worker_drops.load(Ordering::SeqCst), 2);
    }
}
