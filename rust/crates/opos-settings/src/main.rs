// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]

mod linkctl;
mod read_runner;

use linkctl::LinkCtl;
use opos_nm::NmcliBackend;
use opos_settings::{history_view_model, view_model, FlagTextUi, TextUi, Ui};
use opos_settings_core::{history::CONFIRM_REQUIRED, Screen};
use read_runner::ReadRunner;
use std::{
    ffi::OsString,
    io::Write,
    path::{Path, PathBuf},
};

const USAGE: &str = "Usage: opos-settings [--root DIR] \
[--screen network|display|power|status|about|updates|history] \
[--linkctl PATH] [--clear [--confirm]]";
const DEFAULT_LINKCTL: &str = "opos-linkctl";
/// `--clear` was given without `--confirm`; nothing was cleared.
const EXIT_CONFIRM_REQUIRED: i32 = 3;

#[derive(Debug)]
struct Args {
    root: PathBuf,
    screen: Screen,
    linkctl: Option<OsString>,
    clear: bool,
    confirm: bool,
}

fn parse_args(mut args: impl Iterator<Item = OsString>) -> Result<Args, String> {
    let mut parsed = Args {
        root: PathBuf::from("/"),
        screen: Screen::Status,
        linkctl: None,
        clear: false,
        confirm: false,
    };
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--root") => {
                parsed.root = PathBuf::from(args.next().ok_or("--root needs a directory")?);
            }
            Some("--screen") => {
                let name = args.next().ok_or("--screen needs a name")?;
                parsed.screen =
                    Screen::parse(name.to_str().ok_or(USAGE)?).ok_or("unknown screen")?;
            }
            Some("--linkctl") => {
                let path = args.next().filter(|path| !path.is_empty());
                parsed.linkctl = Some(path.ok_or("--linkctl needs a path")?);
            }
            Some("--clear") => parsed.clear = true,
            Some("--confirm") => parsed.confirm = true,
            _ => return Err(USAGE.into()),
        }
    }
    if parsed.screen != Screen::History
        && (parsed.clear || parsed.confirm || parsed.linkctl.is_some())
    {
        return Err("--linkctl, --clear and --confirm need --screen history".into());
    }
    if parsed.confirm && !parsed.clear {
        return Err("--confirm needs --clear".into());
    }
    Ok(parsed)
}

fn show(text: &str) -> Result<(), String> {
    let mut stdout = std::io::stdout().lock();
    stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush())
        .map_err(|error| format!("cannot write output: {error}"))
}

/// Shows the stats, then clears only with a token minted by the Ui layer.
fn history(args: Args, host: bool) -> Result<i32, String> {
    // An injected tree never consults the host shim unless one is named.
    let program = args
        .linkctl
        .or_else(|| host.then(|| DEFAULT_LINKCTL.into()));
    let link = LinkCtl::new(program);
    let mut ui = FlagTextUi::new(args.confirm);
    show(&ui.render(&history_view_model(&link.stats())))?;
    if !args.clear {
        return Ok(0);
    }
    let Some(confirmed) = ui.confirm_clear_history() else {
        show(&format!("{CONFIRM_REQUIRED}\n"))?;
        return Ok(EXIT_CONFIRM_REQUIRED);
    };
    let outcome = link.clear(confirmed);
    // The clear has run, so from here only its outcome decides the exit code:
    // a lost stdout must not turn it into a usage error.
    if let Err(message) = show(&format!("{}\n", outcome.line())) {
        let _ = writeln!(std::io::stderr(), "{message}");
    }
    Ok(outcome.exit_code())
}

fn run() -> Result<i32, String> {
    let args = parse_args(std::env::args_os().skip(1))?;
    let host = args.root == Path::new("/");
    if args.screen == Screen::History {
        return history(args, host);
    }
    // An injected tree never consults the host NetworkManager.
    let mut backend = NmcliBackend::new(ReadRunner::new(host));
    print!(
        "{}",
        TextUi.render(&view_model(&args.root, args.screen, &mut backend))
    );
    Ok(0)
}

fn main() {
    match run() {
        Ok(0) => {}
        Ok(code) => std::process::exit(code),
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Args, String> {
        parse_args(args.iter().map(OsString::from))
    }

    #[cfg(unix)]
    #[test]
    fn parse_args_preserves_non_utf8_root_bytes() {
        use std::os::unix::ffi::OsStringExt;

        let raw = OsString::from_vec(b"root-\xff".to_vec());
        let args = parse_args([OsString::from("--root"), raw.clone()].into_iter()).unwrap();
        assert_eq!(args.root.into_os_string(), raw);
    }

    #[test]
    fn history_flags_parse_in_any_order() {
        let args = parse(&[
            "--confirm",
            "--linkctl",
            "/x/linkctl",
            "--clear",
            "--screen",
            "history",
        ])
        .unwrap();
        assert_eq!(args.screen, Screen::History);
        assert_eq!(args.linkctl, Some(OsString::from("/x/linkctl")));
        assert!(args.clear && args.confirm);

        let args = parse(&["--screen", "history"]).unwrap();
        assert_eq!(args.linkctl, None);
        assert!(!args.clear && !args.confirm);
    }

    #[test]
    fn history_flags_are_usage_errors_elsewhere() {
        for args in [
            &["--screen", "history", "--confirm"][..],
            &["--screen", "history", "--linkctl"],
            &["--screen", "history", "--linkctl", ""],
            &["--clear"],
            &["--clear", "--confirm"],
            &["--linkctl", "/x/linkctl"],
            &["--screen", "about", "--clear"],
            &["--screen", "about", "--confirm"],
            &["--screen", "about", "--linkctl", "/x/linkctl"],
            &["--screen", "history", "--clear", "--screen", "about"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }
}
