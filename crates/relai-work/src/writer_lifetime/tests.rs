use super::*;
use std::{
    io::{BufRead, BufReader},
    os::unix::fs::{DirBuilderExt, symlink},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};
static SEQ: AtomicUsize = AtomicUsize::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "relai-writer-lifetime-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        Self(dir)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
#[test]
fn exclusive_does_not_create_or_adopt_and_revalidates_the_held_identity() {
    let fixture = Fixture::new();
    let path = &fixture.0;
    let state = open_directory(path).unwrap();
    let file = path.join(SLOT);
    let acquire = || WorkWriterExclusion::try_existing(&state, path);
    assert_eq!(acquire().err(), Some(UNAVAILABLE));
    assert!(!file.exists());
    fs::write(path.join("other"), []).unwrap();
    symlink("other", &file).unwrap();
    assert_eq!(acquire().err(), Some(UNAVAILABLE));
    fs::remove_file(&file).unwrap();
    fs::hard_link(path.join("other"), &file).unwrap();
    assert_eq!(acquire().err(), Some(UNAVAILABLE));
    fs::remove_file(&file).unwrap();
    fs::write(&file, []).unwrap();
    fs::write(path.join(format!("{SLOT}-wal")), []).unwrap();
    assert_eq!(acquire().err(), Some(UNAVAILABLE));
    fs::remove_file(path.join(format!("{SLOT}-wal"))).unwrap();
    let held = acquire().unwrap();
    held.verify().unwrap();
    assert_eq!(acquire().err(), Some(BUSY));
    assert!(!path.join("durable-state.sqlite").exists());
    fs::rename(&file, path.join("old-slot")).unwrap();
    fs::write(&file, []).unwrap();
    assert_eq!(held.verify(), Err(UNAVAILABLE));
    drop(held);
    let held = acquire().unwrap();
    let moved = path.with_extension("moved");
    fs::rename(path, &moved).unwrap();
    fs::DirBuilder::new().mode(0o700).create(path).unwrap();
    assert_eq!(held.verify(), Err(UNAVAILABLE));
    fs::remove_dir(path).unwrap();
    fs::rename(&moved, path).unwrap();
    drop(held);
    assert_eq!(fs::metadata(&file).unwrap().len(), 0);
}
struct Producer(Child);
impl Drop for Producer {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn node_producer(path: &Path) -> (Producer, String) {
    let script = r#"import {openStateDatabase, joinExistingWorkWriterCohort} from './src/stateDatabase.ts';
        try {const config={stateDir:process.env.REL_AI_MCP_STATE_DIR};joinExistingWorkWriterCohort(config);const db=openStateDatabase(config); db.close(); console.log('held');point();}
        catch(e){console.log(e.code);} function point(){process.stdin.resume();process.stdin.on('end',()=>process.exit(0));setTimeout(()=>process.exit(2),30000).unref();}"#;
    let mut child = Producer(
        Command::new("node")
            .args(["--input-type=module", "-e", script])
            .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
            .env("HOME", path)
            .env("REL_AI_MCP_STATE_DIR", path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut message = String::new();
    BufReader::new(child.0.stdout.take().unwrap())
        .read_line(&mut message)
        .unwrap();
    (child, message.trim().to_owned())
}
// Pure Rust jobs need no Node install. Invoke this explicitly with the pinned
// release Node on PATH to exercise the real product state opener.
#[test]
#[ignore = "requires the repository's pinned Node and its TypeScript source loader"]
fn real_node_and_rust_compete_for_the_same_slot_without_a_work_db_lock() {
    let fixture = Fixture::new();
    let path = &fixture.0.join("profile");
    assert!(
        Command::new("node")
            .args(["test/helpers/work-writer-lifetime.mjs", "--publish"])
            .arg(path)
            .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
            .status()
            .unwrap()
            .success()
    );
    let state = open_directory(path).unwrap();
    let acquire = || WorkWriterExclusion::try_existing(&state, path);
    // The Rust owner supplies its already-verified physical path. A legacy
    // configured-directory spelling in Node must name exactly the same slot.
    let alias = path.join("configured-state-alias");
    symlink(".", &alias).unwrap();
    for reverse in [false, true] {
        let (a, ra) = node_producer(&alias);
        assert_eq!(ra, "held");
        let (b, rb) = node_producer(path);
        assert_eq!(rb, "held");
        assert_eq!(acquire().err(), Some(BUSY));
        let (mut first, mut last) = if reverse { (b, a) } else { (a, b) };
        drop(first.0.stdin.take());
        assert!(first.0.wait().unwrap().success());
        assert_eq!(acquire().err(), Some(BUSY));
        if reverse {
            last.0.kill().unwrap();
            assert!(!last.0.wait().unwrap().success());
        } else {
            drop(last.0.stdin.take());
            assert!(last.0.wait().unwrap().success());
        }
        let held = acquire().unwrap();
        let (mut blocked, reply) = node_producer(path);
        assert_eq!(reply, BUSY);
        assert!(blocked.0.wait().unwrap().success());
        held.verify().unwrap();
        let db = Connection::open(path.join("durable-state.sqlite")).unwrap();
        db.execute_batch("BEGIN IMMEDIATE; ROLLBACK").unwrap();
        let epoch: i64 = db
            .query_row(
                "SELECT count(*) FROM state_meta WHERE key GLOB 'work_writer_member_v2:*'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(epoch >= 2); // Process death never deletes prior producer debt.
        drop(held);
    }
}
