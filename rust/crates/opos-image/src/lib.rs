// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]

mod json;
use json::Value;
use opos_settings_core::{read::small_text, AboutInfo, Availability};
use std::{collections::BTreeMap, path::Path};
fn unquote(value: &str) -> Option<String> {
    if value.starts_with('"') || value.starts_with('\'') {
        let quote = value.chars().next()?;
        if value.len() < 2 || !value.ends_with(quote) {
            return None;
        }
        let mut out = String::new();
        let mut chars = value[1..value.len() - 1].chars();
        while let Some(c) = chars.next() {
            if c == '\\' && quote == '"' {
                let next = chars.next()?;
                if !matches!(next, '"' | '\\' | '$' | '`') {
                    out.push('\\');
                }
                out.push(next);
            } else {
                out.push(c);
            }
        }
        Some(out)
    } else {
        Some(value.into())
    }
}
pub fn os_release(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.starts_with('#') {
                return None;
            }
            let (key, value) = line.split_once('=')?;
            Some((key.trim().to_owned(), unquote(value.trim())?))
        })
        .collect()
}
pub fn parse_about(os: &str, manifest: &str) -> Availability<AboutInfo> {
    fn parse(os: &str, manifest: &str) -> Option<AboutInfo> {
        let Value::Object(m) = json::parse(manifest).ok()? else {
            return None;
        };
        let string = |key: &str| match m.get(key)? {
            Value::String(s) => Some(s.clone()),
            _ => None,
        };
        let number = |key: &str| match m.get(key)? {
            Value::Number(s) => s.parse::<u64>().ok(),
            _ => None,
        };
        if number("format")? != 1 {
            return None;
        }
        let os = os_release(os);
        let build_id = string("build_id")?;
        Some(AboutInfo {
            name: os
                .get("NAME")
                .cloned()
                .unwrap_or_else(|| "Name unavailable".into()),
            version: string("version")?,
            revision: string("revision")?,
            source_date_epoch: number("source_date_epoch")?,
            repository_url: if m.contains_key("repository_url") {
                string("repository_url")?
            } else {
                string("home_url")?
            },
            drift: os.get("BUILD_ID").is_some_and(|id| *id != build_id),
            build_id,
        })
    }
    parse(os, manifest)
        .map(Availability::Available)
        .unwrap_or_else(|| Availability::Unavailable("image manifest unreadable".into()))
}
pub fn read_about(root: &Path) -> Availability<AboutInfo> {
    let manifest = match small_text(root.join("etc/opos/image.json")) {
        Ok(s) => s,
        Err(e) => {
            return Availability::Unavailable(
                if e.kind() == std::io::ErrorKind::NotFound {
                    "image identity not advertised"
                } else {
                    "image manifest unreadable"
                }
                .into(),
            )
        }
    };
    parse_about(
        &small_text(root.join("etc/os-release")).unwrap_or_default(),
        &manifest,
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    const MANIFEST: &str = r#"{"format":1,"version":"ExampleVersion","revision":"ExampleRevision","build_id":"ExampleBuild","source_date_epoch":0,"repository_url":"https://example.invalid/opos","extra":{"future":[true]}}"#;
    #[test]
    fn accepts_both_manifest_shapes() {
        let six_keys = r#"{"format":1,"version":"1.2.3","revision":"ExampleRevision","build_id":"ExampleBuild","source_date_epoch":0,"repository_url":"https://example.invalid/packaging"}"#;
        let duo = include_str!("../tests/fixtures/duo-manifest.json");
        let Availability::Available(packaging) = parse_about("", six_keys) else {
            panic!("six-key packaging manifest rejected");
        };
        assert_eq!(
            packaging.repository_url,
            "https://example.invalid/packaging"
        );
        let Availability::Available(duo_info) = parse_about("", duo) else {
            panic!("duo-os manifest rejected");
        };
        assert_eq!(duo_info.repository_url, "https://example.invalid/duo");

        let prefix = six_keys.strip_suffix('}').unwrap();
        let both = format!(r#"{prefix},"home_url":"https://example.invalid/duo"}}"#);
        assert_eq!(parse_about("", &both), Availability::Available(packaging));
        let invalid = both.replace(r#""https://example.invalid/packaging""#, "null");
        let neither = six_keys.replace(
            r#","repository_url":"https://example.invalid/packaging""#,
            "",
        );
        for bad in [invalid, neither] {
            assert_eq!(
                parse_about("", &bad),
                Availability::Unavailable("image manifest unreadable".into())
            );
        }
    }
    #[test]
    fn identity_and_drift() {
        let Availability::Available(a) =
            parse_about("NAME=\"Old Phone OS\"\nBUILD_ID='ExampleBuild'", MANIFEST)
        else {
            panic!()
        };
        assert_eq!(a.name, "Old Phone OS");
        assert!(!a.drift);
        let Availability::Available(a) = parse_about("BUILD_ID=ExampleOther", MANIFEST) else {
            panic!()
        };
        assert!(a.drift);
    }
    #[test]
    fn unavailable_and_os_quotes() {
        for bad in [
            "broken",
            "{}",
            &MANIFEST.replace("\"format\":1", "\"format\":2"),
        ] {
            assert_eq!(
                parse_about("", bad),
                Availability::Unavailable("image manifest unreadable".into())
            );
        }
        assert_eq!(os_release("# comment\nNAME=\"Example \\\"OS\\\"\"\nVERSION='Example Version'\nBAD=\"unterminated")["NAME"],"Example \"OS\"");
        let root = std::env::temp_dir().join(format!("opos-image-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        assert_eq!(
            read_about(&root),
            Availability::Unavailable("image identity not advertised".into())
        );
        fs::create_dir_all(root.join("etc/opos")).unwrap();
        fs::write(root.join("etc/opos/image.json"), "broken").unwrap();
        assert_eq!(
            read_about(&root),
            Availability::Unavailable("image manifest unreadable".into())
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejected_manifest_is_unreadable() {
        let root = std::env::temp_dir().join(format!("opos-image-limit-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let path = root.join("etc/opos/image.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();

        // Padding is valid JSON whitespace, so this manifest is readable without the limit.
        let padding = " ".repeat(64 * 1024 - MANIFEST.len());
        let exact = format!("{MANIFEST}{padding}");
        fs::write(&path, &exact).unwrap();
        let os = root.join("etc/os-release");
        fs::write(&os, format!("NAME=Oversized\n{}", " ".repeat(64 * 1024))).unwrap();
        let result = read_about(&root);
        let expected = parse_about("", MANIFEST);

        fs::write(&path, format!("{exact} ")).unwrap();
        let oversized = read_about(&root);
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        let non_regular = read_about(&root);
        fs::remove_dir_all(root).unwrap();
        for rejected in [oversized, non_regular] {
            assert_eq!(
                rejected,
                Availability::Unavailable("image manifest unreadable".into())
            );
        }
        assert_eq!(result, expected);
    }
}
