// SPDX-License-Identifier: GPL-3.0-or-later
// Written by Qwen4-35B-A3B; review fixes by Codex gpt-6.2-sol
// Kiosk drawing by claude-mythos-5-2

//! Command line entry point of the OPOS kiosk shell.

use std::io::{self, Write};
use std::path::PathBuf;

use opos_shell::config::{self, Config};
use opos_shell::geometry::Output;
use opos_shell::layout::{plan, settings_launch};
use opos_shell::posture::Posture;

/// Text printed for any argument list the shell does not accept.
const USAGE: &str = "opos-shell: usage: opos-shell [kiosk|run] [--config PATH] | opos-shell plan [--posture NAME] | opos-shell settings-launch --x N --y N [--posture NAME]";

fn main() {
    let parsed = std::env::args_os()
        .skip(1)
        .map(|arg| arg.into_string())
        .collect::<Result<Vec<String>, _>>()
        .map_err(|_| (2, USAGE.to_string()));
    let result = match parsed {
        Ok(args) => match kiosk_request(&args) {
            Some(Ok(config_path)) => std::process::exit(run_kiosk_mode(config_path)),
            Some(Err(error)) => Err(error),
            None => run(&args),
        },
        Err(error) => Err(error),
    };
    let code = write_output(result, &mut io::stdout().lock(), &mut io::stderr().lock());
    std::process::exit(code);
}

/// Classifies `args` as a kiosk invocation.
///
/// Returns `None` when the arguments are not a kiosk command, the optional
/// configuration path for a valid kiosk command, or the exit code and usage
/// message for a malformed one.
fn kiosk_request(args: &[String]) -> Option<Result<Option<PathBuf>, (i32, String)>> {
    let Some((first, rest)) = args.split_first() else {
        return Some(Ok(None));
    };
    let rest = if first == "--config" {
        args
    } else if first == "run" || first == "kiosk" {
        rest
    } else {
        return None;
    };
    match rest {
        [] => Some(Ok(None)),
        [flag, path] if flag == "--config" => Some(Ok(Some(PathBuf::from(path)))),
        _ => Some(Err((2, USAGE.to_string()))),
    }
}

/// Loads the configuration and runs the Wayland kiosk; returns the exit code.
fn run_kiosk_mode(config_path: Option<PathBuf>) -> i32 {
    let config = match config_path {
        Some(path) => match config::load(&path) {
            Ok(config) => config,
            Err(error) => {
                eprintln!("opos-shell: {error}");
                return 2;
            }
        },
        None => Config::default(),
    };
    match opos_shell::wayland::kiosk::run_kiosk(&config) {
        Ok(()) => 0,
        Err(message) => {
            eprintln!("opos-shell: {message}");
            1
        }
    }
}

fn write_output(
    result: Result<String, (i32, String)>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> i32 {
    match result {
        Ok(text) => {
            if let Err(error) = stdout
                .write_all(text.as_bytes())
                .and_then(|()| stdout.flush())
            {
                let _ = writeln!(stderr, "opos-shell: failed to write plan: {error}");
                return 2;
            }
            0
        }
        Err((code, message)) => {
            let _ = writeln!(stderr, "{message}");
            code
        }
    }
}

/// Runs a non-kiosk command on `args`, returning the text to print on stdout,
/// or the exit code and the message to print on stderr.
fn run(args: &[String]) -> Result<String, (i32, String)> {
    if args.first().map(String::as_str) == Some("settings-launch") {
        return run_settings_launch(&args[1..]);
    }
    let posture = match args {
        [cmd] if cmd == "plan" => Posture::Spanned,
        [cmd, flag, name] if cmd == "plan" && flag == "--posture" => Posture::from_name(name)
            .ok_or_else(|| (2, format!("opos-shell: unknown posture {name}")))?,
        _ => return Err((2, USAGE.to_string())),
    };
    Ok(plan(
        posture,
        &Output::surface_duo(),
        Config::default().hotspot_px,
    )
    .describe())
}

/// Reports a launch decision only; never executes the configured command.
fn run_settings_launch(args: &[String]) -> Result<String, (i32, String)> {
    let mut x = None;
    let mut y = None;
    let mut posture = None;
    let mut pairs = args.chunks_exact(2);
    for pair in &mut pairs {
        let value = &pair[1];
        match pair[0].as_str() {
            flag @ ("--x" | "--y") => {
                let coordinate = if flag == "--x" { &mut x } else { &mut y };
                if coordinate.is_some() {
                    return Err((2, USAGE.to_string()));
                }
                *coordinate = Some(value.parse::<i32>().map_err(|_| {
                    (2, format!("opos-shell: invalid coordinate for {flag}: {value} (expected a 32-bit integer)"))
                })?);
            }
            "--posture" if posture.is_none() => {
                posture = Some(
                    Posture::from_name(value)
                        .ok_or_else(|| (2, format!("opos-shell: unknown posture {value}")))?,
                );
            }
            _ => return Err((2, USAGE.to_string())),
        }
    }
    if !pairs.remainder().is_empty() {
        return Err((2, USAGE.to_string()));
    }
    let (Some(x), Some(y)) = (x, y) else {
        return Err((2, USAGE.to_string()));
    };
    let config = Config::default();
    let layout = plan(
        posture.unwrap_or(Posture::Spanned),
        &Output::surface_duo(),
        config.hotspot_px,
    );
    let command = settings_launch(&layout, x, y, &config)
        .map(|argv| argv.join(" "))
        .unwrap_or_else(|| "none".to_string());
    Ok(format!("settings_launch={command}\n"))
}

#[cfg(test)]
mod tests {
    use super::{kiosk_request, run, write_output, USAGE};
    use std::io::{self, BufWriter, Write};
    use std::path::PathBuf;

    const USAGE_TEXT: &str = "opos-shell: usage: opos-shell [kiosk|run] [--config PATH] | opos-shell plan [--posture NAME] | opos-shell settings-launch --x N --y N [--posture NAME]";

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_string()).collect()
    }

    struct BrokenPipe;

    impl Write for BrokenPipe {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed pipe"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn usage_text_is_stable() {
        assert_eq!(USAGE, USAGE_TEXT);
    }

    #[test]
    fn plan_write_or_flush_failure_exits_two() {
        for stdout in [
            &mut BrokenPipe as &mut dyn Write,
            &mut BufWriter::new(BrokenPipe),
        ] {
            let mut stderr = Vec::new();
            assert_eq!(write_output(run(&args(&["plan"])), stdout, &mut stderr), 2);
            assert_eq!(stderr, b"opos-shell: failed to write plan: closed pipe\n");
        }
    }

    #[test]
    fn stderr_write_failure_keeps_exit_code() {
        assert_eq!(
            write_output(run(&args(&["unknown"])), &mut Vec::new(), &mut BrokenPipe),
            2
        );
        assert_eq!(
            write_output(run(&args(&["plan"])), &mut BrokenPipe, &mut BrokenPipe),
            2
        );
    }

    #[test]
    fn unknown_command_is_usage() {
        assert_eq!(kiosk_request(&args(&["unknown"])), None);
        assert_eq!(run(&args(&["unknown"])), Err((2, USAGE_TEXT.to_string())));
    }

    #[test]
    fn plan_defaults_to_spanned() {
        let text = run(&args(&["plan"])).expect("plan");
        assert!(text.starts_with("posture=spanned\n"));
        assert!(text.ends_with("span_hinge=true\n"));
    }

    #[test]
    fn plan_accepts_a_posture() {
        let text = run(&args(&["plan", "--posture", "closed"])).expect("plan");
        assert!(text.starts_with("posture=closed\n"));
        assert!(text.contains("settings_hotspot=none\n"));
    }

    #[test]
    fn unknown_posture_names_it() {
        assert_eq!(
            run(&args(&["plan", "--posture", "nope"])),
            Err((2, "opos-shell: unknown posture nope".to_string()))
        );
    }

    #[test]
    fn missing_posture_value_is_usage() {
        assert_eq!(
            run(&args(&["plan", "--posture"])),
            Err((2, USAGE_TEXT.to_string()))
        );
    }

    #[test]
    fn extra_arguments_are_usage() {
        assert_eq!(
            run(&args(&["plan", "--posture", "spanned", "extra"])),
            Err((2, USAGE_TEXT.to_string()))
        );
        assert_eq!(
            run(&args(&[
                "plan",
                "--posture",
                "spanned",
                "--posture",
                "tent"
            ])),
            Err((2, USAGE_TEXT.to_string()))
        );
    }

    #[test]
    fn settings_launch_reports_the_command() {
        assert_eq!(
            run(&args(&["settings-launch", "--x", "2700", "--y", "10"])),
            Ok("settings_launch=/usr/libexec/opos/opos-settings\n".to_string())
        );
        assert_eq!(
            run(&args(&["settings-launch", "--x", "10", "--y", "10"])),
            Ok("settings_launch=none\n".to_string())
        );
    }

    #[test]
    fn kiosk_words_select_kiosk_mode() {
        assert_eq!(kiosk_request(&[]), Some(Ok(None)));
        assert_eq!(kiosk_request(&args(&["run"])), Some(Ok(None)));
        assert_eq!(kiosk_request(&args(&["kiosk"])), Some(Ok(None)));
    }

    #[test]
    fn kiosk_accepts_a_config_path() {
        for word in ["run", "kiosk"] {
            assert_eq!(
                kiosk_request(&args(&[word, "--config", "/etc/opos/shell.conf"])),
                Some(Ok(Some(PathBuf::from("/etc/opos/shell.conf"))))
            );
        }
    }

    #[test]
    fn kiosk_accepts_config_without_subcommand() {
        assert_eq!(
            kiosk_request(&args(&["--config", "/etc/opos/shell.conf"])),
            Some(Ok(Some(PathBuf::from("/etc/opos/shell.conf"))))
        );
    }

    #[test]
    fn kiosk_extra_arguments_are_usage() {
        let usage = Some(Err((2, USAGE_TEXT.to_string())));
        assert_eq!(kiosk_request(&args(&["kiosk", "extra"])), usage);
        assert_eq!(kiosk_request(&args(&["run", "--config"])), usage);
        assert_eq!(
            kiosk_request(&args(&["run", "--config", "a", "extra"])),
            usage
        );
        assert_eq!(kiosk_request(&args(&["run", "--posture", "x"])), usage);
    }

    #[test]
    fn other_commands_are_not_kiosk_requests() {
        assert_eq!(kiosk_request(&args(&["plan"])), None);
        assert_eq!(kiosk_request(&args(&["settings-launch"])), None);
    }

    #[test]
    fn run_no_longer_handles_kiosk_words() {
        assert_eq!(run(&[]), Err((2, USAGE_TEXT.to_string())));
        assert_eq!(run(&args(&["kiosk"])), Err((2, USAGE_TEXT.to_string())));
    }
}
