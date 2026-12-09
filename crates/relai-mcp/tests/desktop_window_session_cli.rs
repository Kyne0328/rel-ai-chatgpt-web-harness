#![cfg(any(target_os = "linux", target_os = "macos", windows))]

use std::process::Command;

#[test]
fn window_session_cli_is_exclusive_to_the_private_desktop_backend() {
    let profile = tempfile::tempdir().unwrap();
    let file = profile.path().join("dashboard-window-state.json");
    let run = |words: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_relai-mcp"))
            .current_dir(profile.path())
            .arg("--desktop-window-session")
            .args(words)
            .output()
            .unwrap()
    };
    let save = run(&[
        "save", "-1920", "0", "1920", "1080", "-1400", "20", "1000", "650",
    ]);
    let read = run(&["read"]);
    let place = run(&[
        "place", "1", "0", "0", "1366", "728", "90", "54", "1080", "640",
    ]);
    #[cfg(not(feature = "desktop-window-session"))]
    {
        for result in [save, read, place] {
            assert!(!result.status.success());
            assert!(result.stdout.is_empty());
        }
        assert!(
            !file.exists(),
            "the public helper must not mutate the profile"
        );
    }
    #[cfg(feature = "desktop-window-session")]
    {
        assert!(save.status.success() && read.status.success() && place.status.success());
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&save.stdout).unwrap(),
            serde_json::json!({"x":-1400.0,"y":20.0,"width":1000.0,"height":650.0})
        );
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&place.stdout).unwrap(),
            serde_json::json!({"x":90.0,"y":54.0,"width":1080.0,"height":640.0})
        );
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&read.stdout).unwrap(),
            serde_json::json!({"version":2,"x":-1400.0,"y":20.0,"width":1000.0,"height":650.0})
        );
        assert!(file.is_file());
    }
}
