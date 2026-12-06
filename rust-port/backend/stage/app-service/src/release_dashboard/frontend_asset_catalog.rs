//! Compile-time index for exact Dashboard graphs. No discovery, runtime
//! manifest choices, permission flags, fallback directories or dynamic assets.
use std::ffi::OsStr;

pub(super) const HOME_LATEST_TASKS_PRESENTATION: u8 = 1 << 0;
pub(super) const PROJECT_LAST_CHECKS_PRESENTATION: u8 = 1 << 1;
pub(super) const RETAINED_VALIDATION_NOTICE_PRESENTATION: u8 = 1 << 2;

pub(super) const NATIVE_CREATE_SUBMIT_GRAPH: &str = "b6717637c24890d7c5f4ec97349a06f8a47a02492a4f41a0e3f7602a8115801e";

pub(super) const NATIVE_BROWSE_GRAPH: &str = "c7d764bad65df5b2b0a3c4b91fe375dafbaeec3d5c6cae4002119901569491fb";

const HOME: u8 = HOME_LATEST_TASKS_PRESENTATION;
const PROJECT: u8 = HOME | PROJECT_LAST_CHECKS_PRESENTATION;
const RETAINED_VALIDATION: u8 = PROJECT | RETAINED_VALIDATION_NOTICE_PRESENTATION;

pub(super) struct Graph {
    digest: &'static str,
    flag: Option<&'static str>,
    pub(super) assets: &'static str,
    pub(super) about_frontend: bool,
    // Presentation-only. Does not influence which tools, routes or data have authority.
    pub(super) presentation: u8,
}

// The only ordinary graph without the Rust About frontend is the original
// release. Every graph below pins its entire existing runtime inventory.
const GRAPHS: &[Graph] = &[
    Graph {
        digest: NATIVE_CREATE_SUBMIT_GRAPH,
        flag: Some("--ordinary-native-create-submit-frontend"),
        assets: include_str!("ordinary-native-create-submit-assets.json"),
        about_frontend: true,
        presentation: RETAINED_VALIDATION,
    },
    Graph {
        digest: NATIVE_BROWSE_GRAPH,
        flag: Some("--ordinary-native-browse-frontend"),
        assets: include_str!("ordinary-native-browse-graph-assets.json"),
        about_frontend: true,
        presentation: RETAINED_VALIDATION,
    },
    Graph {
        digest: "96bddafb0f2a513803a4d074d7d57eaa36fa21bf89355ad54a55a718bf439772",
        flag: Some("--ordinary-native-support-folder-frontend"),
        assets: include_str!("ordinary-native-support-folder-assets.json"),
        about_frontend: true,
        presentation: RETAINED_VALIDATION,
    },
    Graph {
        digest: "18779df847d3d0f8afc99acb08577b01e593c81c3d751b823218aa18c28f049f",
        flag: Some("--ordinary-selected-worktree-frontend"),
        assets: include_str!("ordinary-selected-worktree-assets.json"),
        about_frontend: true,
        presentation: RETAINED_VALIDATION,
    },
    Graph {
        digest: "8d56b579428b37dcfa5a0b454f8da273c575b8405098bdd0467fc6eea51f1354",
        flag: Some("--ordinary-diagnostics-export-frontend"),
        assets: include_str!("ordinary-diagnostics-export-assets.json"),
        about_frontend: true,
        presentation: RETAINED_VALIDATION,
    },
    Graph {
        digest: "0fc16abe0b7d507cfb7ccc8bd19cfad320e750c3b86d0b2fbf25f8dc2f04abda",
        flag: Some("--ordinary-runtime-checks-frontend"),
        assets: include_str!("ordinary-runtime-checks-assets.json"),
        about_frontend: true,
        presentation: RETAINED_VALIDATION,
    },
    Graph {
        digest: "f00b9a331fe2966f060341535dc72a13dfbc1eb73302997d55ebd1b1f61d2e4b",
        flag: Some("--ordinary-project-card-links-frontend"),
        assets: include_str!("ordinary-project-card-links-assets.json"),
        about_frontend: true,
        presentation: RETAINED_VALIDATION,
    },
    Graph {
        digest: "4e194b5f28468d27b9a8eb8ebd667817d40515faab3a9c1d588e9ac92f9a7583",
        flag: Some("--ordinary-task-status-frontend"),
        assets: include_str!("ordinary-task-status-assets.json"),
        about_frontend: true,
        presentation: RETAINED_VALIDATION,
    },
    Graph {
        digest: "3d12f4e487cd0efce30cd1dde48e939e272314771f22af050ee8a2ff1604462f",
        flag: Some("--ordinary-route-titles-frontend"),
        assets: include_str!("ordinary-route-titles-assets.json"),
        about_frontend: true,
        presentation: RETAINED_VALIDATION,
    },
    Graph {
        digest: "3a1567d2dcfac109d3dbee8f0970a7c1818361fd9369db42da7b8550027fbba3",
        flag: Some("--diagnostic-findings-keyfix-frontend"),
        assets: include_str!("diagnostic-findings-keyfix-assets.json"),
        about_frontend: true,
        presentation: RETAINED_VALIDATION,
    },
    Graph {
        digest: "d296b88891e539bf85ff241716cb6251971866f6c89cd661f44e2d3b36da6678",
        flag: Some("--diagnostic-findings-frontend"),
        assets: include_str!("diagnostic-findings-assets.json"),
        about_frontend: true,
        presentation: RETAINED_VALIDATION,
    },
    Graph {
        digest: "27fbafb05bebac0e3a323a816f979e8b2fc0b07b5a62cd2db0fdec0d6e6d351d",
        flag: None,
        assets: include_str!("assets.json"),
        about_frontend: false,
        presentation: 0,
    },
    Graph {
        digest: "e1256333a4c9f1f22bfd4d94313f82badf6b9941d686c03517c3155b3cd4044d",
        flag: Some("--about-frontend"),
        assets: include_str!("about-assets.json"),
        about_frontend: true,
        presentation: 0,
    },
    Graph {
        digest: "84959bbfd42eda666b1b46437a7b90ccb95806423ae7da92347527f74d49a9fa",
        flag: Some("--appearance-frontend"),
        assets: include_str!("appearance-assets.json"),
        about_frontend: true,
        presentation: 0,
    },
    Graph {
        digest: "3ed64ac21747e5bf8c98651cd63e344aa191e2874c3132eafd88e4e130bb44f6",
        flag: Some("--connection-local-transport-frontend"),
        assets: include_str!("connection-local-transport-assets.json"),
        about_frontend: true,
        presentation: 0,
    },
    Graph {
        digest: "da82300bafb468bead6c01a2abd373e256dec72035ed341286131fc424b480f1",
        flag: Some("--home-latest-tasks-frontend"),
        assets: include_str!("home-latest-tasks-assets.json"),
        about_frontend: true,
        presentation: HOME,
    },
    Graph {
        digest: "8807b1c570b88aca6edd305c7efdaefae6d140887ed6a79f730c34b6c2841ac2",
        flag: Some("--home-projects-frontend"),
        assets: include_str!("home-projects-assets.json"),
        about_frontend: true,
        presentation: 0,
    },
    Graph {
        digest: "df75e2f448da62c8618590f3197635685e9ceb3ed0a89f19d17056f5b5d2f7a3",
        flag: Some("--project-last-checks-frontend"),
        assets: include_str!("project-last-checks-assets.json"),
        about_frontend: true,
        presentation: PROJECT,
    },
    Graph {
        digest: "5f882f15ae10ed1c771a95a8ace807b3bdc290a8339fb8c69e4149a8971f80fa",
        flag: Some("--quick-navigation-frontend"),
        assets: include_str!("quick-navigation-assets.json"),
        about_frontend: true,
        presentation: 0,
    },
    Graph {
        digest: "eae6ffb1b5ff5cedbc8d344f478f59e448332ec0f4544b368e4753029209c910",
        flag: Some("--retained-task-activity-frontend"),
        assets: include_str!("retained-task-activity-assets.json"),
        about_frontend: true,
        presentation: 0,
    },
    Graph {
        digest: "a346e23fa31d38b60e37367890f9b57cb7340a6efeb1552ccf6f842107668d1d",
        flag: Some("--retained-task-changes-frontend"),
        assets: include_str!("retained-task-changes-assets.json"),
        about_frontend: true,
        presentation: 0,
    },
    Graph {
        digest: "430e5481ab3879662d4252772033dd30b9bcd27e5971523adef6ef98c96f2ea9",
        flag: Some("--retained-task-info-frontend"),
        assets: include_str!("retained-task-info-assets.json"),
        about_frontend: true,
        presentation: 0,
    },
    Graph {
        digest: "ffa19d3f5237a162c2dfe015a5c6599dca26e0c751c078ecff1334d3a3886c2a",
        flag: Some("--retained-task-plan-frontend"),
        assets: include_str!("retained-task-plan-assets.json"),
        about_frontend: true,
        presentation: 0,
    },
    Graph {
        digest: "6436d1acfb0ea7892bde663f656f39d8bd731c54f1b7055d36f461cef4e4d5f9",
        flag: Some("--retained-task-row-frontend"),
        assets: include_str!("retained-task-row-assets.json"),
        about_frontend: true,
        presentation: 0,
    },
    Graph {
        digest: "9adea9a3364dcca7ad733b013512261148dc492813f012bd5ebb7de32703943c",
        flag: Some("--retained-validation-notice-frontend"),
        assets: include_str!("retained-validation-notice-assets.json"),
        about_frontend: true,
        presentation: RETAINED_VALIDATION,
    },
    Graph {
        digest: "306bbbc136ad7acb693b3422d8b16ce7097aa45fe0cda1ba4fefb76aab02053d",
        flag: Some("--selected-task-control-frontend"),
        assets: include_str!("selected-task-control-assets.json"),
        about_frontend: true,
        presentation: 0,
    },
    Graph {
        digest: "bf4d13d1a61d38c6d0154434584d4dc53adcd543af3fcf01e37ce8b51a23ee70",
        flag: Some("--shell-navigation-frontend"),
        assets: include_str!("shell-navigation-assets.json"),
        about_frontend: true,
        presentation: RETAINED_VALIDATION,
    },
    Graph {
        digest: "18a5714f0de45561dcfe49e4a14438a97cb3b417371f777fc6583283748fd070",
        flag: Some("--task-list-chrome-frontend"),
        assets: include_str!("task-list-chrome-assets.json"),
        about_frontend: true,
        presentation: 0,
    },
    Graph {
        digest: "9ee496ff60fb6d373116cc7e5a4477e637026e4bc8374c144c48b57aaa0485a9",
        flag: Some("--technical-checks-frontend"),
        assets: include_str!("technical-checks-assets.json"),
        about_frontend: true,
        presentation: 0,
    },
    Graph {
        digest: "e88ce675c9984c637653c9cb87c6f43a552b090cf0b1953b6942ff000b07b038",
        flag: Some("--workspace-catalog-frontend"),
        assets: include_str!("workspace-catalog-assets.json"),
        about_frontend: true,
        presentation: 0,
    },
];

pub(super) fn lookup(digest: &str) -> Option<&'static Graph> {
    GRAPHS.iter().find(|graph| graph.digest == digest)
}

pub(super) fn explicit_flag(flag: &OsStr) -> Option<&'static str> {
    let flag = flag.to_str()?;
    GRAPHS
        .iter()
        .find(|graph| graph.flag == Some(flag))
        .map(|graph| graph.digest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn one_legacy_graph_and_no_duplicate_hashes_or_flags() {
        assert_eq!(GRAPHS.iter().filter(|g| g.flag.is_none()).count(), 1);
        let mut flags = BTreeSet::new();
        let mut hashes = BTreeSet::new();
        for graph in GRAPHS {
            assert!(hashes.insert(graph.digest));
            assert_eq!(graph.digest.len(), 64);
            assert!(
                graph
                    .digest
                    .bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
            );
            assert_eq!(
                lookup(graph.digest).unwrap().presentation,
                graph.presentation
            );
            assert_eq!(graph.about_frontend, graph.flag.is_some());
            if let Some(flag) = graph.flag {
                assert!(flags.insert(flag));
                assert!(flag.starts_with("--") && flag.ends_with("-frontend"));
                assert_eq!(explicit_flag(OsStr::new(flag)), Some(graph.digest));
            }
        }
        for input in [
            "",
            "--managed",
            "--closed-state-dir",
            " --about-frontend",
            "--ABOUT-frontend",
            "--about-frontend=on",
        ] {
            assert!(explicit_flag(OsStr::new(input)).is_none());
        }
        assert!(lookup("unregistered").is_none());
    }

    #[test]
    fn user_presentation_bits_stay_exact_within_known_graphs() {
        for graph in GRAPHS {
            let expect = match graph.flag {
                Some("--home-latest-tasks-frontend") => HOME,
                Some("--project-last-checks-frontend") => PROJECT,
                Some(
                    "--retained-validation-notice-frontend"
                    | "--shell-navigation-frontend"
                    | "--diagnostic-findings-frontend"
                    | "--diagnostic-findings-keyfix-frontend"
                    | "--ordinary-route-titles-frontend"
                    | "--ordinary-task-status-frontend"
                    | "--ordinary-project-card-links-frontend"
                    | "--ordinary-runtime-checks-frontend"
                    | "--ordinary-diagnostics-export-frontend"
                    | "--ordinary-selected-worktree-frontend"
                    | "--ordinary-native-support-folder-frontend"
                    | "--ordinary-native-browse-frontend"
                    | "--ordinary-native-create-submit-frontend",
                ) => RETAINED_VALIDATION,
                _ => 0,
            };
            assert_eq!(graph.presentation, expect);
        }
    }
}
