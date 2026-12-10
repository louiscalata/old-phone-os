// SPDX-License-Identifier: GPL-3.0-or-later
// Written by Codex. Static packaging checks, not systemd execution.
use std::{fs, path::Path};

fn read(path: &str) -> String {
    fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(path)).unwrap()
}

#[test]
fn unit_has_static_identity_private_state_and_shared_runtime() {
    let unit = read("packaging/opos-linkd.service");
    for line in [
        "User=opos-linkd",
        "Group=opos-ui",
        "RuntimeDirectory=opos-linkd",
        "RuntimeDirectoryMode=0750",
        "StateDirectory=opos-linkd",
        "StateDirectoryMode=0700",
        "ExecStart=/usr/lib/opos/opos-linkd --listen ${OPOS_LINKD_LISTEN}",
        "UMask=0077",
    ] {
        assert!(unit.lines().any(|actual| actual == line), "missing {line}");
    }
    assert!(!unit.contains("DynamicUser"));
}

#[test]
fn sysusers_has_no_session_membership_and_install_layout_has_client() {
    let sysusers = read("packaging/sysusers.d/opos-linkd.conf");
    let active: Vec<_> = sysusers
        .lines()
        .filter(|line| !line.starts_with('#') && !line.is_empty())
        .collect();
    assert_eq!(
        active,
        [
            "g opos-ui -",
            "u opos-linkd -:opos-ui \"OPOS GPU Link service\" /nonexistent /usr/sbin/nologin",
        ]
    );
    assert!(sysusers.contains("# m <kiosk-settings-session-user> opos-ui"));
    assert!(sysusers.contains("OPEN"));
    let readme = read("packaging/README.md");
    assert!(readme.contains("/usr/lib/opos/opos-linkctl"));
    assert!(readme.contains("/usr/bin/opos-linkctl -> /usr/lib/opos/opos-linkctl"));
}
