// SPDX-License-Identifier: GPL-3.0-or-later
use opos_nm::{CommandRunner, NmcliBackend, RunnerError};
use opos_settings::{view_model, TextUi, Ui};
use opos_settings_core::Screen;
use std::{
    path::PathBuf,
    process::{Command, Stdio},
};
struct ReadRunner {
    host_reads: bool,
}
impl CommandRunner for ReadRunner {
    fn run(&mut self, args: &[&str]) -> Result<String, RunnerError> {
        if !self.host_reads {
            return Err(RunnerError::MissingOrFailed);
        }
        let output = Command::new("nmcli")
            .args(args)
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .map_err(|_| RunnerError::MissingOrFailed)?;
        if !output.status.success() {
            return Err(RunnerError::MissingOrFailed);
        }
        String::from_utf8(output.stdout).map_err(|_| RunnerError::MissingOrFailed)
    }
}
fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let mut root = PathBuf::from("/");
    let mut screen = Screen::Status;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--root"=>root=PathBuf::from(args.next().ok_or("--root needs a directory")?),
            "--screen"=>screen=Screen::parse(&args.next().ok_or("--screen needs a name")?).ok_or("unknown screen")?,
            _=>return Err("Usage: opos-settings [--root DIR] [--screen network|display|power|status|about|updates]".into())
        }
    }
    // An injected tree never consults the host NetworkManager.
    let mut backend = NmcliBackend::new(ReadRunner {
        host_reads: root == std::path::Path::new("/"),
    });
    print!(
        "{}",
        TextUi.render(&view_model(&root, screen, &mut backend))
    );
    Ok(())
}
fn main() {
    if let Err(message) = run() {
        eprintln!("{message}");
        std::process::exit(2);
    }
}
