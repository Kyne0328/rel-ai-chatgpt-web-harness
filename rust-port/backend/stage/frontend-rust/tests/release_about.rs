use relai_frontend::about::{About, Application, UnlockClicks, render};
use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};

const APP: Application<'static> = Application {
    name: "Rel.AI MCP",
    version: "1.3.0",
    developer_name: "Kyne",
    developer_username: "Kyne0328",
    developer_profile_url: "https://github.com/Kyne0328",
    repository_url: "https://github.com/Kyne0328/rel-ai-chatgpt-web-harness",
    license: "Apache-2.0",
};

#[test]
#[ignore = "requires the exact pinned 1.3.0 source, installed ReactDOM and offline Node toolchain"]
fn byte_exact_settings_about_against_released_react_ssr() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace = source.parent().unwrap();
    let node = env::var_os("RELAI_RELEASE_REPLAY_NODE")
        .map(PathBuf::from)
        .unwrap_or_else(|| workspace.join(".toolchain/node-v26.8.2-linux-x64/bin/node"));
    assert!(node.is_absolute(), "use the pinned offline Node executable");
    let result = Command::new(node)
        .arg(source.join("tests/release_about_oracle.mjs"))
        .arg(workspace.join("baseline-1.3.0"))
        .arg(workspace.join("baseline-run"))
        .output()
        .expect("run pinned, read-only React SSR comparison");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let expected = String::from_utf8(result.stdout).unwrap();
    let mut rust = [
        About {
            application: APP,
            ..About::default()
        },
        About {
            application: APP,
            desktop_build: "Release <A> & 'B'\"",
            runtime_build: "not preferred",
            developer_options_unlocked: true,
        },
        About {
            application: Application {
                developer_profile_url: "https://github.com.other.invalid/Kyne0328",
                ..APP
            },
            runtime_build: "rust-1.3.0+local",
            ..About::default()
        },
        About::default(),
        About {
            application: Application {
                name: "Unsafe <img>",
                version: "1.3.0&odd",
                developer_name: "Dev <&",
                developer_username: "user\"'",
                developer_profile_url: "javascript:alert(1)",
                repository_url: "https://github.com@elsewhere.invalid/<em>",
                license: "<custom> & \"quoted\"",
            },
            ..About::default()
        },
        About {
            application: Application {
                name: "Rel.AI MCP",
                version: "1.3.0",
                developer_name: "Developer",
                developer_profile_url: "https://github.com:443/owner/",
                repository_url: "https://GitHub.COM:443/a/b.git/",
                license: "Apache-2.0",
                ..Application::default()
            },
            ..About::default()
        },
    ]
    .into_iter()
    .map(render)
    .collect::<Vec<_>>();
    for clicks in [
        &[10, 20, 100, 2000, 2510, 9000][..],
        &[10, 20, 100, 2000, 2511, 2600],
        &[10, 20, 8, 10, 20, 30, 40],
    ] {
        let mut state = UnlockClicks::default();
        rust.push(
            clicks
                .iter()
                .map(|&now| {
                    state = state.click(now);
                    format!(
                        "{}:{}:{}",
                        state.count,
                        state.started_at_ms.unwrap(),
                        u8::from(state.unlocked)
                    )
                })
                .collect::<Vec<_>>()
                .join(","),
        );
    }
    let original: Vec<_> = expected.split('\0').collect();
    assert_eq!(original.len(), rust.len());
    for (index, (react, rust)) in original.into_iter().zip(rust).enumerate() {
        assert_eq!(react, rust, "release comparison case {}", index + 1);
    }
}
