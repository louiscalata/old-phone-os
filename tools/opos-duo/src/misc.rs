// SPDX-License-Identifier: GPL-3.0-or-later

//! "OPOS Duo research section 0.5 and 2.3 (BCB poison)"
//! "raw SAFETY.md: zero the first 2 KB of misc from a RAM-booted recovery"

use crate::{runner::Runner, validate::VerifiedBackup};
use std::{
    fmt,
    fs::File,
    io::{self, Read, Write},
    path::Path,
};

pub const BCB_LEN: usize = 2048;

const COMMAND_LEN: usize = 32;
const RECOVERY_OFFSET: usize = 64;
const RECOVERY_LEN: usize = 768;
const READ_SCRIPT: &str = "dd if=/dev/block/by-name/misc bs=2048 count=1";
const ZERO_SCRIPT: &str = "dd if=/dev/zero of=/dev/block/by-name/misc bs=2048 count=1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MiscState {
    Clean,
    ParkingBrake,
    Poisoned { command: String, recovery: String },
    OtherPending { command: String },
    TooShort { len: usize },
}

impl MiscState {
    pub fn describe(&self) -> String {
        match self {
            Self::Clean => "The misc bootloader control block is clean.".into(),
            Self::ParkingBrake => {
                "The misc bootloader control block contains the documented bootloader parking brake."
                    .into()
            }
            Self::Poisoned { .. } => "The bootloader will reject every image on both slots until misc is zeroed, and a verified backup of misc is required first.".into(),
            Self::OtherPending { command } if command.is_empty() => {
                "The misc bootloader control block has non-zero data with no command.".into()
            }
            Self::OtherPending { command } => {
                format!("The misc bootloader control block has pending command {command}.")
            }
            Self::TooShort { len } => {
                format!("The misc image is too short at {len} bytes.")
            }
        }
    }
}

fn nul_text(bytes: &[u8]) -> String {
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

pub fn inspect_misc(bytes: &[u8]) -> MiscState {
    if bytes.len() < BCB_LEN {
        return MiscState::TooShort { len: bytes.len() };
    }

    let bcb = &bytes[..BCB_LEN];
    if bcb.iter().all(|byte| *byte == 0) {
        return MiscState::Clean;
    }

    let command = nul_text(&bcb[..COMMAND_LEN]);
    if command == "bootonce-bootloader" {
        return MiscState::ParkingBrake;
    }

    if command == "boot-recovery" {
        let recovery = nul_text(&bcb[RECOVERY_OFFSET..RECOVERY_OFFSET + RECOVERY_LEN]);
        if recovery.contains("--prompt_and_wipe_data") || recovery.contains("--wipe_data") {
            return MiscState::Poisoned { command, recovery };
        }
        return MiscState::OtherPending { command };
    }

    MiscState::OtherPending { command }
}

pub fn inspect_misc_file(path: &Path) -> io::Result<MiscState> {
    let mut bytes = Vec::with_capacity(BCB_LEN);
    File::open(path)?
        .take(BCB_LEN as u64)
        .read_to_end(&mut bytes)?;
    Ok(inspect_misc(&bytes))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootMode {
    Su,
    RecoveryShell,
}

pub struct ZeroMiscFlags {
    pub root_mode: RootMode,
    pub execute: bool,
    pub allow_device_writes: bool,
    pub confirmation: Option<String>,
}

pub fn zero_misc_token(manifest_sha256: &str) -> String {
    format!(
        "ZERO-MISC-{}",
        manifest_sha256.chars().take(12).collect::<String>()
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MiscError {
    Refused(String),
    NotConfirmed(String),
    Device(String),
    NotZeroAfter(String),
}

impl fmt::Display for MiscError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(message)
            | Self::NotConfirmed(message)
            | Self::Device(message)
            | Self::NotZeroAfter(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for MiscError {}

fn adb_args(serial: Option<&str>, root_mode: RootMode, script: &str) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(serial) = serial {
        args.push("-s".into());
        args.push(serial.into());
    }
    args.push("shell".into());
    match root_mode {
        RootMode::Su => {
            args.push("su".into());
            args.push("-c".into());
            // `adb shell` joins its arguments with spaces and hands them to the device's
            // `sh -c`, so the script must stay one shell word for `su -c`.
            args.push(format!("'{}'", script.replace('\'', "'\\''")));
        }
        RootMode::RecoveryShell => args.push(script.into()),
    }
    args
}

fn device_error(context: &str, error: impl fmt::Display) -> MiscError {
    MiscError::Device(format!("{context}: {error}"))
}

fn valid_manifest_sha256(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn read_live_misc(
    runner: &dyn Runner,
    serial: Option<&str>,
    root_mode: RootMode,
) -> Result<MiscState, MiscError> {
    let args = adb_args(serial, root_mode, READ_SCRIPT);
    let output = runner
        .run("adb", &args)
        .map_err(|error| device_error("could not read live misc", error))?;
    if output.status != 0 {
        return Err(MiscError::Device(format!(
            "could not read live misc: adb exited with status {}",
            output.status
        )));
    }
    if output.stdout.len() != BCB_LEN {
        return Err(MiscError::Device(format!(
            "could not read live misc: expected {BCB_LEN} bytes, received {}",
            output.stdout.len()
        )));
    }
    Ok(inspect_misc(&output.stdout))
}

fn log_line(log: &mut dyn Write, text: &str) -> Result<(), MiscError> {
    writeln!(log, "{text}").map_err(|error| device_error("could not write log", error))
}

/// Performs the read-only live inspection even when `execute` is false.
pub fn zero_misc(
    runner: &dyn Runner,
    serial: Option<&str>,
    backup: &VerifiedBackup,
    flags: &ZeroMiscFlags,
    log: &mut dyn Write,
) -> Result<(), MiscError> {
    if !valid_manifest_sha256(&backup.manifest_sha256) {
        return Err(MiscError::Refused(
            "The verified backup manifest hash must be 64 lowercase hexadecimal characters.".into(),
        ));
    }

    let misc_image = backup.misc_image.as_ref().ok_or_else(|| {
        MiscError::Refused(
            "A verified backup containing misc is required before zeroing misc.".into(),
        )
    })?;

    let backup_state = inspect_misc_file(misc_image)
        .map_err(|error| device_error("could not inspect backed-up misc", error))?;
    log_line(log, &format!("backed-up misc: {}", backup_state.describe()))?;
    if matches!(backup_state, MiscState::TooShort { .. }) {
        return Err(MiscError::Refused(
            "The backed-up misc image is too short to hold the bootloader control block.".into(),
        ));
    }

    let live_state = read_live_misc(runner, serial, flags.root_mode)?;
    if !matches!(live_state, MiscState::Poisoned { .. }) {
        log_line(log, "misc is not poisoned: nothing to do")?;
        return Ok(());
    }

    let token = zero_misc_token(&backup.manifest_sha256);
    if !flags.execute {
        log_line(
            log,
            &format!("dry run: planned write command: {ZERO_SCRIPT}"),
        )?;
        log_line(log, &format!("dry run: confirmation token: {token}"))?;
        return Ok(());
    }

    if !flags.allow_device_writes {
        return Err(MiscError::NotConfirmed(
            "Device writes are not enabled for zero-misc.".into(),
        ));
    }
    if flags.confirmation.as_deref() != Some(token.as_str()) {
        return Err(MiscError::NotConfirmed(
            "The zero-misc confirmation token does not match the verified backup manifest.".into(),
        ));
    }

    let id_args = adb_args(serial, flags.root_mode, "id -u");
    let id_output = runner
        .run("adb", &id_args)
        .map_err(|error| device_error("could not verify shell uid", error))?;
    if id_output.status != 0 || String::from_utf8_lossy(&id_output.stdout).trim() != "0" {
        return Err(MiscError::Device(
            "The shell uid is not root before zeroing misc.".into(),
        ));
    }

    let write_args = adb_args(serial, flags.root_mode, ZERO_SCRIPT);
    let write_output = runner
        .run("adb", &write_args)
        .map_err(|error| device_error("could not zero misc", error))?;
    if write_output.status != 0 {
        return Err(MiscError::Device(format!(
            "could not zero misc: adb exited with status {}",
            write_output.status
        )));
    }

    let after = read_live_misc(runner, serial, flags.root_mode)?;
    if after != MiscState::Clean {
        return Err(MiscError::NotZeroAfter(format!(
            "misc was not clean after zeroing: {}",
            after.describe()
        )));
    }

    log_line(log, "misc was zeroed and verified clean")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        runner::{
            check_install_write, MockReply, MockRunner, Output, Runner, StreamResult, WritePolicy,
        },
        sha256,
        validate::verify_backup_dir,
    };
    use std::{
        collections::VecDeque,
        fs, io,
        path::PathBuf,
        sync::{
            atomic::{AtomicUsize, Ordering},
            Mutex,
        },
    };

    static TEMP_SEQUENCE: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir() -> PathBuf {
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "opos-duo-misc-test-{}-{sequence}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn poisoned_bcb() -> Vec<u8> {
        let mut bytes = vec![0; BCB_LEN];
        bytes[..13].copy_from_slice(b"boot-recovery");
        let recovery = b"recovery\n--prompt_and_wipe_data\n--locale=en_US";
        bytes[RECOVERY_OFFSET..RECOVERY_OFFSET + recovery.len()].copy_from_slice(recovery);
        bytes
    }

    fn backup_dir() -> (PathBuf, VerifiedBackup) {
        let dir = temp_dir();
        let misc = poisoned_bcb();
        fs::write(dir.join("misc.img"), &misc).unwrap();
        let hash = sha256::sha256_hex(&misc);
        let manifest = format!(
            concat!(
                "{{\n",
                "  \"schema\": \"opos-duo-backup/1\",\n",
                "  \"created_utc\": \"placeholder\",\n",
                "  \"device\": {{\"model\": \"surfaceduo\", \"android_build\": \"placeholder\", \"bootloader\": \"placeholder\", \"active_slot\": \"a\"}},\n",
                "  \"acquisition\": {{\"mode\": \"ram-boot\", \"transport\": \"ingest\"}},\n",
                "  \"images\": [{{\"name\": \"misc\", \"file\": \"misc.img\", \"size\": 2048, \"sha256\": \"{}\", \"captured_utc\": \"placeholder\", \"mode\": \"ram-boot\"}}]\n",
                "}}\n"
            ),
            hash
        );
        fs::write(dir.join("manifest.json"), manifest).unwrap();
        let backup = verify_backup_dir(&dir, None, &[], false).unwrap();
        (dir, backup)
    }

    fn reply(stdout: Vec<u8>) -> MockReply {
        MockReply::Out {
            status: 0,
            stdout,
            stderr: Vec::new(),
        }
    }

    fn flags(mode: RootMode, backup: &VerifiedBackup) -> ZeroMiscFlags {
        ZeroMiscFlags {
            root_mode: mode,
            execute: true,
            allow_device_writes: true,
            confirmation: Some(zero_misc_token(&backup.manifest_sha256)),
        }
    }

    fn expected_read(mode: RootMode) -> Vec<String> {
        match mode {
            RootMode::Su => vec![
                "adb".into(),
                "-s".into(),
                "FAKE-SERIAL-123".into(),
                "shell".into(),
                "su".into(),
                "-c".into(),
                format!("'{READ_SCRIPT}'"),
            ],
            RootMode::RecoveryShell => vec![
                "adb".into(),
                "-s".into(),
                "FAKE-SERIAL-123".into(),
                "shell".into(),
                READ_SCRIPT.into(),
            ],
        }
    }

    fn expected_id(mode: RootMode) -> Vec<String> {
        match mode {
            RootMode::Su => vec![
                "adb".into(),
                "-s".into(),
                "FAKE-SERIAL-123".into(),
                "shell".into(),
                "su".into(),
                "-c".into(),
                "'id -u'".into(),
            ],
            RootMode::RecoveryShell => vec![
                "adb".into(),
                "-s".into(),
                "FAKE-SERIAL-123".into(),
                "shell".into(),
                "id -u".into(),
            ],
        }
    }

    fn expected_write(mode: RootMode) -> Vec<String> {
        match mode {
            RootMode::Su => vec![
                "adb".into(),
                "-s".into(),
                "FAKE-SERIAL-123".into(),
                "shell".into(),
                "su".into(),
                "-c".into(),
                format!("'{ZERO_SCRIPT}'"),
            ],
            RootMode::RecoveryShell => vec![
                "adb".into(),
                "-s".into(),
                "FAKE-SERIAL-123".into(),
                "shell".into(),
                ZERO_SCRIPT.into(),
            ],
        }
    }

    #[test]
    fn inspect_misc_recognizes_documented_states() {
        assert_eq!(inspect_misc(&vec![0; BCB_LEN]), MiscState::Clean);
        assert_eq!(
            inspect_misc(&poisoned_bcb()),
            MiscState::Poisoned {
                command: "boot-recovery".into(),
                recovery: "recovery\n--prompt_and_wipe_data\n--locale=en_US".into(),
            }
        );

        let mut parking = vec![0; BCB_LEN];
        parking[..19].copy_from_slice(b"bootonce-bootloader");
        assert_eq!(inspect_misc(&parking), MiscState::ParkingBrake);

        let mut pending = vec![0; BCB_LEN];
        pending[..9].copy_from_slice(b"boot-next");
        assert_eq!(
            inspect_misc(&pending),
            MiscState::OtherPending {
                command: "boot-next".into()
            }
        );

        assert_eq!(inspect_misc(&[0; 100]), MiscState::TooShort { len: 100 });
    }

    #[test]
    fn zero_misc_refuses_without_misc_image_and_needs_no_recovery_image() {
        let (dir, mut backup) = backup_dir();
        assert!(!backup.recovery_image_present);
        backup.misc_image = None;

        let runner = MockRunner::new_install(WritePolicy::default());
        let mut log = Vec::new();
        let result = zero_misc(
            &runner,
            None,
            &backup,
            &ZeroMiscFlags {
                root_mode: RootMode::Su,
                execute: false,
                allow_device_writes: false,
                confirmation: None,
            },
            &mut log,
        );

        assert!(matches!(result, Err(MiscError::Refused(_))));
        assert_eq!(runner.call_count(), 0);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn invalid_manifest_hash_is_refused() {
        let (dir, mut backup) = backup_dir();
        backup.manifest_sha256 = "not-a-sha256".into();

        let runner = MockRunner::new_install(WritePolicy::default());
        let mut log = Vec::new();
        let result = zero_misc(
            &runner,
            None,
            &backup,
            &ZeroMiscFlags {
                root_mode: RootMode::Su,
                execute: false,
                allow_device_writes: false,
                confirmation: None,
            },
            &mut log,
        );

        assert!(matches!(result, Err(MiscError::Refused(_))));
        assert_eq!(runner.call_count(), 0);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn clean_and_dry_run_do_not_write_in_both_root_modes() {
        for mode in [RootMode::Su, RootMode::RecoveryShell] {
            let (dir, backup) = backup_dir();
            let runner = MockRunner::new_install(WritePolicy::default());
            runner.on(
                &["adb", "-s", "FAKE-SERIAL-123", "shell"],
                reply(vec![0; BCB_LEN]),
            );
            let mut log = Vec::new();

            zero_misc(
                &runner,
                Some("FAKE-SERIAL-123"),
                &backup,
                &flags(mode, &backup),
                &mut log,
            )
            .unwrap();

            assert_eq!(runner.calls(), vec![expected_read(mode)]);
            assert!(!String::from_utf8(log).unwrap().contains("FAKE-SERIAL-123"));
            fs::remove_dir_all(dir).unwrap();

            let (dir, backup) = backup_dir();
            let runner = MockRunner::new_install(WritePolicy::default());
            runner.on(
                &["adb", "-s", "FAKE-SERIAL-123", "shell"],
                reply(poisoned_bcb()),
            );
            let mut log = Vec::new();

            zero_misc(
                &runner,
                Some("FAKE-SERIAL-123"),
                &backup,
                &ZeroMiscFlags {
                    root_mode: mode,
                    execute: false,
                    allow_device_writes: false,
                    confirmation: None,
                },
                &mut log,
            )
            .unwrap();

            let text = String::from_utf8(log).unwrap();
            assert!(text.contains(&zero_misc_token(&backup.manifest_sha256)));
            assert!(!text.contains("FAKE-SERIAL-123"));
            assert_eq!(runner.calls(), vec![expected_read(mode)]);
            fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn wrong_token_does_not_write_in_both_root_modes() {
        for mode in [RootMode::Su, RootMode::RecoveryShell] {
            let (dir, backup) = backup_dir();
            let runner = MockRunner::new_install(WritePolicy::default());
            runner.on(
                &["adb", "-s", "FAKE-SERIAL-123", "shell"],
                reply(poisoned_bcb()),
            );
            let mut log = Vec::new();

            let result = zero_misc(
                &runner,
                Some("FAKE-SERIAL-123"),
                &backup,
                &ZeroMiscFlags {
                    root_mode: mode,
                    execute: true,
                    allow_device_writes: true,
                    confirmation: Some("wrong-token".into()),
                },
                &mut log,
            );

            assert!(matches!(result, Err(MiscError::NotConfirmed(_))));
            assert_eq!(runner.calls(), vec![expected_read(mode)]);
            fs::remove_dir_all(dir).unwrap();
        }
    }

    struct SequenceRunner {
        replies: Mutex<VecDeque<Output>>,
        calls: Mutex<Vec<Vec<String>>>,
    }

    impl SequenceRunner {
        fn new(replies: Vec<Output>) -> Self {
            Self {
                replies: Mutex::new(replies.into()),
                calls: Mutex::new(Vec::new()),
            }
        }

        fn calls(&self) -> Vec<Vec<String>> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl Runner for SequenceRunner {
        fn run(&self, program: &str, arguments: &[String]) -> io::Result<Output> {
            check_install_write(program, arguments, &WritePolicy::default())
                .map_err(|message| io::Error::new(io::ErrorKind::PermissionDenied, message))?;
            let argv = std::iter::once(program.to_owned())
                .chain(arguments.iter().cloned())
                .collect();
            self.calls.lock().unwrap().push(argv);
            self.replies
                .lock()
                .unwrap()
                .pop_front()
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "missing reply"))
        }

        fn stream(
            &self,
            program: &str,
            arguments: &[String],
            sink: &mut dyn Write,
        ) -> io::Result<StreamResult> {
            let output = self.run(program, arguments)?;
            sink.write_all(&output.stdout)?;
            Ok(StreamResult {
                status: output.status,
                bytes: output.stdout.len() as u64,
                stderr_tail: String::from_utf8_lossy(&output.stderr).into_owned(),
            })
        }
    }

    fn execution_replies(after: Vec<u8>) -> Vec<Output> {
        vec![
            Output {
                status: 0,
                stdout: poisoned_bcb(),
                stderr: Vec::new(),
            },
            Output {
                status: 0,
                stdout: b"0\n".to_vec(),
                stderr: Vec::new(),
            },
            Output {
                status: 0,
                stdout: Vec::new(),
                stderr: Vec::new(),
            },
            Output {
                status: 0,
                stdout: after,
                stderr: Vec::new(),
            },
        ]
    }

    #[test]
    fn correct_token_writes_once_and_verifies_clean_in_both_root_modes() {
        for mode in [RootMode::Su, RootMode::RecoveryShell] {
            let (dir, backup) = backup_dir();
            let runner = SequenceRunner::new(execution_replies(vec![0; BCB_LEN]));
            let mut log = Vec::new();

            zero_misc(
                &runner,
                Some("FAKE-SERIAL-123"),
                &backup,
                &flags(mode, &backup),
                &mut log,
            )
            .unwrap();

            let calls = runner.calls();
            assert_eq!(calls.len(), 4);
            assert_eq!(calls[0], expected_read(mode));
            assert_eq!(calls[1], expected_id(mode));
            assert_eq!(calls[2], expected_write(mode));
            assert_eq!(calls[3], expected_read(mode));
            assert_eq!(
                calls
                    .iter()
                    .filter(|call| **call == expected_write(mode))
                    .count(),
                1
            );
            assert!(check_install_write("adb", &calls[2][1..], &WritePolicy::default()).is_ok());
            assert!(!String::from_utf8(log).unwrap().contains("FAKE-SERIAL-123"));
            fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn su_mode_quotes_script_for_adb_shell_space_joining() {
        let args = adb_args(None, RootMode::Su, "id -u");
        assert_eq!(args[0], "shell");
        let remote_cmd = args[1..].join(" ");
        assert_eq!(remote_cmd, "su -c 'id -u'");
    }

    #[test]
    fn zero_misc_refuses_truncated_misc_backup() {
        let (dir, backup) = backup_dir();
        fs::write(dir.join("misc.img"), []).unwrap();
        let runner = SequenceRunner::new(execution_replies(vec![0; BCB_LEN]));
        let mut log = Vec::new();

        let result = zero_misc(
            &runner,
            Some("FAKE-SERIAL-123"),
            &backup,
            &flags(RootMode::RecoveryShell, &backup),
            &mut log,
        );

        assert!(matches!(result, Err(MiscError::Refused(_))));
        assert!(runner.calls().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn zero_misc_token_does_not_panic_on_multibyte_utf8() {
        let token = zero_misc_token("aéééééé");
        assert!(token.starts_with("ZERO-MISC-"));
    }

    #[test]
    fn poisoned_second_read_returns_not_zero_after_in_both_root_modes() {
        for mode in [RootMode::Su, RootMode::RecoveryShell] {
            let (dir, backup) = backup_dir();
            let runner = SequenceRunner::new(execution_replies(poisoned_bcb()));
            let mut log = Vec::new();

            let result = zero_misc(
                &runner,
                Some("FAKE-SERIAL-123"),
                &backup,
                &flags(mode, &backup),
                &mut log,
            );

            assert!(matches!(result, Err(MiscError::NotZeroAfter(_))));
            let calls = runner.calls();
            assert_eq!(calls.len(), 4);
            assert_eq!(calls[0], expected_read(mode));
            assert_eq!(calls[1], expected_id(mode));
            assert_eq!(calls[2], expected_write(mode));
            assert_eq!(calls[3], expected_read(mode));
            assert_eq!(
                calls
                    .iter()
                    .filter(|call| **call == expected_write(mode))
                    .count(),
                1
            );
            fs::remove_dir_all(dir).unwrap();
        }
    }
}
