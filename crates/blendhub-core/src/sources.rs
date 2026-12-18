//! Where builds come from: the release folders and the daily build server of blender.org.

use crate::{Channel, Checksum, Error, Fork, RemoteBuild, Result, Version, fetch};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    env, fs,
    path::PathBuf,
    sync::{LazyLock, Mutex},
    thread,
};

const RELEASES: &str = "https://download.blender.org/release/";
const BUILDER: &str = "https://builder.blender.org/download/";
const GITHUB: &str = "https://api.github.com/";
const EXTENSIONS: &str = "https://extensions.blender.org/";
/// Oldest series that is listed.
const OLDEST: (u32, u32) = (3, 0);
/// Requests made at the same time for release folders.
const PARALLEL: usize = 4;

#[derive(Debug, Clone)]
pub struct Sources {
    releases: String,
    builder: String,
    pub(crate) extensions: String,
    pub(crate) github: String,
    pub(crate) cache: Option<PathBuf>,
    pub(crate) agent: ureq::Agent,
}

/// What a release folder held last time. The folder's date tells if it has to be read again.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Folder {
    stamp: String,
    file: String,
    version: Version,
    size: Option<u64>,
    date: Option<i64>,
}

impl Sources {
    /// `cache` is a folder for remembering release lists between starts.
    pub fn new(cache: Option<PathBuf>) -> Self {
        let or = |name: &str, default: &str| env::var(name).unwrap_or_else(|_| default.into());
        let mut s = Self::at(&or("BLENDHUB_RELEASES", RELEASES), &or("BLENDHUB_BUILDER", BUILDER), cache);
        s.set_extensions(&or("BLENDHUB_EXTENSIONS", EXTENSIONS));
        s.set_github(&or("BLENDHUB_GITHUB", GITHUB));
        s
    }

    pub fn at(releases: &str, builder: &str, cache: Option<PathBuf>) -> Self {
        let slash = |s: &str| format!("{}/", s.trim_end_matches('/'));
        Self {
            releases: slash(releases),
            builder: slash(builder),
            extensions: EXTENSIONS.into(),
            github: GITHUB.into(),
            cache,
            agent: fetch::agent(),
        }
    }

    /// Uses another server with the same interface as GitHub's.
    pub fn set_github(&mut self, url: &str) {
        self.github = format!("{}/", url.trim_end_matches('/'));
    }

    /// Uses another server with the same interface as extensions.blender.org.
    pub fn set_extensions(&mut self, url: &str) {
        self.extensions = format!("{}/", url.trim_end_matches('/'));
    }

    /// The newest release of every series, newest first. LTS series are marked as such.
    pub fn releases(&self) -> Result<Vec<RemoteBuild>> {
        let index = fetch::text(&self.agent, &self.releases)?;
        let mut series = parse_index(&index);
        if series.is_empty() {
            return Err(Error::Format("no release folders".into()));
        }
        series.retain(|(n, _), _| *n >= OLDEST);

        let cache_file = self.cache.as_ref().map(|c| c.join("releases.json"));
        let old: HashMap<String, Folder> = cache_file
            .as_ref()
            .and_then(|f| fs::read_to_string(f).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();

        let todo = Mutex::new(series.into_iter());
        let found = Mutex::new(Vec::new());
        let failure = Mutex::new(None);
        thread::scope(|s| {
            for _ in 0..PARALLEL {
                s.spawn(|| {
                    loop {
                        let Some(((_, name), stamp)) = todo.lock().unwrap().next() else { return };
                        let folder = match old.get(&name) {
                            Some(f) if !stamp.is_empty() && f.stamp == stamp => Ok(Some(f.clone())),
                            _ => fetch::text(&self.agent, &format!("{}{name}/", self.releases))
                                .map(|html| newest_in_folder(&html, &stamp)),
                        };
                        match folder {
                            Ok(Some(f)) => found.lock().unwrap().push((name, f)),
                            Ok(None) => {} // no Linux build in this series
                            Err(e) => {
                                failure.lock().unwrap().get_or_insert(e);
                            }
                        }
                    }
                });
            }
        });
        let found = found.into_inner().unwrap();
        // One unreadable folder should not hide the others.
        if found.is_empty() {
            return Err(failure.into_inner().unwrap().unwrap_or(Error::Format("no builds".into())));
        }

        let mut builds: Vec<_> = found
            .iter()
            .map(|(name, f)| RemoteBuild {
                channel: if f.version.is_lts() { Channel::Lts } else { Channel::Stable },
                version: f.version,
                cycle: String::new(),
                branch: String::new(),
                hash: None,
                url: format!("{}{name}/{}", self.releases, f.file),
                checksum: Checksum::ListedAt(format!("{}{name}/blender-{}.sha256", self.releases, f.version)),
                size: f.size,
                date: f.date,
                fork: Fork::Blender,
                label: String::new(),
            })
            .collect();
        builds.sort_by_key(|b| std::cmp::Reverse(b.version));
        if let Some(file) = cache_file {
            let map: BTreeMap<_, _> = found.into_iter().collect();
            // Only saves time, so failing to write it is fine.
            let _ = fs::create_dir_all(file.parent().unwrap());
            let _ = fs::write(file, serde_json::to_string(&map).unwrap_or_default());
        }
        Ok(builds)
    }

    pub fn daily(&self) -> Result<Vec<RemoteBuild>> {
        self.builder_list("daily", Channel::Daily)
    }

    /// Builds of development branches and of patches under review.
    pub fn experimental(&self) -> Result<Vec<RemoteBuild>> {
        let mut builds = self.builder_list("experimental", Channel::Experimental)?;
        builds.extend(self.builder_list("patch", Channel::Experimental)?);
        builds.sort_by_key(|b| std::cmp::Reverse(b.date));
        Ok(builds)
    }

    fn builder_list(&self, kind: &str, channel: Channel) -> Result<Vec<RemoteBuild>> {
        let text = fetch::text(&self.agent, &format!("{}{kind}/?format=json&v=2", self.builder))?;
        parse_builder(&text, channel)
    }
}

fn arch() -> (&'static str, &'static str) {
    match env::consts::ARCH {
        "aarch64" => ("arm64", "aarch64"),
        _ => ("x64", "x86_64"),
    }
}

type Series = ((u32, u32), String);

/// Release folders by series, each with the date text the server shows beside it.
fn parse_index(html: &str) -> BTreeMap<Series, String> {
    static LINK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"href="(?:[^"]*/)?(Blender(\d+)\.(\d+))/?"[^>]*>[^<]*</a>([^<\n]*)"#).unwrap());
    LINK.captures_iter(html)
        .filter_map(|c| {
            let number = (c[2].parse().ok()?, c[3].parse().ok()?);
            let stamp = c[4].split_whitespace().take(2).collect::<Vec<_>>().join(" ");
            Some(((number, c[1].to_owned()), stamp))
        })
        .collect()
}

fn newest_in_folder(html: &str, stamp: &str) -> Option<Folder> {
    static LINK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"href="(?:[^"]*/)?(blender-(\d+\.\d+\.\d+)-linux-([a-z0-9]+)\.tar\.xz)"[^>]*>[^<]*</a>([^<\n]*)"#)
            .unwrap()
    });
    LINK.captures_iter(html)
        .filter(|c| &c[3] == arch().0)
        .filter_map(|c| {
            let mut info = c[4].split_whitespace();
            let date = info.next().and_then(parse_date);
            Some(Folder {
                stamp: stamp.to_owned(),
                file: c[1].to_owned(),
                version: c[2].parse().ok()?,
                size: info.nth(1).and_then(|s| s.parse().ok()),
                date,
            })
        })
        .max_by_key(|f| f.version)
}

/// "08-Dec-2026" as Unix time.
fn parse_date(s: &str) -> Option<i64> {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let mut p = s.split('-');
    let day: i64 = p.next()?.parse().ok()?;
    let name = p.next()?;
    let month = MONTHS.iter().position(|m| *m == name)? as i64 + 1;
    let year: i64 = p.next()?.parse().ok()?;
    // Days since 1970-01-01, counting years from March so that leap days come last.
    let y = if month <= 2 { year - 1 } else { year };
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    Some((y * 365 + y / 4 - y / 100 + y / 400 + of_year - 719_468) * 86_400)
}

fn parse_builder(text: &str, channel: Channel) -> Result<Vec<RemoteBuild>> {
    #[derive(Deserialize)]
    struct Entry {
        url: String,
        version: String,
        branch: Option<String>,
        patch: Option<String>,
        hash: Option<String>,
        platform: String,
        architecture: String,
        release_cycle: Option<String>,
        checksum: Option<String>,
        file_mtime: Option<serde_json::Value>,
        file_size: Option<serde_json::Value>,
    }
    fn number(v: Option<serde_json::Value>) -> Option<i64> {
        let v = v?;
        v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)).or_else(|| v.as_str()?.parse().ok())
    }
    let entries: Vec<serde_json::Value> = serde_json::from_str(text).map_err(|e| Error::Format(e.to_string()))?;
    let mut builds: Vec<_> = entries
        .into_iter()
        // An entry of an unknown form is skipped, the rest stays usable.
        .filter_map(|e| serde_json::from_value::<Entry>(e).ok())
        .filter(|e| {
            e.platform == "linux"
                && (e.architecture == arch().1 || (arch().1 == "x86_64" && e.architecture == "amd64"))
                && e.url.ends_with(".tar.xz")
        })
        .filter_map(|e| {
            let sum = e.checksum?.to_ascii_lowercase();
            if sum.len() != 64 || !sum.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            Some(RemoteBuild {
                channel,
                version: e.version.parse().ok()?,
                cycle: e.release_cycle.filter(|c| c != "stable").unwrap_or_default(),
                branch: e.patch.filter(|p| !p.is_empty()).or(e.branch).unwrap_or_default(),
                hash: e.hash,
                url: e.url,
                checksum: Checksum::Sha256(sum),
                size: number(e.file_size).and_then(|n| u64::try_from(n).ok()),
                date: number(e.file_mtime),
                fork: Fork::Blender,
                label: String::new(),
            })
        })
        .collect();
    // Newest build of each branch only.
    builds.sort_by_key(|b| std::cmp::Reverse((b.version, b.date)));
    let mut seen = std::collections::HashSet::new();
    builds.retain(|b| seen.insert(b.id()));
    Ok(builds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_lists_series_and_dates() {
        let html = "<a href=\"../\">../</a>\n\
            <a href=\"Blender3.6/\">Blender3.6/</a>      17-Jun-2025 08:37       -\n\
            <a href=\"Blender5.3/\">Blender5.3/</a>      08-Dec-2026 10:11       -\n\
            <a href=\"BlenderBenchmark2.0/\">BlenderBenchmark2.0/</a>  01-Jan-2020 00:00 -\n\
            <a href=\"Blender2.49b/\">Blender2.49b/</a>  01-Jan-2010 00:00 -\n";
        let found: Vec<_> = parse_index(html).into_iter().collect();
        assert_eq!(found.len(), 2);
        assert_eq!(found[1], (((5, 3), "Blender5.3".into()), "08-Dec-2026 10:11".into()));
    }

    #[test]
    fn folder_gives_highest_patch_by_number() {
        let html = "<a href=\"blender-4.5.9-linux-x64.tar.xz\">b</a> 10-Mar-2026 09:00 371000000\n\
            <a href=\"blender-4.5.18-linux-x64.tar.xz\">b</a> 08-Dec-2026 09:12 372466476\n\
            <a href=\"blender-4.5.18-windows-x64.zip\">b</a> 08-Dec-2026 09:12 1\n\
            <a href=\"blender-4.5.18.sha256\">b</a> 08-Dec-2026 09:12 900\n";
        let f = newest_in_folder(html, "x").unwrap();
        assert_eq!((f.version, f.size), (Version::new(4, 5, 18), Some(372_466_476)));
        assert_eq!(f.date, Some(1_796_688_000));
        // The same links without any date or size, which some server settings produce.
        let bare = newest_in_folder("<a href=\"blender-4.0.2-linux-x64.tar.xz\">b</a><a href=\"x\">x</a>", "").unwrap();
        assert_eq!((bare.size, bare.date), (None, None));
    }

    #[test]
    fn dates() {
        assert_eq!(parse_date("01-Jan-1970"), Some(0));
        assert_eq!(parse_date("29-Feb-2024"), Some(1_709_164_800));
        assert_eq!(parse_date("-"), None);
    }

    #[test]
    fn builder_entries() {
        let sum = "596CC5641638105542D37EDB0EFC0F29BD256A806D3E3C6414CA7BE4BD568B28";
        let entry = |version: &str, branch: &str, platform: &str, time: &str| {
            format!(
                r#"{{"url":"https://cdn.builder.blender.org/download/daily/blender-{version}-alpha+{branch}.e7f0c6a48a81-linux.x86_64-release.tar.xz",
                "app":"Blender","version":"{version}","risk_id":"alpha","branch":"{branch}","patch":"","hash":"e7f0c6a48a81",
                "platform":"{platform}","architecture":"x86_64","bitness":64,"file_mtime":{time},"file_name":"x","file_size":401017792,
                "file_extension":"xz","release_cycle":"alpha","checksum":"{sum}"}}"#
            )
        };
        let text = format!(
            "[{},{},{},{},{{\"odd\":1}}]",
            entry("5.4.0", "main", "linux", "100"),
            entry("5.4.0", "main", "linux", "\"200\""),
            entry("5.4.0", "main", "windows", "300"),
            entry("5.3.1", "v53", "linux", "50")
        );
        let b = parse_builder(&text, Channel::Daily).unwrap();
        assert_eq!(b.len(), 2);
        assert_eq!((b[0].id().as_str(), b[0].date, b[0].size), ("daily-main", Some(200), Some(401_017_792)));
        assert_eq!(b[0].checksum, Checksum::Sha256(sum.to_lowercase()));
        assert_eq!(b[1].id(), "daily-v53");
        assert!(parse_builder("<html>", Channel::Daily).is_err());
    }
}
