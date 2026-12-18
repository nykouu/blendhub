//! Reading add-ons, themes and asset libraries from zips, folders and single Python files.

use crate::{Error, Result, Version};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    fs::{self, File},
    io::{Read, Write},
    path::Path,
    sync::LazyLock,
};

pub(crate) const MANIFEST: &str = "blender_manifest.toml";
/// More than any real manifest or `__init__.py` start needs.
const TEXT_LIMIT: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    #[default]
    AddOn,
    Theme,
    AssetLibrary,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::AddOn => crate::tr("Add-on"),
            Self::Theme => crate::tr("Theme"),
            Self::AssetLibrary => crate::tr("Asset Library"),
        }
    }
}

/// What a package says about itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Package {
    pub id: String,
    pub name: String,
    pub version: String,
    pub kind: Kind,
    pub tagline: String,
    pub maintainer: String,
    pub website: String,
    pub license: Vec<String>,
    pub tags: Vec<String>,
    /// What it asks for, such as "network", and why.
    pub permissions: Vec<(String, String)>,
    pub platforms: Vec<String>,
    pub blender_min: Option<Version>,
    /// The first version it does not work with.
    pub blender_max: Option<Version>,
    /// An add-on from before Blender 4.2, without a manifest.
    pub legacy: bool,
}

/// The name Blender gives this system.
pub(crate) fn platform() -> &'static str {
    if cfg!(target_arch = "aarch64") { "linux-arm64" } else { "linux-x64" }
}

impl Package {
    /// Why it cannot be used with this Blender, or `None` when it can.
    pub fn unfit(&self, blender: Version) -> Option<String> {
        if !self.platforms.is_empty() && !self.platforms.iter().any(|p| p == platform()) {
            return Some(crate::tr("Not made for Linux on this processor").into());
        }
        if !self.legacy && blender < Version::new(4, 2, 0) {
            return Some(crate::tr("Needs Blender 4.2 or newer").into());
        }
        if self.kind == Kind::AssetLibrary && blender < Version::new(5, 3, 0) {
            return Some(crate::tr("Needs Blender 5.3 or newer").into());
        }
        match (self.blender_min, self.blender_max) {
            (Some(min), _) if blender < min => Some(crate::trf("Needs Blender {0} or newer", &[&short(min)])),
            (_, Some(max)) if blender >= max => Some(crate::trf("Only works before Blender {0}", &[&short(max)])),
            _ => None,
        }
    }
}

/// "4.2" for 4.2.0 and "4.2.1" otherwise.
pub(crate) fn short(v: Version) -> String {
    if v.patch == 0 { v.series() } else { v.to_string() }
}

/// Names become folder names and Python modules, so only harmless ones are accepted.
pub(crate) fn valid_id(id: &str, legacy: bool) -> bool {
    !id.is_empty()
        && id.len() <= 120
        && !id.starts_with(['-', '.'])
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || (legacy && c == '-'))
}

/// Versions become file names.
pub(crate) fn valid_version(v: &str) -> bool {
    v.starts_with(|c: char| c.is_ascii_digit())
        && v.len() <= 100
        && v.chars().all(|c| c.is_ascii_alphanumeric() || ".+-_".contains(c))
}

/// Orders versions by number. A prerelease comes before its release.
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    let split = |v: &str| {
        let v = v.split('+').next().unwrap_or_default().to_owned();
        let (numbers, pre) = v.split_once('-').map_or((v.as_str(), None), |(n, p)| (n, Some(p)));
        let mut numbers: Vec<u64> = numbers.split('.').map(|n| n.parse().unwrap_or(0)).collect();
        while numbers.last() == Some(&0) {
            numbers.pop();
        }
        (numbers, pre.map(str::to_owned))
    };
    let part = |a: &str, b: &str| match (a.parse::<u64>(), b.parse::<u64>()) {
        (Ok(a), Ok(b)) => a.cmp(&b),
        (Ok(_), Err(_)) => Ordering::Less,
        (Err(_), Ok(_)) => Ordering::Greater,
        _ => a.cmp(b),
    };
    let ((na, pa), (nb, pb)) = (split(a), split(b));
    na.cmp(&nb).then_with(|| match (pa, pb) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(a), Some(b)) => {
            let (a, b): (Vec<_>, Vec<_>) = (a.split('.').collect(), b.split('.').collect());
            let differing = a.iter().zip(&b).map(|(a, b)| part(a, b)).find(|o| o.is_ne());
            differing.unwrap_or_else(|| a.len().cmp(&b.len()))
        }
    })
}

fn strings(v: Option<&serde_json::Value>) -> Vec<String> {
    v.and_then(|v| v.as_array()).into_iter().flatten().filter_map(|v| v.as_str()).map(str::to_owned).collect()
}

/// Reads the fields that a manifest and a repository's listing share.
pub(crate) fn from_fields(m: &serde_json::Value) -> Result<Package> {
    let text = |k: &str| m.get(k).and_then(|v| v.as_str()).unwrap_or_default().trim().to_owned();
    let no = |why: &str| Error::NotPackage(why.into());
    let kind = match text("type").as_str() {
        "add-on" => Kind::AddOn,
        "theme" => Kind::Theme,
        "asset-library" => Kind::AssetLibrary,
        _ => return Err(no(crate::tr("This kind of extension is not supported yet"))),
    };
    let version = |k: &str| text(k).parse::<Version>().ok();
    let p = Package {
        id: text("id"),
        name: text("name"),
        version: text("version"),
        kind,
        tagline: text("tagline"),
        maintainer: text("maintainer"),
        website: text("website"),
        license: strings(m.get("license")).iter().map(|l| l.trim_start_matches("SPDX:").to_owned()).collect(),
        tags: strings(m.get("tags")),
        permissions: match m.get("permissions") {
            Some(serde_json::Value::Object(o)) => {
                o.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_owned())).collect()
            }
            other => strings(other).into_iter().map(|p| (p, String::new())).collect(),
        },
        platforms: strings(m.get("platforms")),
        blender_min: version("blender_version_min"),
        blender_max: version("blender_version_max"),
        legacy: false,
    };
    if !valid_id(&p.id, false) || !valid_version(&p.version) || p.name.is_empty() {
        return Err(no(crate::tr("Its manifest has no usable name, ID or version")));
    }
    Ok(p)
}

pub(crate) fn from_manifest(text: &str) -> Result<Package> {
    let value: serde_json::Value = toml::from_str(text)
        .map_err(|_| Error::NotPackage(crate::tr("Its blender_manifest.toml is damaged").into()))?;
    from_fields(&value)
}

/// Reads `bl_info` without running any code.
pub(crate) fn from_legacy(module: &str, code: &str) -> Option<Package> {
    static START: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^bl_info\s*(?::[^=\n]+)?=\s*\{").unwrap());
    static TEXT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"["'](name|description|author|doc_url|wiki_url)["']\s*:\s*\(?\s*(?:"((?:[^"\\\n]|\\.)*)"|'((?:[^'\\\n]|\\.)*)')"#)
            .unwrap()
    });
    static NUMBERS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"["'](version|blender)["']\s*:\s*[(\[]([\d\s,]+)[)\]]"#).unwrap());
    let info = &code[START.find(code)?.end()..];
    // The closing brace stands at the start of a line or ends a short one.
    let info = &info[..info.find("\n}").or_else(|| info.find('}')).unwrap_or(info.len())];
    if !valid_id(module, true) {
        return None;
    }
    let mut p = Package { id: module.to_owned(), name: module.to_owned(), legacy: true, ..Package::default() };
    p.version = "0".into();
    for c in TEXT.captures_iter(info) {
        let value = c.get(2).or(c.get(3)).map_or("", |m| m.as_str()).replace("\\\"", "\"").replace("\\'", "'");
        match &c[1] {
            "name" if !value.trim().is_empty() => p.name = value,
            "description" => p.tagline = value,
            "author" => p.maintainer = value,
            "doc_url" | "wiki_url" if value.starts_with("http") => p.website = value,
            _ => {}
        }
    }
    for c in NUMBERS.captures_iter(info) {
        let n: Vec<u32> = c[2].split(',').filter_map(|n| n.trim().parse().ok()).collect();
        if &c[1] == "version" && !n.is_empty() {
            p.version = n.iter().map(u32::to_string).collect::<Vec<_>>().join(".");
        } else if &c[1] == "blender" {
            let at = |i| n.get(i).copied().unwrap_or(0);
            p.blender_min = Some(Version::new(at(0), at(1), at(2)));
        }
    }
    Some(p)
}

fn limited(r: impl Read) -> Result<String> {
    let mut bytes = Vec::new();
    r.take(TEXT_LIMIT).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Reads a zip, or a `.py` file of an older add-on.
pub fn read_package(path: &Path) -> Result<Package> {
    let nothing = || Error::NotPackage(crate::tr("No add-on, theme or asset library was found in it").into());
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("py")) {
        let module = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        return from_legacy(module, &limited(File::open(path)?)?).ok_or_else(nothing);
    }
    let damaged = |_| Error::NotPackage(crate::tr("This is not a zip file, or it is damaged").into());
    let mut zip = zip::ZipArchive::new(File::open(path)?).map_err(damaged)?;
    let names: Vec<String> = zip.file_names().map(str::to_owned).collect();
    // The manifest is at the top, or in the only folder there.
    let manifest = names.iter().filter(|n| n.rsplit('/').next() == Some(MANIFEST) && n.matches('/').count() <= 1);
    if let Some(name) = manifest.min_by_key(|n| n.len()) {
        return from_manifest(&limited(zip.by_name(name).map_err(damaged)?)?);
    }
    let start = |n: &&String| n.ends_with("/__init__.py") && n.matches('/').count() == 1;
    let single = |n: &&String| n.ends_with(".py") && !n.contains('/') && *n != "__init__.py";
    for name in names.iter().filter(start).chain(names.iter().filter(single)) {
        let code = limited(zip.by_name(name).map_err(damaged)?)?;
        let module = name.trim_end_matches("/__init__.py").trim_end_matches(".py");
        if let Some(p) = from_legacy(module, &code) {
            return Ok(p);
        }
    }
    Err(nothing())
}

/// Reads an unpacked add-on: a folder with a manifest or `bl_info`, or a single `.py` file.
pub fn read_folder(path: &Path) -> Result<Package> {
    if path.is_file() {
        return read_package(path);
    }
    if let Ok(f) = File::open(path.join(MANIFEST)) {
        return from_manifest(&limited(f)?);
    }
    let nothing = || Error::NotPackage(crate::tr("No add-on, theme or asset library was found in this folder").into());
    let code = limited(File::open(path.join("__init__.py")).map_err(|_| nothing())?)?;
    from_legacy(path.file_name().and_then(|n| n.to_str()).unwrap_or_default(), &code).ok_or_else(nothing)
}

/// Makes a zip of an unpacked add-on that Blender can install.
pub(crate) fn pack(source: &Path, package: &Package, target: &Path) -> Result<()> {
    let bad = |e: zip::result::ZipError| Error::Io(std::io::Error::other(e));
    let options = zip::write::SimpleFileOptions::default().large_file(true);
    let mut zip = zip::ZipWriter::new(File::create(target)?);
    if source.is_file() {
        zip.start_file(format!("{}.py", package.id), options).map_err(bad)?;
        zip.write_all(&fs::read(source)?)?;
    } else {
        let inside = if package.legacy { format!("{}/", package.id) } else { String::new() };
        let mut folders = vec![(source.to_owned(), inside)];
        while let Some((folder, prefix)) = folders.pop() {
            let mut entries: Vec<_> = fs::read_dir(folder)?.collect::<std::io::Result<_>>()?;
            entries.sort_by_key(|e| e.file_name());
            for e in entries {
                let name = e
                    .file_name()
                    .into_string()
                    .map_err(|_| Error::NotPackage("A file name in it is damaged".into()))?;
                // The same that Blender leaves out when it builds an extension.
                if name == "__pycache__" || name == ".git" || (prefix.is_empty() && name.ends_with(".zip")) {
                    continue;
                }
                let kind = e.path().metadata()?;
                if kind.is_dir() {
                    if !e.file_type()?.is_symlink() {
                        folders.push((e.path(), format!("{prefix}{name}/")));
                    }
                } else if kind.is_file() {
                    zip.start_file(format!("{prefix}{name}"), options).map_err(bad)?;
                    std::io::copy(&mut File::open(e.path())?, &mut zip)?;
                }
            }
        }
    }
    zip.finish().map_err(bad)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_order() {
        let sorted = ["0.9", "1.0.0-alpha", "1.0.0-alpha.2", "1.0.0-alpha.10", "1.0.0-beta", "1.0.0", "1.2", "1.10.0"];
        for w in sorted.windows(2) {
            assert_eq!(compare_versions(w[0], w[1]), Ordering::Less, "{w:?}");
        }
        assert_eq!(compare_versions("1.2", "1.2.0+build5"), Ordering::Equal);
    }

    #[test]
    fn legacy_info() {
        let code = r#"
# bl_info = {"name": "comment"}
bl_info = {
    "name": "Tidy \"Up\"",
    'description': 'Cleans {everything}',
    "version": (1, 4,
        2),
    "blender": (3, 6, 0),
    "author": "A, B",
}
other = {"version": (9, 9)}
"#;
        let p = from_legacy("tidy-main", code).unwrap();
        assert_eq!((p.name.as_str(), p.version.as_str()), ("Tidy \"Up\"", "1.4.2"));
        assert_eq!((p.tagline.as_str(), p.blender_min), ("Cleans {everything}", Some(Version::new(3, 6, 0))));
        assert_eq!(from_legacy("x", "bl_info = {'name': 'One', 'version': (2, 0)}").unwrap().version, "2.0");
        assert!(from_legacy("../x", code).is_none());
        assert!(from_legacy("x", "print('no')").is_none());
    }

    #[test]
    fn manifests() {
        let m = r#"
schema_version = "1.0.0"
id = "demo"
version = "1.0.0-rc.1"
name = "Demo"
type = "add-on"
blender_version_min = "4.2.0"
blender_version_max = "5.1.0"
license = ["SPDX:GPL-3.0-or-later"]
[permissions]
network = "Looks up prices"
[build]
paths = ["a.py"]
"#;
        let p = from_manifest(m).unwrap();
        assert_eq!(p.permissions, [("network".into(), "Looks up prices".into())]);
        assert_eq!(p.license, ["GPL-3.0-or-later"]);
        assert!(p.unfit(Version::new(5, 0, 2)).is_none());
        assert_eq!(p.unfit(Version::new(5, 1, 0)).unwrap(), "Only works before Blender 5.1");
        assert_eq!(p.unfit(Version::new(4, 1, 1)).unwrap(), "Needs Blender 4.2 or newer");
        assert!(from_manifest(&m.replace("\"demo\"", "\"../demo\"")).is_err());
        assert!(from_manifest(&m.replace("1.0.0-rc.1", "../1")).is_err());
    }
}
