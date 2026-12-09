// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{partitions::is_valid_name, safety};
use std::io::{self, Read, Write};
use std::process::{Command, Stdio};
use std::sync::Mutex;

pub struct Output {
    pub status: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}
pub struct StreamResult {
    pub status: i32,
    pub bytes: u64,
    pub stderr_tail: String,
}
pub trait Runner {
    fn run(&self, program: &str, args: &[String]) -> io::Result<Output>;
    fn stream(
        &self,
        program: &str,
        args: &[String],
        sink: &mut dyn Write,
    ) -> io::Result<StreamResult>;
}
#[derive(Default)]
pub struct WritePolicy {
    pub allow_persistent_boot_flash: bool,
    pub allow_rollback_restore: bool,
    /// Only `stage --execute` sets this: allows `adb push <file> /data/rootfs.img`.
    pub allow_rootfs_push: bool,
}
fn arguments(args: &[String]) -> Option<Vec<&str>> {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    if a.first() == Some(&"-s") {
        let s = a.get(1)?;
        if s.is_empty()
            || s.len() > 64
            || !s
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
        {
            return None;
        }
        Some(a[2..].to_vec())
    } else {
        Some(a)
    }
}
fn path(s: &str) -> bool {
    !s.is_empty() && !s.starts_with('-')
}
fn count(s: &str) -> bool {
    !s.starts_with('0')
        && !s.is_empty()
        && s.bytes().all(|b| b.is_ascii_digit())
        && s.parse::<u32>().is_ok_and(|n| (1..=24576).contains(&n))
}
fn named(script: &str, prefix: &str, suffix: &str) -> bool {
    script
        .strip_prefix(prefix)
        .and_then(|s| s.strip_suffix(suffix))
        .is_some_and(is_valid_name)
}
fn shell<'a>(a: &[&'a str]) -> Option<(&'a str, bool)> {
    match a {
        ["shell", s] => Some((s, false)),
        ["shell", "su", "-c", s] => Some((
            s.strip_prefix('\'')
                .and_then(|inner| inner.strip_suffix('\''))
                .unwrap_or(s),
            true,
        )),
        _ => None,
    }
}
fn restore_script(script: &str, writing: bool) -> bool {
    let prefix = if writing {
        "dd if=/data/local/tmp/opos-restore.img of=/dev/block/by-name/"
    } else {
        "dd if=/dev/block/by-name/"
    };
    let Some(rest) = script.strip_prefix(prefix) else {
        return false;
    };
    let Some((target, n)) = rest.split_once(" bs=4096 count=") else {
        return false;
    };
    let n = if writing {
        Some(n)
    } else {
        n.strip_suffix(" | sha256sum")
    };
    safety::rollback_writable(target) && n.is_some_and(count)
}
fn readonly(program: &str, a: &[&str]) -> bool {
    match program {
        "df" => matches!(a,["-Pk",p] if !p.is_empty()),
        "fastboot" => match a {
            ["devices"] | ["flashing", "get_unlock_ability"] | ["oem", "device-info"] => true,
            ["getvar", v] => [
                "all",
                "current-slot",
                "slot-count",
                "max-download-size",
                "product",
                "battery-level",
                "is-userspace",
                "unlocked",
                "version-bootloader",
                "secure",
                "unlock_ability",
                "slot-unbootable:a",
                "slot-unbootable:b",
                "slot-successful:a",
                "slot-successful:b",
                "slot-retry-count:a",
                "slot-retry-count:b",
            ]
            .contains(v),
            ["fetch", n, p] => is_valid_name(n) && path(p),
            _ => false,
        },
        "adb" => {
            if matches!(a, ["devices"] | ["get-state"]) {
                return true;
            }
            if let ["shell", "getprop", k] = a {
                return !k.is_empty()
                    && k.len() <= 64
                    && k.bytes().all(|b| {
                        b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b)
                    });
            }
            if let ["exec-out", "su", "-c", s] = a {
                return named(s, "dd if=/dev/block/by-name/", " bs=1048576");
            }
            if let Some((s, su)) = shell(a) {
                return s == "id -u"
                    || (!su && s == "cat /proc/mounts")
                    || named(s, "dd if=/dev/block/by-name/", " bs=2048 count=1")
                    || s == "sha256sum /data/local/tmp/opos-restore.img"
                    || s == "sha256sum /data/rootfs.img"
                    || s == "wc -c < /data/rootfs.img"
                    || restore_script(s, false)
                    || (su
                        && (s == "ls -l /dev/block/by-name"
                            || s == "cat /proc/partitions"
                            || named(s, "blockdev --getsize64 /dev/block/by-name/", "")));
            }
            false
        }
        _ => false,
    }
}
pub fn check_read_only(program: &str, args: &[String]) -> Result<(), String> {
    if let Some(b) = safety::hard_block_argv(program, args) {
        return Err(b.message());
    }
    let a = if program == "df" {
        Some(args.iter().map(String::as_str).collect())
    } else {
        arguments(args)
    };
    if a.is_some_and(|a| readonly(program, &a)) {
        Ok(())
    } else {
        Err("Command refused by read-only allowlist".into())
    }
}
/// Documented recovery: research section 2.1/2.2; zero-misc: research section 0.5/2.3.
pub fn check_install_write(
    program: &str,
    args: &[String],
    policy: &WritePolicy,
) -> Result<(), String> {
    if let Some(b) = safety::hard_block_argv(program, args) {
        return Err(b.message());
    }
    if check_read_only(program, args).is_ok() {
        return Ok(());
    }
    let a = arguments(args).ok_or("Invalid selector")?;
    let permitted = match program {
        "fastboot" => match a.as_slice() {
            ["-S", n, "flash", "userdata", p] => {
                !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) && path(p)
            }
            ["erase", "userdata"] | ["reboot"] => true,
            ["boot", p] => path(p),
            ["flash", t, p] if safety::rollback_writable(t) && path(p) => {
                if *t == "boot_a"
                    && !policy.allow_persistent_boot_flash
                    && !policy.allow_rollback_restore
                {
                    return Err("A persistent boot-partition install is a separate approval from Louis; a bootloader Device Error here is expected on this unit, so use fastbootd (research section 2.1)".into());
                }
                policy.allow_rollback_restore
                    || (*t == "boot_a" && policy.allow_persistent_boot_flash)
            }
            _ => false,
        },
        "adb" => match a.as_slice() {
            ["push", p, "/data/rootfs.img"] => policy.allow_rootfs_push && path(p),
            ["push", p, "/data/local/tmp/opos-restore.img"] => {
                policy.allow_rollback_restore && path(p)
            }
            ["reboot"] | ["reboot", "recovery" | "bootloader" | "fastboot"] => true,
            _ => shell(&a).is_some_and(|(s, _)| {
                s == "dd if=/dev/zero of=/dev/block/by-name/misc bs=2048 count=1"
                    || (policy.allow_rollback_restore && restore_script(s, true))
            }),
        },
        _ => false,
    };
    if permitted {
        Ok(())
    } else {
        Err("Command refused by install allowlist".into())
    }
}
fn denied(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message)
}
fn command(program: &str, args: &[String]) -> Command {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}
fn run_process(program: &str, args: &[String]) -> io::Result<Output> {
    let o = command(program, args).output()?;
    Ok(Output {
        status: o.status.code().unwrap_or(-1),
        stdout: o.stdout,
        stderr: o.stderr,
    })
}
fn tail(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    text.chars()
        .skip(text.chars().count().saturating_sub(2000))
        .collect()
}
fn stream_process(
    program: &str,
    args: &[String],
    sink: &mut dyn Write,
) -> io::Result<StreamResult> {
    let mut child = command(program, args).spawn()?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("missing stderr"))?;
    let reader = std::thread::spawn(move || -> io::Result<String> {
        let mut retained = Vec::new();
        let mut buf = [0; 8192];
        loop {
            let n = stderr.read(&mut buf)?;
            if n == 0 {
                break;
            }
            retained.extend_from_slice(&buf[..n]);
            // Four bytes per scalar plus boundary slack retains the final 2000 characters.
            let discard = retained.len().saturating_sub(8004);
            retained.drain(..discard);
        }
        Ok(tail(&retained))
    });
    let result: io::Result<u64> = (|| {
        let mut out = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("missing stdout"))?;
        let mut buf = vec![0; 1024 * 1024];
        let mut bytes = 0;
        loop {
            let n = out.read(&mut buf)?;
            if n == 0 {
                break;
            }
            sink.write_all(&buf[..n])?;
            bytes += n as u64;
        }
        Ok(bytes)
    })();
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait();
    let stderr_tail = reader
        .join()
        .map_err(|_| io::Error::other("stderr reader panicked"))??;
    Ok(StreamResult {
        status: status?.code().unwrap_or(-1),
        bytes: result?,
        stderr_tail,
    })
}
pub struct RealRunner;
pub struct InstallRunner {
    pub policy: WritePolicy,
}
macro_rules! real_runner {
    ($ty:ty,$check:expr) => {
        impl Runner for $ty {
            fn run(&self, p: &str, a: &[String]) -> io::Result<Output> {
                ($check)(self, p, a).map_err(denied)?;
                run_process(p, a)
            }
            fn stream(&self, p: &str, a: &[String], s: &mut dyn Write) -> io::Result<StreamResult> {
                ($check)(self, p, a).map_err(denied)?;
                stream_process(p, a, s)
            }
        }
    };
}
real_runner!(RealRunner, |_: &RealRunner, p, a| check_read_only(p, a));
real_runner!(
    InstallRunner,
    |r: &InstallRunner, p, a| check_install_write(p, a, &r.policy)
);
#[derive(Clone)]
pub enum MockReply {
    Out {
        status: i32,
        stdout: Vec<u8>,
        stderr: Vec<u8>,
    },
    Io(String),
}
#[derive(Default)]
struct MockState {
    replies: Vec<(Vec<String>, MockReply)>,
    calls: Vec<Vec<String>>,
}
pub struct MockRunner {
    state: Mutex<MockState>,
    policy: Option<WritePolicy>,
}
impl Default for MockRunner {
    fn default() -> Self {
        Self::new()
    }
}
impl MockRunner {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(MockState::default()),
            policy: None,
        }
    }
    pub fn new_install(policy: WritePolicy) -> Self {
        Self {
            policy: Some(policy),
            ..Self::new()
        }
    }
    pub fn on(&self, argv_prefix: &[&str], reply: MockReply) {
        self.state
            .lock()
            .unwrap()
            .replies
            .push((argv_prefix.iter().map(|s| s.to_string()).collect(), reply));
    }
    pub fn calls(&self) -> Vec<Vec<String>> {
        self.state.lock().unwrap().calls.clone()
    }
    pub fn call_count(&self) -> usize {
        self.state.lock().unwrap().calls.len()
    }
}
impl Runner for MockRunner {
    fn run(&self, p: &str, a: &[String]) -> io::Result<Output> {
        let argv: Vec<String> = std::iter::once(p.to_string())
            .chain(a.iter().cloned())
            .collect();
        let mut state = self.state.lock().unwrap();
        state.calls.push(argv.clone());
        match &self.policy {
            Some(policy) => check_install_write(p, a, policy),
            None => check_read_only(p, a),
        }
        .map_err(denied)?;
        let reply = state
            .replies
            .iter()
            .filter(|(prefix, _)| argv.starts_with(prefix))
            .max_by_key(|(prefix, _)| prefix.len())
            .map(|(_, reply)| reply.clone());
        match reply {
            Some(MockReply::Out {
                status,
                stdout,
                stderr,
            }) => Ok(Output {
                status,
                stdout,
                stderr,
            }),
            Some(MockReply::Io(s)) => Err(io::Error::other(s)),
            None => Err(io::Error::new(io::ErrorKind::NotFound, "No mock reply")),
        }
    }
    fn stream(&self, p: &str, a: &[String], sink: &mut dyn Write) -> io::Result<StreamResult> {
        let out = self.run(p, a)?;
        sink.write_all(&out.stdout)?;
        Ok(StreamResult {
            status: out.status,
            bytes: out.stdout.len() as u64,
            stderr_tail: tail(&out.stderr),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }
    fn variants(a: &[&str]) -> Vec<Vec<String>> {
        vec![args(a), args(&[&["-s", "<SERIAL>"][..], a].concat())]
    }
    // The placeholder is not a valid selector; use a non-identifying synthetic value.
    fn selected(a: &[&str]) -> Vec<Vec<String>> {
        let mut v = variants(a);
        v[1][1] = "test".into();
        v
    }
    #[test]
    fn readonly_shapes() {
        let mut cases: Vec<(&str, Vec<&str>)> = vec![
            ("adb", vec!["devices"]),
            ("adb", vec!["get-state"]),
            ("adb", vec!["shell", "getprop", "ro.product.name"]),
            ("fastboot", vec!["devices"]),
            ("fastboot", vec!["flashing", "get_unlock_ability"]),
            ("fastboot", vec!["oem", "device-info"]),
            ("fastboot", vec!["fetch", "boot_a", "out.img"]),
        ];
        for v in [
            "all",
            "current-slot",
            "slot-count",
            "max-download-size",
            "product",
            "battery-level",
            "is-userspace",
            "unlocked",
            "version-bootloader",
            "secure",
            "unlock_ability",
            "slot-unbootable:a",
            "slot-unbootable:b",
            "slot-successful:a",
            "slot-successful:b",
            "slot-retry-count:a",
            "slot-retry-count:b",
        ] {
            cases.push(("fastboot", vec!["getvar", v]));
        }
        for script in [
            "id -u",
            "ls -l /dev/block/by-name",
            "cat /proc/partitions",
            "blockdev --getsize64 /dev/block/by-name/boot_a",
            "dd if=/dev/block/by-name/misc bs=2048 count=1",
            "sha256sum /data/local/tmp/opos-restore.img",
            "dd if=/dev/block/by-name/boot_a bs=4096 count=24576 | sha256sum",
        ] {
            cases.push(("adb", vec!["shell", "su", "-c", script]));
        }
        for script in [
            "id -u",
            "dd if=/dev/block/by-name/misc bs=2048 count=1",
            "sha256sum /data/local/tmp/opos-restore.img",
            "dd if=/dev/block/by-name/dtbo_b bs=4096 count=1 | sha256sum",
        ] {
            cases.push(("adb", vec!["shell", script]));
        }
        cases.push((
            "adb",
            vec![
                "exec-out",
                "su",
                "-c",
                "dd if=/dev/block/by-name/persist bs=1048576",
            ],
        ));
        for (p, a) in cases {
            for a in selected(&a) {
                assert!(check_read_only(p, &a).is_ok(), "{p} {a:?}");
                assert!(
                    check_install_write(p, &a, &WritePolicy::default()).is_ok(),
                    "install {p} {a:?}"
                );
            }
        }
        assert!(check_read_only("df", &args(&["-Pk", "/tmp"])).is_ok(), "df");
    }
    #[test]
    fn quoted_su_scripts_are_checked_as_their_inner_script() {
        assert!(check_read_only("adb", &args(&["shell", "su", "-c", "'id -u'"])).is_ok());
        for script in [
            "'id -u'; reboot'",
            "'id -u; reboot'",
            "'sgdisk --print /dev/block/sda'",
        ] {
            assert!(
                check_read_only("adb", &args(&["shell", "su", "-c", script])).is_err(),
                "{script}"
            );
        }
    }
    #[test]
    fn install_shapes() {
        for (p, a) in [
            (
                "fastboot",
                vec!["-S", "1048576", "flash", "userdata", "u.img"],
            ),
            ("fastboot", vec!["erase", "userdata"]),
            ("fastboot", vec!["boot", "t.img"]),
            ("fastboot", vec!["reboot"]),
            ("adb", vec!["reboot"]),
            ("adb", vec!["reboot", "recovery"]),
            ("adb", vec!["reboot", "bootloader"]),
            ("adb", vec!["reboot", "fastboot"]),
            (
                "adb",
                vec![
                    "shell",
                    "dd if=/dev/zero of=/dev/block/by-name/misc bs=2048 count=1",
                ],
            ),
            (
                "adb",
                vec![
                    "shell",
                    "su",
                    "-c",
                    "dd if=/dev/zero of=/dev/block/by-name/misc bs=2048 count=1",
                ],
            ),
        ] {
            for a in selected(&a) {
                assert!(check_read_only(p, &a).is_err(), "readonly {p} {a:?}");
                assert!(
                    check_install_write(p, &a, &WritePolicy::default()).is_ok(),
                    "install {p} {a:?}"
                );
            }
        }
    }
    #[test]
    fn rootfs_push_needs_its_own_policy() {
        let push = ["push", "r.img", "/data/rootfs.img"];
        for a in selected(&push) {
            assert!(check_install_write("adb", &a, &WritePolicy::default()).is_err());
            assert!(check_install_write(
                "adb",
                &a,
                &WritePolicy {
                    allow_persistent_boot_flash: true,
                    allow_rollback_restore: true,
                    allow_rootfs_push: false,
                }
            )
            .is_err());
            assert!(check_install_write(
                "adb",
                &a,
                &WritePolicy {
                    allow_rootfs_push: true,
                    ..WritePolicy::default()
                }
            )
            .is_ok());
        }
        for a in selected(&["push", "r.img", "/data/other.img"]) {
            let policy = WritePolicy {
                allow_rootfs_push: true,
                ..WritePolicy::default()
            };
            assert!(check_install_write("adb", &a, &policy).is_err());
        }
    }
    #[test]
    fn set_active_is_never_allowed() {
        for a in [
            vec!["set_active", "a"],
            vec!["set_active", "b"],
            vec!["--set-active=a"],
            vec!["--set-active=b"],
            vec!["-a"],
            vec!["-ab"],
            vec!["--set-a=b"],
        ] {
            for a in selected(&a) {
                assert!(check_read_only("fastboot", &a).is_err(), "readonly {a:?}");
                for policy in [
                    WritePolicy::default(),
                    WritePolicy {
                        allow_persistent_boot_flash: true,
                        allow_rollback_restore: true,
                        allow_rootfs_push: false,
                    },
                ] {
                    assert!(
                        check_install_write("fastboot", &a, &policy).is_err(),
                        "install {a:?}"
                    );
                }
            }
        }
    }
    #[test]
    fn rootfs_stage_verification_shapes_are_read_only_and_exact() {
        for s in [
            "sha256sum /data/rootfs.img",
            "wc -c < /data/rootfs.img",
            "cat /proc/mounts",
        ] {
            for a in selected(&["shell", s]) {
                assert!(check_read_only("adb", &a).is_ok(), "{a:?}");
            }
        }
        for s in [
            "sha256sum /data/rootfs.img /data/other",
            "wc -c < /data/other.img",
            "rm /data/rootfs.img",
        ] {
            for a in selected(&["shell", s]) {
                assert!(check_read_only("adb", &a).is_err(), "{a:?}");
            }
        }
    }
    #[test]
    fn rollback_gates() {
        for target in ["boot_a", "boot_b", "dtbo_a", "dtbo_b"] {
            for a in selected(&["flash", target, "x.img"]) {
                assert!(
                    check_install_write("fastboot", &a, &WritePolicy::default()).is_err(),
                    "default {target}"
                );
                assert!(
                    check_install_write(
                        "fastboot",
                        &a,
                        &WritePolicy {
                            allow_rollback_restore: true,
                            allow_rootfs_push: false,
                            ..Default::default()
                        }
                    )
                    .is_ok(),
                    "rollback {target}"
                );
                assert_eq!(
                    check_install_write(
                        "fastboot",
                        &a,
                        &WritePolicy {
                            allow_persistent_boot_flash: true,
                            ..Default::default()
                        }
                    )
                    .is_ok(),
                    target == "boot_a",
                    "persistent {target}"
                );
            }
            let script = format!("dd if=/data/local/tmp/opos-restore.img of=/dev/block/by-name/{target} bs=4096 count=24576");
            for shape in [
                vec!["shell", script.as_str()],
                vec!["shell", "su", "-c", script.as_str()],
            ] {
                for a in selected(&shape) {
                    assert!(
                        check_install_write("adb", &a, &WritePolicy::default()).is_err(),
                        "default {a:?}"
                    );
                    assert!(
                        check_install_write(
                            "adb",
                            &a,
                            &WritePolicy {
                                allow_rollback_restore: true,
                                allow_rootfs_push: false,
                                ..Default::default()
                            }
                        )
                        .is_ok(),
                        "rollback {a:?}"
                    );
                }
            }
        }
        for a in selected(&["push", "x.img", "/data/local/tmp/opos-restore.img"]) {
            assert!(
                check_install_write("adb", &a, &WritePolicy::default()).is_err(),
                "push default"
            );
            assert!(
                check_install_write(
                    "adb",
                    &a,
                    &WritePolicy {
                        allow_rollback_restore: true,
                        allow_rootfs_push: false,
                        ..Default::default()
                    }
                )
                .is_ok(),
                "push rollback"
            );
        }
        let message = check_install_write(
            "fastboot",
            &args(&["flash", "boot_a", "x.img"]),
            &WritePolicy::default(),
        )
        .unwrap_err();
        for text in [
            "separate approval from Louis",
            "Device Error",
            "fastbootd",
            "research section 2.1",
        ] {
            assert!(message.contains(text), "{text}");
        }
    }
    #[test]
    fn refused_shapes_all_policies() {
        for (p, a) in [
            ("fastboot", vec!["flashing", "lock"]),
            ("fastboot", vec!["flashing", "lock_critical"]),
            ("fastboot", vec!["flashing", "unlock"]),
            ("fastboot", vec!["erase", "avb_custom_key"]),
            ("fastboot", vec!["flash", "vbmeta_a", "v.img"]),
            ("fastboot", vec!["flash", "vbmeta_b", "v.img"]),
            ("fastboot", vec!["flash", "vbmeta_system_b", "v.img"]),
            ("fastboot", vec!["flash", "xbl_config_b", "x.img"]),
            ("fastboot", vec!["flash", "xbl_a", "x.img"]),
            ("fastboot", vec!["erase", "persist"]),
            (
                "fastboot",
                vec!["--disable-verity", "flash", "vbmeta", "v.img"],
            ),
            ("fastboot", vec!["oem", "unlock"]),
            (
                "adb",
                vec!["shell", "su", "-c", "sgdisk --print /dev/block/sda"],
            ),
            ("adb", vec!["shell", "su", "-c", "qbootctl -a"]),
            ("adb", vec!["shell", "su", "-c", "id -u; reboot"]),
            ("adb", vec!["shell", "id -u; reboot"]),
            (
                "adb",
                vec![
                    "exec-out",
                    "su",
                    "-c",
                    "dd if=/dev/block/by-name/../../x bs=1048576",
                ],
            ),
            (
                "adb",
                vec![
                    "shell",
                    "su",
                    "-c",
                    "dd if=/dev/zero of=/dev/block/by-name/persist bs=2048 count=1",
                ],
            ),
            (
                "adb",
                vec![
                    "shell",
                    "dd if=/dev/zero of=/dev/block/by-name/persist bs=2048 count=1",
                ],
            ),
            ("adb", vec!["root"]),
            ("adb", vec!["remount"]),
            ("adb", vec!["sideload", "x"]),
            ("sh", vec!["-c", "x"]),
            ("systemctl", vec!["reboot"]),
        ] {
            for a in selected(&a) {
                assert!(check_read_only(p, &a).is_err(), "readonly {p} {a:?}");
                for persistent in [false, true] {
                    for rollback in [false, true] {
                        assert!(
                            check_install_write(
                                p,
                                &a,
                                &WritePolicy {
                                    allow_persistent_boot_flash: persistent,
                                    allow_rollback_restore: rollback,
                                    allow_rootfs_push: false,
                                }
                            )
                            .is_err(),
                            "install {p} {a:?}"
                        );
                    }
                }
            }
        }
        for t in ["boot_a", "userdata", "vbmeta_a"] {
            for n in [
                "",
                " count=0",
                " count=01",
                " count=24577",
                " count=-1",
                " count=1 extra",
            ] {
                let s = format!(
                    "dd if=/data/local/tmp/opos-restore.img of=/dev/block/by-name/{t} bs=4096{n}"
                );
                assert!(
                    check_install_write(
                        "adb",
                        &args(&["shell", &s]),
                        &WritePolicy {
                            allow_rollback_restore: true,
                            allow_rootfs_push: false,
                            ..Default::default()
                        }
                    )
                    .is_err(),
                    "{s}"
                );
            }
        }
        for s in ["", "bad/selector", &"x".repeat(65)] {
            assert!(
                check_read_only("adb", &args(&["-s", s, "devices"])).is_err(),
                "selector {s}"
            );
        }
    }
    #[test]
    fn real_refusal_does_not_spawn() {
        let e = RealRunner
            .run("fastboot", &args(&["flash", "boot_a", "x.img"]))
            .err()
            .unwrap();
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied, "real refusal");
        let e = RealRunner
            .stream("fastboot", &args(&["flashing", "lock"]), &mut Vec::new())
            .err()
            .unwrap();
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied, "stream refusal");
        assert!(e.to_string().contains("research"), "citation");
    }
    #[test]
    fn mock_replies_and_recording() {
        let mock = MockRunner::new();
        mock.on(&["adb"], MockReply::Io("broad".into()));
        mock.on(
            &["adb", "devices"],
            MockReply::Out {
                status: 7,
                stdout: b"data".to_vec(),
                stderr: "é".repeat(2001).into_bytes(),
            },
        );
        let mut sink = Vec::new();
        let result = mock.stream("adb", &args(&["devices"]), &mut sink).unwrap();
        assert_eq!(sink, b"data", "stdout");
        assert_eq!(result.bytes, 4, "bytes");
        assert_eq!(result.status, 7, "status");
        assert_eq!(result.stderr_tail.chars().count(), 2000, "tail");
        assert!(mock.run("adb", &args(&["get-state"])).is_err(), "io reply");
        assert_eq!(
            mock.run("fastboot", &args(&["devices"]))
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::NotFound,
            "unmatched"
        );
        assert_eq!(
            mock.run("adb", &args(&["reboot"])).err().unwrap().kind(),
            io::ErrorKind::PermissionDenied,
            "refused"
        );
        assert_eq!(mock.call_count(), 4, "record count");
        assert_eq!(mock.calls()[3], args(&["adb", "reboot"]), "record refused");
        let install = MockRunner::new_install(WritePolicy {
            allow_persistent_boot_flash: true,
            allow_rollback_restore: true,
            allow_rootfs_push: false,
        });
        assert_eq!(
            install
                .stream(
                    "fastboot",
                    &args(&["flash", "vbmeta_a", "v.img"]),
                    &mut Vec::new()
                )
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::PermissionDenied,
            "install hard block"
        );
        assert_eq!(install.call_count(), 1, "install refused recorded");
    }
}
