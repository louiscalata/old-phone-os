// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]

mod read_runner;

use opos_nm::NmcliBackend;
use opos_settings::{view_model, TextUi, Ui};
use opos_settings_core::Screen;
use read_runner::ReadRunner;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

const USAGE: &str =
    "Usage: opos-settings [--root DIR] [--screen network|display|power|status|about|updates]";

fn parse_args(mut args: impl Iterator<Item = OsString>) -> Result<(PathBuf, Screen), String> {
    let mut root = PathBuf::from("/");
    let mut screen = Screen::Status;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--root") => root = PathBuf::from(args.next().ok_or("--root needs a directory")?),
            Some("--screen") => {
                let name = args.next().ok_or("--screen needs a name")?;
                screen = Screen::parse(name.to_str().ok_or(USAGE)?).ok_or("unknown screen")?;
            }
            _ => return Err(USAGE.into()),
        }
    }
    Ok((root, screen))
}

fn run() -> Result<(), String> {
    let (root, screen) = parse_args(std::env::args_os().skip(1))?;
    // An injected tree never consults the host NetworkManager.
    let mut backend = NmcliBackend::new(ReadRunner::new(root == Path::new("/")));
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStringExt;

    #[test]
    fn parse_args_preserves_non_utf8_root_bytes() {
        let raw = OsString::from_vec(b"root-\xff".to_vec());
        let (root, _) = parse_args([OsString::from("--root"), raw.clone()].into_iter()).unwrap();
        assert_eq!(root.into_os_string(), raw);
    }
}
