// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]

use opos_settings_core::{
    battery::{Gauge, Status},
    brightness::panel_value,
    read::small_text,
};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteEntry {
    pub path: PathBuf,
    pub contents: String,
}
pub type WritePlan = Vec<WriteEntry>;
fn text(path: impl AsRef<Path>) -> Option<String> {
    small_text(path).ok().map(|s| s.trim().to_owned())
}
fn number<T: std::str::FromStr>(path: impl AsRef<Path>) -> Option<T> {
    text(path)?.parse().ok()
}
fn entries(path: &Path) -> Vec<PathBuf> {
    let mut result: Vec<_> = fs::read_dir(path)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    result.sort();
    result
}
pub fn brightness_plan(root: &Path, level: i32) -> WritePlan {
    ["panel0-backlight", "panel1-backlight"]
        .iter()
        .filter_map(|name| {
            let path = root
                .join("sys/class/backlight")
                .join(name)
                .join("brightness");
            path.is_file().then(|| WriteEntry {
                path,
                contents: format!("{}\n", panel_value(level)),
            })
        })
        .collect()
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backlight {
    pub name: String,
    pub raw: Option<u32>,
    pub maximum: Option<u32>,
}
pub fn backlights(root: &Path) -> Vec<Backlight> {
    ["panel0-backlight", "panel1-backlight"]
        .iter()
        .filter_map(|name| {
            let p = root.join("sys/class/backlight").join(name);
            p.is_dir().then(|| Backlight {
                name: (*name).into(),
                raw: number(p.join("brightness")),
                maximum: number(p.join("max_brightness")),
            })
        })
        .collect()
}
/// Synthetic fixtures may mark a gauge stale with stale=1. A driver has no universal
/// freshness timestamp; unreadable status or charge_now also degrades the reading.
pub fn gauges(root: &Path) -> Vec<Gauge> {
    let supplies = entries(&root.join("sys/class/power_supply"));
    let is_duo_gauge = |path: &PathBuf| {
        path.file_name()
            .is_some_and(|name| name.as_encoded_bytes().starts_with(b"bq27742"))
    };
    let has_duo_gauges = supplies.iter().any(is_duo_gauge);
    supplies
        .into_iter()
        .filter(|p| !has_duo_gauges || is_duo_gauge(p))
        .filter_map(|p| {
            if (!has_duo_gauges && text(p.join("type")).as_deref() != Some("Battery"))
                || text(p.join("present")).as_deref() == Some("0")
            {
                return None;
            }
            let charge_full = number(p.join("charge_full"))?;
            let status = text(p.join("status"));
            Some(Gauge {
                name: p.file_name()?.to_string_lossy().into_owned(),
                charge_full,
                charge_now: number::<i128>(p.join("charge_now"))
                    .and_then(|now| u64::try_from(now.max(0)).ok()),
                charge_full_design: number(p.join("charge_full_design")),
                stale: text(p.join("stale")).as_deref() == Some("1") || status.is_none(),
                status: Status::parse(status.as_deref().unwrap_or("")),
                temperature: number(p.join("temp")),
                health: text(p.join("health")),
            })
        })
        .collect()
}
pub fn modem_off_plan(root: &Path) -> WritePlan {
    entries(&root.join("sys/class/rfkill"))
        .into_iter()
        .filter_map(|p| {
            let path = p.join("soft");
            (text(p.join("type")).as_deref() == Some("wwan") && path.is_file()).then(|| {
                WriteEntry {
                    path,
                    contents: "1\n".into(),
                }
            })
        })
        .collect()
}
/// Explicit opt-in executor. The settings binary never calls this function.
/// Canonicalize every target before any write to reject traversal and symlink escapes.
/// The injected root must be trusted and must not be modified concurrently.
pub fn apply_plan(root: &Path, plan: &[WriteEntry]) -> io::Result<()> {
    let root = root.canonicalize()?;
    let targets: Vec<_> = plan
        .iter()
        .map(|entry| {
            let path = entry.path.canonicalize()?;
            if !path.starts_with(&root) || !path.is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "write target outside injected root",
                ));
            }
            Ok(path)
        })
        .collect::<io::Result<_>>()?;
    for (entry, target) in plan.iter().zip(targets) {
        fs::write(target, &entry.contents)?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    struct Tree(PathBuf);
    impl Tree {
        fn new() -> Self {
            let p = std::env::temp_dir().join(format!(
                "opos-sysfs-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&p).unwrap();
            Self(p)
        }
        fn put(&self, p: &str, s: &str) {
            let p = self.0.join(p);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, s).unwrap();
        }
    }
    impl Drop for Tree {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
    #[cfg(unix)]
    #[test]
    fn text_rejects_fifo_without_blocking() {
        use std::{process::Command, sync::mpsc, thread, time::Duration};

        let tree = Tree::new();
        let fifo = tree.0.join("fifo");
        assert!(Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success());
        let (send, receive) = mpsc::channel();
        thread::spawn(move || {
            let _ = send.send(text(fifo));
        });
        assert_eq!(receive.recv_timeout(Duration::from_secs(3)), Ok(None));
    }

    #[test]
    fn text_size_limit() {
        let tree = Tree::new();
        let exact = "x".repeat(64 * 1024);
        tree.put("exact", &exact);
        tree.put("oversized", &format!("{exact}x"));
        assert_eq!(text(tree.0.join("exact")), Some(exact));
        assert!(
            text(tree.0.join("oversized")).is_none(),
            "oversized sysfs text was readable"
        );
    }

    #[cfg(unix)]
    #[test]
    fn text_follows_regular_file_symlink() {
        let tree = Tree::new();
        tree.put("value", " 7\n");
        let link = tree.0.join("link");
        std::os::unix::fs::symlink("value", &link).unwrap();
        assert_eq!(text(link).as_deref(), Some("7"));
    }
    #[test]
    fn plans_and_readers() {
        let t = Tree::new();
        for name in ["panel0-backlight", "panel1-backlight", "backlight"] {
            t.put(&format!("sys/class/backlight/{name}/brightness"), "7");
        }
        let plan = brightness_plan(&t.0, 128);
        assert_eq!(plan.len(), 2);
        assert_eq!(plan[0].contents, plan[1].contents);
        apply_plan(&t.0, &plan).unwrap();
        assert_eq!(
            text(t.0.join("sys/class/backlight/backlight/brightness")).unwrap(),
            "7"
        );
        assert_eq!(backlights(&t.0).len(), 2);
        fs::remove_file(&plan[1].path).unwrap();
        assert_eq!(brightness_plan(&t.0, 128).len(), 1);
        for (name, kind) in [("ExampleRadio", "wwan"), ("ExampleOther", "wlan")] {
            t.put(&format!("sys/class/rfkill/{name}/type"), kind);
            t.put(&format!("sys/class/rfkill/{name}/soft"), "0");
        }
        let plan = modem_off_plan(&t.0);
        assert_eq!(plan.len(), 1);
        apply_plan(&t.0, &plan).unwrap();
        assert_eq!(
            text(t.0.join("sys/class/rfkill/ExampleRadio/soft")).unwrap(),
            "1"
        );
    }
    #[test]
    fn battery_selection() {
        let t = Tree::new();
        for name in ["ExampleGaugeA", "ExampleGaugeB", "ExamplePmic"] {
            t.put(&format!("sys/class/power_supply/{name}/type"), "Battery");
        }
        for (name, full, design) in [
            ("ExampleGaugeA", "2764000", "2707"),
            ("ExampleGaugeB", "756000", "755"),
        ] {
            let base = format!("sys/class/power_supply/{name}");
            for (file, value) in [
                ("charge_full", full),
                ("charge_full_design", design),
                ("charge_now", full),
                ("status", "Full"),
                ("temp", "250"),
                ("health", "Good"),
            ] {
                t.put(&format!("{base}/{file}"), value);
            }
        }
        let g = gauges(&t.0);
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].temperature, Some(250));
        assert_eq!(g[0].health.as_deref(), Some("Good"));
        t.put("sys/class/power_supply/ExampleGaugeA/stale", "1");
        assert!(
            opos_settings_core::battery::aggregate(&gauges(&t.0))
                .unwrap()
                .degraded
        );
    }
    #[test]
    fn duo_selection_uses_name_even_without_type() {
        let tree = Tree::new();
        tree.put("sys/class/power_supply/pmic/type", "Battery");
        tree.put("sys/class/power_supply/pmic/charge_full", "200");
        tree.put("sys/class/power_supply/bq27742-example/charge_full", "100");
        let selected = gauges(&tree.0);
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].name, "bq27742-example");

        tree.put("sys/class/power_supply/bq27742-example/present", "0");
        assert!(gauges(&tree.0).is_empty());
    }
    #[test]
    fn refuses_escape_before_any_write() {
        let t = Tree::new();
        let outside = Tree::new();
        t.put("target", "before");
        outside.put("target", "outside");
        let plan = vec![
            WriteEntry {
                path: t.0.join("target"),
                contents: "after".into(),
            },
            WriteEntry {
                path: outside.0.join("target"),
                contents: "bad".into(),
            },
        ];
        assert!(apply_plan(&t.0, &plan).is_err());
        assert_eq!(text(t.0.join("target")).unwrap(), "before");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.0.join("target"), t.0.join("link")).unwrap();
            assert!(apply_plan(
                &t.0,
                &[WriteEntry {
                    path: t.0.join("link"),
                    contents: "bad".into()
                }]
            )
            .is_err());
        }
    }
}
