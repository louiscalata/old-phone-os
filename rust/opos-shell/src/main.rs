// SPDX-License-Identifier: GPL-3.0-or-later
// Written by Qwen4-35B-A3B; review fixes by Codex gpt-6.2-sol

//! Command line entry point of the OPOS kiosk shell.

use std::io::{self, Write};

use opos_shell::config::Config;
use opos_shell::geometry::Output;
use opos_shell::layout::{plan, settings_launch};
use opos_shell::posture::Posture;

/// Text printed for any argument list the shell does not accept.
const USAGE: &str = "opos-shell: usage: opos-shell [kiosk|run] | opos-shell plan [--posture NAME] | opos-shell settings-launch --x N --y N [--posture NAME]";

fn main() {
    let result = std::env::args_os()
        .skip(1)
        .map(|arg| arg.into_string())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| (2, USAGE.to_string()))
        .and_then(|args| run(&args));
    let code = write_output(result, &mut io::stdout().lock(), &mut io::stderr().lock());
    std::process::exit(code);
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

/// Runs the shell on `args`, returning the text to print on stdout, or the
/// exit code and the message to print on stderr.
fn run(args: &[String]) -> Result<String, (i32, String)> {
    if args.is_empty() || matches!(args, [cmd] if cmd == "kiosk" || cmd == "run") {
        run_kiosk();
    }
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

/// Keeps phoc's client process alive; drawing a Wayland surface is future work.
fn run_kiosk() -> ! {
    let _ = writeln!(
        io::stderr().lock(),
        "opos-shell: kiosk mode started (no Wayland client yet; waiting for termination)"
    );
    loop {
        std::thread::sleep(std::time::Duration::from_secs(60));
    }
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
    use super::{run, write_output};
    use std::io::{self, BufWriter, Write};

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
        assert_eq!(
            run(&args(&["unknown"])),
            Err((
                2,
                "opos-shell: usage: opos-shell [kiosk|run] | opos-shell plan [--posture NAME] | opos-shell settings-launch --x N --y N [--posture NAME]".to_string()
            ))
        );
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
            Err((
                2,
                "opos-shell: usage: opos-shell [kiosk|run] | opos-shell plan [--posture NAME] | opos-shell settings-launch --x N --y N [--posture NAME]".to_string()
            ))
        );
    }

    #[test]
    fn extra_arguments_are_usage() {
        assert_eq!(
            run(&args(&["plan", "--posture", "spanned", "extra"])),
            Err((
                2,
                "opos-shell: usage: opos-shell [kiosk|run] | opos-shell plan [--posture NAME] | opos-shell settings-launch --x N --y N [--posture NAME]".to_string()
            ))
        );
        assert_eq!(
            run(&args(&[
                "plan",
                "--posture",
                "spanned",
                "--posture",
                "tent"
            ])),
            Err((
                2,
                "opos-shell: usage: opos-shell [kiosk|run] | opos-shell plan [--posture NAME] | opos-shell settings-launch --x N --y N [--posture NAME]".to_string()
            ))
        );
    }

    #[test]
    fn kiosk_extra_arguments_are_usage() {
        assert_eq!(
            run(&args(&["kiosk", "extra"])),
            Err((
                2,
                "opos-shell: usage: opos-shell [kiosk|run] | opos-shell plan [--posture NAME] | opos-shell settings-launch --x N --y N [--posture NAME]".to_string()
            ))
        );
    }
}
