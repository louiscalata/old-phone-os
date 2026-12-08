// SPDX-License-Identifier: GPL-3.0-or-later
use crate::json::{self, Json};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureMode {
    Live,
    RamBoot,
}
impl CaptureMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::RamBoot => "ram-boot",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "live" => Some(Self::Live),
            "ram-boot" => Some(Self::RamBoot),
            _ => None,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    AdbSu,
    FastbootFetch,
    Ingest,
}
impl Transport {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::AdbSu => "adb-su",
            Self::FastbootFetch => "fastboot-fetch",
            Self::Ingest => "ingest",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "adb-su" => Some(Self::AdbSu),
            "fastboot-fetch" => Some(Self::FastbootFetch),
            "ingest" => Some(Self::Ingest),
            _ => None,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageEntry {
    pub name: String,
    pub file: String,
    pub size: u64,
    pub sha256: String,
    pub captured_utc: String,
    pub mode: CaptureMode,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtraFile {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Manifest {
    pub created_utc: String,
    pub android_build: String,
    pub bootloader: String,
    pub active_slot: String,
    pub mode: CaptureMode,
    pub transport: Transport,
    pub images: Vec<ImageEntry>,
    pub extra_files: Vec<ExtraFile>,
    pub recovery_image: Option<ExtraFile>,
}
fn object<'a>(v: &'a Json, path: &str) -> Result<&'a Json, String> {
    v.as_object()
        .ok_or_else(|| format!("{path}: expected object"))?;
    Ok(v)
}
fn field<'a>(v: &'a Json, key: &str, path: &str) -> Result<&'a Json, String> {
    v.get(key)
        .ok_or_else(|| format!("{path}.{key}: missing required field"))
}
fn text(v: &Json, key: &str, path: &str) -> Result<String, String> {
    field(v, key, path)?
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("{path}.{key}: expected string"))
}
fn mode(v: &Json, key: &str, path: &str) -> Result<CaptureMode, String> {
    CaptureMode::parse(&text(v, key, path)?)
        .ok_or_else(|| format!("{path}.{key}: invalid capture mode"))
}
fn array<'a>(v: &'a Json, path: &str) -> Result<&'a [Json], String> {
    v.as_array()
        .ok_or_else(|| format!("{path}: expected array"))
}
// Preserve full u64 integers independently of the JSON module's i64/f64 representation.
fn exact_sizes(text: &str) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < text.len() {
        let b = text.as_bytes()[i];
        if b == b'"' {
            let start = i;
            i += 1;
            while i < text.len() {
                match text.as_bytes()[i] {
                    b'\\' => i += 2,
                    b'"' => {
                        i += 1;
                        break;
                    }
                    _ => i += 1,
                }
            }
            out.push_str(&text[start..i.min(text.len())]);
        } else if b == b'-' || b.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < text.len()
                && matches!(
                    text.as_bytes()[i],
                    b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-'
                )
            {
                i += 1;
            }
            out.push('"');
            out.push_str(&text[start..i]);
            out.push('"');
        } else {
            let c = text[i..].chars().next().unwrap();
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}
fn size(v: &Json, exact: &Json, path: &str) -> Result<u64, String> {
    let n = field(v, "size", path)?;
    let raw = field(exact, "size", path)?.as_str().unwrap_or("");
    if !matches!(n, Json::Int(_) | Json::Float(_))
        || raw.is_empty()
        || !raw.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(format!("{path}.size: expected nonnegative integer"));
    }
    raw.parse()
        .map_err(|_| format!("{path}.size: integer exceeds u64"))
}
fn extra(v: &Json, exact: &Json, path: &str) -> Result<ExtraFile, String> {
    object(v, path)?;
    Ok(ExtraFile {
        path: text(v, "path", path)?,
        size: size(v, exact, path)?,
        sha256: text(v, "sha256", path)?,
    })
}
fn s(v: &str) -> Json {
    Json::Str(v.into())
}
fn obj(fields: Vec<(&str, Json)>) -> Json {
    Json::Obj(fields.into_iter().map(|(k, v)| (k.into(), v)).collect())
}
fn extra_json(e: &ExtraFile) -> Json {
    obj(vec![
        ("path", s(&e.path)),
        ("size", s(&e.size.to_string())),
        ("sha256", s(&e.sha256)),
    ])
}
impl Manifest {
    pub fn from_json_str(text_input: &str) -> Result<Manifest, String> {
        let v = json::parse(text_input).map_err(|e| format!("manifest: {e}"))?;
        let exact = json::parse(&exact_sizes(text_input)).map_err(|e| format!("manifest: {e}"))?;
        object(&v, "manifest")?;
        if text(&v, "schema", "manifest")? != "opos-duo-backup/1" {
            return Err("manifest.schema: unknown schema".into());
        }
        let created_utc = text(&v, "created_utc", "manifest")?;
        if created_utc.is_empty() {
            return Err("manifest.created_utc: must not be empty".into());
        }
        let d = object(field(&v, "device", "manifest")?, "device")?;
        if text(d, "model", "device")? != "surfaceduo" {
            return Err("device.model: expected surfaceduo".into());
        }
        let a = object(field(&v, "acquisition", "manifest")?, "acquisition")?;
        let mut images = Vec::new();
        for (i, image) in array(field(&v, "images", "manifest")?, "images")?
            .iter()
            .enumerate()
        {
            let path = format!("images[{i}]");
            object(image, &path)?;
            images.push(ImageEntry {
                name: text(image, "name", &path)?,
                file: text(image, "file", &path)?,
                size: size(
                    image,
                    &exact.get("images").unwrap().as_array().unwrap()[i],
                    &path,
                )?,
                sha256: text(image, "sha256", &path)?,
                captured_utc: text(image, "captured_utc", &path)?,
                mode: mode(image, "mode", &path)?,
            });
        }
        let mut extra_files = Vec::new();
        if let Some(files) = v.get("extra_files") {
            for (i, e) in array(files, "extra_files")?.iter().enumerate() {
                extra_files.push(extra(
                    e,
                    &exact.get("extra_files").unwrap().as_array().unwrap()[i],
                    &format!("extra_files[{i}]"),
                )?);
            }
        }
        let recovery_image = v
            .get("recovery_image")
            .map(|e| extra(e, exact.get("recovery_image").unwrap(), "recovery_image"))
            .transpose()?;
        Ok(Self {
            created_utc,
            android_build: text(d, "android_build", "device")?,
            bootloader: text(d, "bootloader", "device")?,
            active_slot: text(d, "active_slot", "device")?,
            mode: mode(a, "mode", "acquisition")?,
            transport: Transport::parse(&text(a, "transport", "acquisition")?)
                .ok_or("acquisition.transport: invalid transport")?,
            images,
            extra_files,
            recovery_image,
        })
    }
    pub fn to_json_string(&self) -> String {
        let images = self
            .images
            .iter()
            .map(|e| {
                obj(vec![
                    ("name", s(&e.name)),
                    ("file", s(&e.file)),
                    ("size", s(&e.size.to_string())),
                    ("sha256", s(&e.sha256)),
                    ("captured_utc", s(&e.captured_utc)),
                    ("mode", s(e.mode.as_str())),
                ])
            })
            .collect();
        let mut v = obj(vec![
            ("schema", s("opos-duo-backup/1")),
            ("created_utc", s(&self.created_utc)),
            (
                "device",
                obj(vec![
                    ("model", s("surfaceduo")),
                    ("android_build", s(&self.android_build)),
                    ("bootloader", s(&self.bootloader)),
                    ("active_slot", s(&self.active_slot)),
                ]),
            ),
            (
                "acquisition",
                obj(vec![
                    ("mode", s(self.mode.as_str())),
                    ("transport", s(self.transport.as_str())),
                ]),
            ),
            ("images", Json::Arr(images)),
        ]);
        if let Json::Obj(fields) = &mut v {
            if !self.extra_files.is_empty() {
                fields.push((
                    "extra_files".into(),
                    Json::Arr(self.extra_files.iter().map(extra_json).collect()),
                ));
            }
            if let Some(e) = &self.recovery_image {
                fields.push(("recovery_image".into(), extra_json(e)));
            }
        }
        // Only size fields are emitted as unquoted decimal integers.
        json::to_string_pretty(&v)
            .lines()
            .map(|line| {
                if line.trim_start().starts_with("\"size\": ") {
                    line.replace('"', "").replacen("size:", "\"size\":", 1)
                } else {
                    line.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n"
    }
    pub fn image(&self, name: &str) -> Option<&ImageEntry> {
        self.images.iter().find(|e| e.name == name)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn fixture() -> Manifest {
        Manifest {
            created_utc: "<TIME>".into(),
            android_build: "<BUILD>".into(),
            bootloader: "<BOOTLOADER>".into(),
            active_slot: "a".into(),
            mode: CaptureMode::RamBoot,
            transport: Transport::Ingest,
            images: vec![ImageEntry {
                name: "misc".into(),
                file: "misc.img".into(),
                size: 5 * 1024 * 1024 * 1024,
                sha256: "a".repeat(64),
                captured_utc: "<TIME>".into(),
                mode: CaptureMode::RamBoot,
            }],
            extra_files: vec![],
            recovery_image: None,
        }
    }
    #[test]
    fn round_trip_and_lookup() {
        let mut m = fixture();
        assert_eq!(Manifest::from_json_str(&m.to_json_string()).unwrap(), m);
        assert!(m.image("misc").is_some());
        assert!(m.image("absent").is_none());
        m.extra_files.push(ExtraFile {
            path: "inventory/list.txt".into(),
            size: u64::MAX,
            sha256: "b".repeat(64),
        });
        m.recovery_image = Some(ExtraFile {
            path: "recovery/stock.zip".into(),
            size: 1,
            sha256: "c".repeat(64),
        });
        assert_eq!(Manifest::from_json_str(&m.to_json_string()).unwrap(), m);
    }
    #[test]
    fn rejections_name_fields() {
        let source = fixture().to_json_string();
        for (bad, path) in [
            (source.replace("opos-duo-backup/1", "bad"), "schema"),
            (
                source.replace("\"android_build\": \"<BUILD>\",", ""),
                "device.android_build",
            ),
            (
                source.replace("5368709120", "\"5368709120\""),
                "images[0].size",
            ),
            (source.replace("5368709120", "-1"), "images[0].size"),
            (
                source
                    .replace("\"images\": [", "\"images\": {")
                    .replace("  ]", "  }"),
                "manifest",
            ),
            (source.replace("ram-boot", "bad"), "mode"),
        ] {
            let e = Manifest::from_json_str(&bad).unwrap_err();
            assert!(e.contains(path), "{e}");
        }
        let mut v = json::parse(&source).unwrap();
        if let Json::Obj(fields) = &mut v {
            fields.iter_mut().find(|(k, _)| k == "images").unwrap().1 = Json::Null;
        }
        assert!(Manifest::from_json_str(&json::to_string_pretty(&v))
            .unwrap_err()
            .contains("images"));
    }
}
