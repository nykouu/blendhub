//! Releases of add-ons on GitHub.

use crate::{
    Cancel, Error, Key, Library, Result, Sources, Stored, compare_versions, fetch, library, package, read_folder,
    read_package,
};
use serde::{Deserialize, Serialize};
use std::{fmt, fs, path::Path};

/// How often GitHub is asked, unless someone asks to check now.
const PAUSE: i64 = 6 * 60 * 60;

/// A project on GitHub, such as `nutti/Magic-UV`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct GitHub {
    owner: String,
    name: String,
}

impl GitHub {
    /// Reads `owner/name` or an address on github.com, also one of a page inside the project.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim().trim_end_matches('/');
        let rest = ["https://github.com/", "http://github.com/", "https://www.github.com/", "github.com/"]
            .iter()
            .find_map(|p| text.strip_prefix(p))
            .unwrap_or(text);
        let mut parts = rest.split(['/', '?', '#']);
        let owner = parts.next()?.to_owned();
        let name = parts.next()?.trim_end_matches(".git").to_owned();
        let fine = |s: &str| {
            !s.is_empty()
                && s.len() <= 100
                && s != "."
                && s != ".."
                && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        };
        // Only `owner/name` when no address was given.
        let plain = rest.len() == text.len();
        (fine(&owner) && fine(&name) && (!plain || parts.next().is_none())).then_some(Self { owner, name })
    }

    pub fn url(&self) -> String {
        format!("https://github.com/{self}")
    }

    pub fn releases_url(&self) -> String {
        format!("{}/releases", self.url())
    }
}

impl fmt::Display for GitHub {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.owner, self.name)
    }
}

impl From<GitHub> for String {
    fn from(g: GitHub) -> Self {
        g.to_string()
    }
}

impl TryFrom<String> for GitHub {
    type Error = String;

    fn try_from(s: String) -> std::result::Result<Self, String> {
        Self::parse(&s).ok_or_else(|| format!("not a GitHub project: {s}"))
    }
}

/// A file of a release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    /// SHA-256 as hexadecimal text, when GitHub knows it.
    pub hash: Option<String>,
    /// GitHub's archive of the source code, packed differently from a real release file.
    pub source: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    /// The tag without a leading `v`.
    pub version: String,
    pub file: Option<Asset>,
}

#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<ApiAsset>,
    zipball_url: Option<String>,
}

#[derive(Deserialize)]
struct ApiAsset {
    name: String,
    browser_download_url: String,
    digest: Option<String>,
}

fn version_of(tag: &str) -> String {
    let t = tag.trim();
    let t = t.strip_prefix("release-").or_else(|| t.strip_prefix("release_")).unwrap_or(t);
    let t = t.strip_prefix(['v', 'V']).unwrap_or(t);
    t.to_owned()
}

/// The file Blender would install: a zip, or one for Linux when there are several.
fn pick(assets: &[ApiAsset]) -> Option<&ApiAsset> {
    let other = ["windows", "win64", "win32", "macos", "darwin", "mac-", "-mac", "_mac", "arm64-mac"];
    let usable = |a: &&ApiAsset| {
        let n = a.name.to_lowercase();
        (n.ends_with(".zip") || n.ends_with(".py")) && !other.iter().any(|o| n.contains(o))
    };
    let mut list: Vec<&ApiAsset> = assets.iter().filter(usable).collect();
    let linux = |a: &&&ApiAsset| a.name.to_lowercase().contains("linux");
    if let Some(l) = list.iter().find(linux) {
        return Some(l);
    }
    // The shortest name is usually the plain one, without "source" or "docs".
    list.sort_by_key(|a| (!a.name.to_lowercase().ends_with(".zip"), a.name.len()));
    list.first().copied()
}

impl Sources {
    /// Finished releases, newest first.
    pub fn github_releases(&self, project: &GitHub) -> Result<Vec<Release>> {
        let url = format!("{}repos/{project}/releases?per_page=20", self.github);
        let text = fetch::text(&self.agent, &url)?;
        let list: Vec<ApiRelease> = serde_json::from_str(&text).map_err(|e| Error::Format(e.to_string()))?;
        let mut releases: Vec<Release> = list
            .into_iter()
            .filter(|r| !r.draft && !r.prerelease)
            .filter(|r| package::valid_version(&version_of(&r.tag_name)))
            .map(|r| {
                let file = pick(&r.assets).map(|a| Asset {
                    name: a.name.clone(),
                    url: a.browser_download_url.clone(),
                    hash: a.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")).map(str::to_lowercase),
                    source: false,
                });
                let source = || {
                    let url = r.zipball_url.clone()?;
                    Some(Asset { name: format!("{}.zip", project.name), url, hash: None, source: true })
                };
                Release { version: version_of(&r.tag_name), file: file.or_else(source), tag: r.tag_name }
            })
            .collect();
        releases.sort_by(|a, b| compare_versions(&b.version, &a.version));
        Ok(releases)
    }
}

/// What a check of a GitHub project found.
#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
pub enum Found {
    /// The newest release is in the library now.
    Added(Key, Stored),
    /// There is a newer version, but its file has to come from elsewhere.
    Announced(Key, String),
    Nothing,
}

impl Library {
    /// Adds the newest release of a project.
    pub fn add_github(&self, sources: &Sources, project: &GitHub, cancel: &Cancel) -> Result<(Key, Stored)> {
        let releases = sources.github_releases(project)?;
        let none = || Error::NotPackage(crate::tr("This project has no release with an add-on yet").into());
        let release = releases.iter().find(|r| r.file.is_some()).ok_or_else(none)?;
        let (key, stored) = self.download_release(sources, project, release, cancel)?;
        if let Some(mut r) = self.resource(&key) {
            r.links.github = Some(project.clone());
            r.checked = Some(library::now());
            r.release = Some(release.tag.clone());
            self.save_resource(&r)?;
        }
        Ok((key, stored))
    }

    fn download_release(
        &self,
        sources: &Sources,
        project: &GitHub,
        release: &Release,
        cancel: &Cancel,
    ) -> Result<(Key, Stored)> {
        let asset = release.file.as_ref().ok_or_else(|| Error::NotPackage("No file".into()))?;
        let safe = |c: char| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' };
        let name: String = format!("github-{}-{}", project.name, release.tag).chars().map(safe).collect();
        let file = self.unfinished(&format!("{name}.zip"))?;
        let _ = fs::remove_file(&file);
        fetch::file(&sources.agent, None, &asset.url, &file, cancel, &|_, _| {})?;
        if let Some(h) = &asset.hash
            && fetch::sha256(&file)? != *h
        {
            let _ = fs::remove_file(&file);
            return Err(Error::Checksum);
        }
        let result = self.unpack_release(&file, project, asset.source);
        let _ = fs::remove_file(&file);
        result
    }

    /// An archive of the source has a folder named after the commit, which would become an older add-on's
    /// name in Blender. That folder is named after the project instead.
    fn unpack_release(&self, file: &Path, project: &GitHub, source: bool) -> Result<(Key, Stored)> {
        let package = read_package(file)?;
        if !source || !package.legacy {
            return self.add_file(file, false);
        }
        let module: String =
            project.name.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
        let work = tempfile::tempdir()?;
        let mut zip = zip::ZipArchive::new(fs::File::open(file)?).map_err(|e| Error::Io(std::io::Error::other(e)))?;
        zip.extract(work.path()).map_err(|e| Error::Io(std::io::Error::other(e)))?;
        let top = fs::read_dir(work.path())?.flatten().find(|e| e.path().is_dir()).map(|e| e.path());
        let top = top.ok_or_else(|| Error::NotPackage(crate::tr("The archive is empty").into()))?;
        let named = work.path().join(&module);
        fs::rename(top, &named)?;
        read_folder(&named)?;
        self.add_file(&named, false)
    }

    /// Looks for new releases of resources that have a GitHub project. Without `now`, only those not
    /// checked in the last hours.
    pub fn check_github(&self, sources: &Sources, now: bool) -> Vec<(Key, Result<Found>)> {
        self.check_github_where(sources, now, |_| true)
    }

    /// Asks GitHub about one resource now, such as after its project was set.
    pub fn check_github_for(&self, sources: &Sources, key: &Key) -> Option<Result<Found>> {
        self.check_github_where(sources, true, |k| k == key).pop().map(|(_, f)| f)
    }

    fn check_github_where(
        &self,
        sources: &Sources,
        now: bool,
        take: impl Fn(&Key) -> bool,
    ) -> Vec<(Key, Result<Found>)> {
        let mut out = Vec::new();
        for mut r in self.resources().into_iter().filter(|r| take(&r.key)) {
            let Some(project) = r.links.github.clone() else { continue };
            if !now && r.checked.is_some_and(|c| library::now() - c < PAUSE) {
                continue;
            }
            let found = self.check_one(sources, &mut r, &project);
            r.checked = Some(library::now());
            // Read again: a download changed the list of versions.
            if let Some(mut fresh) = self.resource(&r.key) {
                (fresh.checked, fresh.announced, fresh.release) = (r.checked, r.announced.clone(), r.release.clone());
                let _ = self.save_resource(&fresh);
            }
            out.push((r.key.clone(), found));
        }
        out
    }

    fn check_one(&self, sources: &Sources, r: &mut crate::Resource, project: &GitHub) -> Result<Found> {
        let releases = sources.github_releases(project)?;
        let Some(newest) = releases.first() else { return Ok(Found::Nothing) };
        if r.release.as_ref() == Some(&newest.tag) {
            return Ok(Found::Nothing);
        }
        let have = r.versions[0].package.version.clone();
        // The file counts, unless it is another add-on, as with a project that only publishes its versions.
        if newest.file.as_ref().is_some_and(|f| !f.source || r.links.product.is_none()) {
            match self.download_release(sources, project, newest, &Cancel::default()) {
                Ok((key, stored)) if key == r.key => {
                    r.release = Some(newest.tag.clone());
                    // A release whose add-on keeps its version is nothing new.
                    let new = compare_versions(&stored.package.version, &have).is_gt();
                    return Ok(if new { Found::Added(key, stored) } else { Found::Nothing });
                }
                // Something else came along: it stays in the library as its own resource.
                Ok(_) | Err(Error::NotPackage(_)) => {}
                Err(e) => return Err(e),
            }
        }
        r.release = Some(newest.tag.clone());
        if compare_versions(&newest.version, &have).is_le() {
            return Ok(Found::Nothing);
        }
        r.announced = Some(newest.version.clone());
        Ok(Found::Announced(r.key.clone(), newest.version.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects() {
        let p = GitHub::parse("https://github.com/nutti/Magic-UV/releases/tag/v6.6").unwrap();
        assert_eq!((p.to_string(), p.url()), ("nutti/Magic-UV".into(), "https://github.com/nutti/Magic-UV".into()));
        assert_eq!(GitHub::parse("nutti/Magic-UV.git").unwrap().to_string(), "nutti/Magic-UV");
        for bad in ["nutti", "a/b/c", "https://gitlab.com/a/b", "a/..", ""] {
            assert!(GitHub::parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn tags_and_files() {
        assert_eq!(version_of("v6.6"), "6.6");
        assert_eq!(version_of("release-2.0.1"), "2.0.1");
        let a = |n: &str| ApiAsset { name: n.into(), browser_download_url: n.into(), digest: None };
        let list = [a("tool-windows.zip"), a("tool-macos.zip"), a("tool-linux-x64.zip"), a("tool.zip")];
        assert_eq!(pick(&list).unwrap().name, "tool-linux-x64.zip");
        let list = [a("docs.pdf"), a("tool-with-samples.zip"), a("tool.zip")];
        assert_eq!(pick(&list).unwrap().name, "tool.zip");
        assert!(pick(&[a("notes.txt")]).is_none());
    }
}
