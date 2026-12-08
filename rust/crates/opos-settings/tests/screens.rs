// SPDX-License-Identifier: GPL-3.0-or-later
use opos_nm::{FakeRunner, NmcliBackend};
use opos_settings::{view_model, TextUi, Ui};
use opos_settings_core::{
    network::{CommandPlan, NetworkBackend, NetworkError, Scan, WifiNetwork, WifiState},
    Screen,
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};
static NEXT: AtomicUsize = AtomicUsize::new(0);
struct Tree(PathBuf);
impl Tree {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "opos-ui-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        copy(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tree"),
            &path,
        );
        Self(path)
    }
}
impl Drop for Tree {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn copy(from: &Path, to: &Path) {
    fs::create_dir(to).unwrap();
    for e in fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        if e.path().is_dir() {
            copy(&e.path(), &to.join(e.file_name()));
        } else {
            fs::copy(e.path(), to.join(e.file_name())).unwrap();
        }
    }
}
fn golden(screen: Screen, name: &str) {
    let tree = Tree::new();
    let mut network = NmcliBackend::new(FakeRunner::with(vec![
        Ok("enabled".into()),
        Ok("org.freedesktop.NetworkManager.wifi.scan:yes".into()),
        Ok("Example\\:Net:81:WPA2:*".into()),
    ]));
    let before = snapshot(&tree.0);
    let output = TextUi.render(&view_model(&tree.0, screen, &mut network));
    let expected = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/fixtures/{name}.txt")),
    )
    .unwrap();
    assert_eq!(output, expected);
    assert_eq!(snapshot(&tree.0), before);
}
fn snapshot(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    fn visit(root: &Path, path: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
        for e in fs::read_dir(path).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                visit(root, &p, out);
            } else {
                out.push((p.strip_prefix(root).unwrap().into(), fs::read(p).unwrap()));
            }
        }
    }
    let mut out = Vec::new();
    visit(root, root, &mut out);
    out.sort();
    out
}
#[test]
fn network() {
    golden(Screen::Network, "network");
}

#[test]
fn network_replaces_control_characters_only_in_the_view() {
    struct ScanBackend(WifiNetwork);
    impl NetworkBackend for ScanBackend {
        fn wifi_state(&mut self) -> WifiState {
            WifiState::On
        }
        fn scan(&mut self) -> Scan {
            Scan::Networks(vec![self.0.clone()])
        }
        fn join(&mut self, _: &str, _: &str) -> Result<CommandPlan, NetworkError> {
            unreachable!()
        }
        fn forget(&mut self, _: &str) -> Result<CommandPlan, NetworkError> {
            unreachable!()
        }
        fn set_radio(&mut self, _: bool) -> Result<CommandPlan, NetworkError> {
            unreachable!()
        }
    }

    let row = WifiNetwork {
        ssid: "Example\x1b\nNet".into(),
        signal: 81,
        security: "WPA2\u{0085}".into(),
        active: true,
    };
    let mut network = ScanBackend(row.clone());
    let model = view_model(Path::new("."), Screen::Network, &mut network);
    assert_eq!(
        model.lines,
        [
            "Network",
            "Wi-Fi: on",
            "Example\u{fffd}\u{fffd}Net | 81% | WPA2\u{fffd} | connected",
        ]
    );
    assert_eq!(network.0, row);
}

#[test]
fn display() {
    golden(Screen::Display, "display");
}
#[test]
fn power() {
    golden(Screen::Power, "power");
}
#[test]
fn status() {
    golden(Screen::Status, "status");
}
#[test]
fn about() {
    golden(Screen::About, "about");
}
#[test]
fn updates() {
    golden(Screen::Updates, "updates");
}
#[test]
fn binary_is_read_only_on_injected_tree() {
    let tree = Tree::new();
    let before = snapshot(&tree.0);
    for name in ["network", "display", "power", "status", "about", "updates"] {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_opos-settings"))
            .args(["--root", tree.0.to_str().unwrap(), "--screen", name])
            .output()
            .unwrap();
        assert!(output.status.success());
        if name == "network" {
            assert_eq!(
                String::from_utf8(output.stdout).unwrap(),
                "Network\nWi-Fi: unavailable\nNetworkManager is unavailable.\n"
            );
        } else {
            assert_eq!(
                output.stdout,
                fs::read(
                    Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join(format!("tests/fixtures/{name}.txt"))
                )
                .unwrap()
            );
        }
    }
    assert_eq!(snapshot(&tree.0), before);
    assert!(
        !std::process::Command::new(env!("CARGO_BIN_EXE_opos-settings"))
            .args(["--screen", "invalid"])
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[cfg(unix)]
#[test]
fn binary_reports_usage_for_non_utf8_switch_or_screen() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt, process::Command};

    let binary = env!("CARGO_BIN_EXE_opos-settings");
    let raw = OsStr::from_bytes(b"\xff");
    for args in [vec![raw], vec![OsStr::new("--screen"), raw]] {
        let output = Command::new(binary).args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stderr.starts_with(b"Usage: opos-settings "));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn binary_reads_non_utf8_root() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt, process::Command};

    let tree = Tree::new();
    let root = tree.0.join(OsStr::from_bytes(b"root-\xff"));
    fs::create_dir(&root).unwrap();
    copy(&tree.0.join("etc"), &root.join("etc"));
    let output = Command::new(env!("CARGO_BIN_EXE_opos-settings"))
        .arg("--root")
        .arg(root)
        .args(["--screen", "about"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, include_bytes!("fixtures/about.txt"));
}

#[test]
fn shared_battery_oracle_vectors() {
    use opos_settings_core::battery::{aggregate, BatteryError};

    for line in include_str!("../../../oracle/battery.tsv").lines().skip(2) {
        let fields: Vec<_> = line.split('\t').collect();
        let name = fields[0];
        let tree = Tree::new();
        let base = tree.0.join("sys/class/power_supply");
        fs::remove_dir_all(&base).unwrap();
        for (supply, encoded) in [
            ("bq27742-example0", fields[1]),
            ("bq27742-example1", fields[2]),
            ("pmic-example", fields[7]),
        ] {
            if encoded == "absent" {
                continue;
            }
            let path = base.join(supply);
            fs::create_dir_all(&path).unwrap();
            fs::write(path.join("type"), "Battery").unwrap();
            for (field, value) in ["charge_now", "charge_full", "status", "present", "stale"]
                .iter()
                .zip(encoded.split(','))
            {
                if value != "-" {
                    // A directory makes charge_full genuinely unreadable even as root.
                    if *field == "charge_full" && value == "invalid" {
                        fs::create_dir(path.join(field)).unwrap();
                    } else {
                        fs::write(path.join(field), value).unwrap();
                    }
                }
            }
        }
        let before = snapshot(&tree.0);
        let result = aggregate(&opos_sysfs::gauges(&tree.0));
        let mut network = NmcliBackend::new(FakeRunner::with(vec![]));
        let output = TextUi.render(&view_model(&tree.0, Screen::Power, &mut network));
        if fields[4] == "-" {
            let summary = result.unwrap();
            assert_eq!(summary.level, fields[3].parse::<u8>().unwrap(), "{name}");
            assert_eq!(format!("{:?}", summary.status), fields[5], "{name}");
            assert_eq!(summary.degraded, fields[6] == "true", "{name}");
            let quality = if summary.degraded {
                "degraded"
            } else {
                "readable"
            };
            assert!(
                output.contains(&format!(
                    "Battery: {}% | {} | {quality}",
                    fields[3], fields[5]
                )),
                "{name}: {output}"
            );
        } else {
            assert_eq!(fields[4], "NoValidChargePairs", "{name}");
            assert_eq!(result, Err(BatteryError::NoValidChargePairs), "{name}");
            assert!(output.contains("Battery unavailable:"), "{name}: {output}");
        }
        if fields[6] == "true" {
            assert!(!output.contains("readable"), "{name}: {output}");
        }
        assert_eq!(snapshot(&tree.0), before, "{name}");
    }
}
