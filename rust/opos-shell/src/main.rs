// SPDX-License-Identifier: GPL-3.0-or-later
// Written by Qwen4-35B-A3B; review fixes by Codex gpt-6.2-sol

//! Command line entry point of the OPOS kiosk shell.

use opos_shell::config::Config;
use opos_shell::geometry::Output;
use opos_shell::layout::plan;
use opos_shell::posture::Posture;

/// Text printed for any argument list the shell does not accept.
const USAGE: &str = "opos-shell: usage: opos-shell plan [--posture NAME]";

fn main() {
    let Ok(args) = std::env::args_os()
        .skip(1)
        .map(|arg| arg.into_string())
        .collect::<Result<Vec<_>, _>>()
    else {
        eprintln!("{USAGE}");
        std::process::exit(2);
    };
    match run(&args) {
        Ok(text) => {
            print!("{text}");
            std::process::exit(0);
        }
        Err((code, message)) => {
            eprintln!("{message}");
            std::process::exit(code);
        }
    }
}

/// Runs the shell on `args`, returning the text to print on stdout, or the
/// exit code and the message to print on stderr.
fn run(args: &[String]) -> Result<String, (i32, String)> {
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

#[cfg(test)]
mod tests {
    use super::run;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn no_arguments_is_usage() {
        assert_eq!(
            run(&args(&[])),
            Err((
                2,
                "opos-shell: usage: opos-shell plan [--posture NAME]".to_string()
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
                "opos-shell: usage: opos-shell plan [--posture NAME]".to_string()
            ))
        );
    }

    #[test]
    fn extra_arguments_are_usage() {
        assert_eq!(
            run(&args(&["plan", "--posture", "spanned", "extra"])),
            Err((
                2,
                "opos-shell: usage: opos-shell plan [--posture NAME]".to_string()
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
                "opos-shell: usage: opos-shell plan [--posture NAME]".to_string()
            ))
        );
    }

    #[test]
    fn other_subcommands_are_usage() {
        assert_eq!(
            run(&args(&["run"])),
            Err((
                2,
                "opos-shell: usage: opos-shell plan [--posture NAME]".to_string()
            ))
        );
    }
}
