// SPDX-License-Identifier: GPL-3.0-or-later
// Written by Qwen4-35B-A3B; review fixes by Codex gpt-6.2-sol

//! Configuration file handling for the OPOS kiosk shell.

/// Wayland compositor backend the shell should run on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    /// The Phoc compositor.
    Phoc,
    /// An in-process Smithay compositor.
    Smithay,
}

/// Fully resolved shell configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Compositor backend to use.
    pub backend: Backend,
    /// Command line of the gpulink helper.
    /// Provisional: the accepted ADR plans one kiosk process for both surfaces.
    pub gpulink_cmd: Vec<String>,
    /// Command line of the settings helper.
    /// Provisional: the accepted ADR plans one kiosk process for both surfaces.
    pub settings_cmd: Vec<String>,
    /// Width of the hotspot overlay in pixels.
    pub hotspot_px: i32,
    /// Path of the phoc configuration file.
    /// Provisional: the default `/usr/share/phosh/phoc.ini` is a placeholder; the accepted
    /// ADR excludes `phosh` from the OPOS image, and nothing in this crate reads this field yet.
    pub phoc_ini: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            backend: Backend::Phoc,
            gpulink_cmd: vec!["/usr/libexec/opos/opos-gpulink".to_string()],
            settings_cmd: vec!["/usr/libexec/opos/opos-settings".to_string()],
            hotspot_px: 96,
            phoc_ini: "/usr/share/phosh/phoc.ini".to_string(),
        }
    }
}

/// A configuration error tied to a source line (line 0 means "no line").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    /// One-based line number the error came from, or 0 if unknown.
    pub line: usize,
    /// Human readable description of the problem.
    pub message: String,
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.line == 0 {
            write!(f, "{}", self.message)
        } else {
            write!(f, "line {}: {}", self.line, self.message)
        }
    }
}

impl std::error::Error for ConfigError {}

/// Parse configuration text, starting from the defaults.
pub fn parse(text: &str) -> Result<Config, ConfigError> {
    let mut config = Config::default();
    for (index, raw) in text.lines().enumerate() {
        let line = index + 1;
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let (key, value) = trimmed.split_once('=').ok_or_else(|| ConfigError {
            line,
            message: format!("expected `key = value` but found `{trimmed}`"),
        })?;
        let key = key.trim();
        let value = value.trim();
        match key {
            "backend" => {
                config.backend = match value {
                    "phoc" => Backend::Phoc,
                    "smithay" => Backend::Smithay,
                    other => {
                        return Err(ConfigError {
                            line,
                            message: format!(
                                "unknown backend `{other}` for key `backend` (expected `phoc` or `smithay`)"
                            ),
                        });
                    }
                };
            }
            "gpulink_cmd" => {
                config.gpulink_cmd = split_command(line, "gpulink_cmd", value)?;
            }
            "settings_cmd" => {
                config.settings_cmd = split_command(line, "settings_cmd", value)?;
            }
            "hotspot_px" => {
                config.hotspot_px = value.parse::<i32>().map_err(|_| ConfigError {
                    line,
                    message: format!(
                        "invalid value `{value}` for key `hotspot_px` (expected an integer)"
                    ),
                })?;
            }
            "phoc_ini" => {
                if value.is_empty() {
                    return Err(ConfigError {
                        line,
                        message: "empty value for key `phoc_ini`".to_string(),
                    });
                }
                config.phoc_ini = value.to_string();
            }
            other => {
                return Err(ConfigError {
                    line,
                    message: format!("unknown key `{other}`"),
                });
            }
        }
    }
    Ok(config)
}

/// Split a command value on ASCII whitespace, rejecting empty values.
fn split_command(line: usize, key: &str, value: &str) -> Result<Vec<String>, ConfigError> {
    if value.is_empty() {
        return Err(ConfigError {
            line,
            message: format!("empty value for key `{key}`"),
        });
    }
    let parts: Vec<String> = value
        .split_ascii_whitespace()
        .map(|part| part.to_string())
        .collect();
    if parts.is_empty() {
        return Err(ConfigError {
            line,
            message: format!("empty value for key `{key}`"),
        });
    }
    Ok(parts)
}

/// Load configuration from `path`, falling back to the defaults if it is missing.
pub fn load(path: &std::path::Path) -> Result<Config, ConfigError> {
    match std::fs::read_to_string(path) {
        Ok(text) => parse(&text),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(err) => Err(ConfigError {
            line: 0,
            message: format!("cannot read {}: {}", path.display(), err),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_sane() {
        let config = Config::default();
        assert_eq!(config.backend, Backend::Phoc);
        assert_eq!(
            config.gpulink_cmd,
            vec!["/usr/libexec/opos/opos-gpulink".to_string()]
        );
        assert_eq!(
            config.settings_cmd,
            vec!["/usr/libexec/opos/opos-settings".to_string()]
        );
        assert_eq!(config.hotspot_px, 96);
        assert_eq!(config.phoc_ini, "/usr/share/phosh/phoc.ini");
    }

    #[test]
    fn every_key_is_overridden() {
        let text = "\
backend = smithay
gpulink_cmd = /bin/opos-gpulink --flag
settings_cmd = /bin/opos-settings
hotspot_px = 128
phoc_ini = /etc/phoc.ini
";
        let config = parse(text).expect("valid config");
        assert_eq!(config.backend, Backend::Smithay);
        assert_eq!(
            config.gpulink_cmd,
            vec!["/bin/opos-gpulink".to_string(), "--flag".to_string()]
        );
        assert_eq!(config.settings_cmd, vec!["/bin/opos-settings".to_string()]);
        assert_eq!(config.hotspot_px, 128);
        assert_eq!(config.phoc_ini, "/etc/phoc.ini");
    }

    #[test]
    fn comments_and_blank_lines_are_ignored() {
        let text = "\n# a comment\n   # indented comment\n\nbackend = smithay\n";
        let config = parse(text).expect("valid config");
        assert_eq!(config.backend, Backend::Smithay);
        assert_eq!(config.hotspot_px, 96);
    }

    #[test]
    fn later_line_wins() {
        let text = "hotspot_px = 10\nhotspot_px = 20\nbackend = phoc\nbackend = smithay\n";
        let config = parse(text).expect("valid config");
        assert_eq!(config.hotspot_px, 20);
        assert_eq!(config.backend, Backend::Smithay);
    }

    #[test]
    fn unknown_key_reports_its_line() {
        let text = "backend = phoc\nhotspot_px = 10\nnonsense = 1\n";
        let err = parse(text).expect_err("unknown key");
        assert_eq!(err.line, 3);
        assert_eq!(err.message, "unknown key `nonsense`");
    }

    #[test]
    fn missing_equals_is_an_error() {
        let err = parse("backend phoc\n").expect_err("missing =");
        assert_eq!(err.line, 1);
        assert!(err.message.contains("key = value"));
    }

    #[test]
    fn bad_backend_is_an_error() {
        let err = parse("backend = westeros\n").expect_err("bad backend");
        assert_eq!(err.line, 1);
        assert!(err.message.contains("westeros"));
    }

    #[test]
    fn out_of_range_hotspot_px_reports_the_key_and_line() {
        let err = parse("hotspot_px=2147483648\n").expect_err("number outside i32");
        assert_eq!(err.line, 1);
        assert!(err.message.contains("hotspot_px"));
        assert!(err.message.contains("invalid value"));
    }

    #[test]
    fn non_numeric_hotspot_px_is_an_error() {
        let err = parse("hotspot_px = wide\n").expect_err("bad number");
        assert_eq!(err.line, 1);
        assert!(err.message.contains("hotspot_px"));
        assert!(err.message.contains("invalid value"));
    }

    #[test]
    fn empty_command_is_an_error() {
        let err = parse("gpulink_cmd =\n").expect_err("empty command");
        assert_eq!(err.line, 1);
        assert!(err.message.contains("gpulink_cmd"));
        assert!(err.message.contains("empty value for key"));
    }

    #[test]
    fn empty_phoc_ini_is_an_error() {
        let err = parse("phoc_ini =    \n").expect_err("empty phoc_ini");
        assert_eq!(err.line, 1);
        assert!(err.message.contains("phoc_ini"));
        assert!(err.message.contains("empty value for key"));
    }

    #[test]
    fn error_display_text() {
        let with_line = ConfigError {
            line: 7,
            message: "unknown key `nope`".to_string(),
        };
        assert_eq!(with_line.to_string(), "line 7: unknown key `nope`");
        let without_line = ConfigError {
            line: 0,
            message: "cannot read /etc/opos.conf".to_string(),
        };
        assert_eq!(without_line.to_string(), "cannot read /etc/opos.conf");
    }

    #[test]
    fn load_of_missing_path_gives_defaults() {
        let path =
            std::env::temp_dir().join(format!("opos-shell-missing-{}.conf", std::process::id()));
        assert!(!path.exists());
        let config = load(&path).expect("defaults for missing file");
        assert_eq!(config, Config::default());
    }

    #[test]
    fn load_of_directory_reports_read_error() {
        let err = load(&std::env::temp_dir()).expect_err("cannot read a directory as a config");
        assert_eq!(err.line, 0);
        assert!(err.message.starts_with("cannot read "));
    }

    #[test]
    fn load_reads_config_written_to_file() {
        use std::io::Write;

        struct TempConfig(std::path::PathBuf);

        impl Drop for TempConfig {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }

        let path =
            std::env::temp_dir().join(format!("opos-shell-round-trip-{}.conf", std::process::id()));
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .expect("create test config");
        let temp = TempConfig(path);
        let write_result = file.write_all(b"backend = smithay\nhotspot_px = 128\n");
        drop(file);
        write_result.expect("write test config");

        let config = load(&temp.0).expect("load test config");
        assert_eq!(config.backend, Backend::Smithay);
        assert_eq!(config.hotspot_px, 128);
    }
}
