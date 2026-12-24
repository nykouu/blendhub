//! Where builds come from: the release folders of blender.org or its official mirrors, and the daily
//! build server of blender.org.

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
/// Official mirrors of download.blender.org, asked in this order when it refuses programs (it sends
/// a browser check at times) or cannot be reached. They hold the same files and checksum lists.
const MIRRORS: [&str; 3] = [
    "https://ftp.nluug.nl/pub/graphics/blender/release/",
    "https://mirrors.ocf.berkeley.edu/blender/release/",
    "https://mirror.clarkson.edu/blender/release/",
];
const BUILDER: &str = "https://builder.blender.org/download/";
const GITHUB: &str = "https://api.github.com/";
const EXTENSIONS: &str = "https://extensions.blender.org/";
/// Oldest series that is listed: the first with Linux builds for 64-bit PCs.
const OLDEST: (u32, u32) = (2, 40);
/// Requests made at the same time for release folders.
const PARALLEL: usize = 4;

#[derive(Debug, Clone)]
pub struct Sources {
    /// blender.org first, then its mirrors.
    releases: Vec<String>,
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
    /// The folder's list of checksums for the file, if it has one.
    sums: Option<String>,
}

impl Sources {
    /// `cache` is a folder for remembering release lists between starts.
    pub fn new(cache: Option<PathBuf>) -> Self {
        let or = |name: &str, default: &str| env::var(name).unwrap_or_else(|_| default.into());
        let mut s = Self::at(&or("BLENDHUB_RELEASES", RELEASES), &or("BLENDHUB_BUILDER", BUILDER), cache);
        if env::var_os("BLENDHUB_RELEASES").is_none() {
            s.releases.extend(MIRRORS.iter().map(|m| (*m).to_owned()));
        }
        s.set_extensions(&or("BLENDHUB_EXTENSIONS", EXTENSIONS));
        s.set_github(&or("BLENDHUB_GITHUB", GITHUB));
        s
    }

    pub fn at(releases: &str, builder: &str, cache: Option<PathBuf>) -> Self {
        let slash = |s: &str| format!("{}/", s.trim_end_matches('/'));
        Self {
            releases: vec![slash(releases)],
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

    /// Adds a mirror of the release folders, asked after the others.
    pub fn add_release_mirror(&mut self, url: &str) {
        self.releases.push(format!("{}/", url.trim_end_matches('/')));
    }

    /// The same file on every release server, `url`'s own first. Empty for other addresses.
    pub(crate) fn release_copies(&self, url: &str) -> Vec<String> {
        let Some((own, path)) = self.releases.iter().find_map(|b| Some((b, url.strip_prefix(b.as_str())?))) else {
            return Vec::new();
        };
        let mut all = vec![url.to_owned()];
        all.extend(self.releases.iter().filter(|b| *b != own).map(|b| format!("{b}{path}")));
        all
    }

    /// Where to read the checksum of `file` from: the list at `listed`, on blender.org if it is
    /// there, else on another mirror than the file's own, so that one changed mirror cannot vouch for
    /// itself.
    pub(crate) fn checksum_copies(&self, listed: &str, file: &str) -> Vec<String> {
        let copies = self.release_copies(listed);
        if copies.is_empty() {
            return vec![listed.to_owned()];
        }
        let official = &self.releases[0];
        let own = self.releases.iter().find(|b| file.starts_with(b.as_str()));
        copies.into_iter().filter(|c| own == Some(official) || own.is_none_or(|o| !c.starts_with(o.as_str()))).collect()
    }

    /// The newest release of every series, newest first. LTS series are marked as such.
    pub fn releases(&self) -> Result<Vec<RemoteBuild>> {
        // The first server that gives its list is asked for everything else too.
        let mut first_error = None;
        let mut found = None;
        for base in &self.releases {
            match fetch::text(&self.agent, base) {
                Ok(index) if !parse_index(&index).is_empty() => {
                    found = Some((base, index));
                    break;
                }
                Ok(_) => {
                    first_error.get_or_insert(Error::Format("no release folders".into()));
                }
                Err(e) => {
                    first_error.get_or_insert(e);
                }
            }
        }
        let Some((base, index)) = found else {
            return Err(first_error.unwrap_or(Error::Format("no release folders".into())));
        };
        let mut series = parse_index(&index);
        series.retain(|(n, _), _| *n >= OLDEST);

        let cache_file = self.cache.as_ref().map(|c| c.join("releases-2.json"));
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
                            _ => fetch::text(&self.agent, &format!("{base}{name}/"))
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
            // Letter releases sometimes have folders of their own (Blender2.49b): the newest wins.
            .filter(|(_, f)| {
                !found.iter().any(|(_, g)| g.version.series() == f.version.series() && g.version > f.version)
            })
            .map(|(name, f)| RemoteBuild {
                channel: if f.version.is_lts() { Channel::Lts } else { Channel::Stable },
                version: f.version,
                cycle: String::new(),
                branch: String::new(),
                hash: None,
                url: format!("{base}{name}/{}", f.file),
                checksum: match &f.sums {
                    Some(list) => Checksum::ListedAt(format!("{base}{name}/{list}")),
                    None => Checksum::Unknown,
                },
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

/// A server's line for one link: what follows the link up to the end of the line, without markup.
/// download.blender.org writes "08-Dec-2026 10:11  405880728"; some mirrors write a table with
/// "387.1 MiB" and "2026-Dec-08 10:06".
fn after_link(rest: &str) -> String {
    static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]*>").unwrap());
    TAG.replace_all(rest, " ").into_owned()
}

/// The date and time in a line, as written there.
fn stamp_in(text: &str) -> Option<(&str, &str)> {
    static DATE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\b(\d{1,4}-[A-Z][a-z]{2}-\d{1,4})\s+(\d{1,2}:\d{2})").unwrap());
    let c = DATE.captures(text)?;
    Some((c.get(1)?.as_str(), c.get(2)?.as_str()))
}

/// A size in bytes, or with a unit as in "387.1 MiB", before or after the date.
fn size_in(text: &str) -> Option<u64> {
    static SIZE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:^|\s)(\d+(?:\.\d+)?)\s*(B|[KMG]i?B?|bytes)?(?:\s|$)").unwrap());
    let rest = match stamp_in(text) {
        Some((date, time)) => text.replacen(date, " ", 1).replacen(time, " ", 1),
        None => text.to_owned(),
    };
    let c = SIZE.captures_iter(&rest).last()?;
    let n: f64 = c[1].parse().ok()?;
    let unit = match c.get(2).map(|u| u.as_str().chars().next().unwrap_or('B')) {
        Some('K') => 1024.0,
        Some('M') => 1024.0 * 1024.0,
        Some('G') => 1024.0 * 1024.0 * 1024.0,
        _ => 1.0,
    };
    Some((n * unit) as u64)
}

/// Release folders by series, each with the date text the server shows beside it.
fn parse_index(html: &str) -> BTreeMap<Series, String> {
    static LINK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"href="(?:[^"]*/)?(Blender(\d+)\.(\d+)[a-z]?)/?"[^>]*>[^<]*</a>([^\n]*)"#).unwrap()
    });
    LINK.captures_iter(html)
        .filter_map(|c| {
            let number = (c[2].parse().ok()?, c[3].parse().ok()?);
            let rest = after_link(&c[4]);
            let stamp = stamp_in(&rest).map(|(d, t)| format!("{d} {t}")).unwrap_or_default();
            Some(((number, c[1].to_owned()), stamp))
        })
        .collect()
}

/// The newest release in a folder for this computer, and how well each file suits it.
///
/// The names changed over the years: blender-5.3.1-linux-x64.tar.xz, blender-2.83.0-linux64.tar.xz,
/// blender-2.79b-linux-glibc219-x86_64.tar.bz2, blender-2.49b-linux-glibc236-py26-x86_64.tar.bz2,
/// blender-2.40-linux-glibc2.3.2-x86_64-py24-static.tar.bz2. Test versions (2.80rc1, 2.5-alpha0)
/// do not match.
fn newest_in_folder(html: &str, stamp: &str) -> Option<Folder> {
    static LINK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"href="(?:[^"]*/)?(blender-(\d+\.\d+(?:\.\d+)?[a-z]?)-linux([-.a-z0-9_]*?)\.tar\.(?:xz|bz2|gz))"[^>]*>[^<]*</a>([^\n]*)"#,
        )
        .unwrap()
    });
    LINK.captures_iter(html)
        .filter_map(|c| {
            let fit = fit(&c[3])?;
            let rest = after_link(&c[4]);
            let version: Version = c[2].parse().ok()?;
            let folder = Folder {
                stamp: stamp.to_owned(),
                file: c[1].to_owned(),
                version,
                size: size_in(&rest),
                date: stamp_in(&rest).and_then(|(d, _)| parse_date(d)),
                sums: sums_for(html, version),
            };
            Some(((version, fit), folder))
        })
        .max_by_key(|(key, _)| *key)
        .map(|(_, f)| f)
}

/// How well a file suits this computer, from what follows "linux" in its name; `None` when it is
/// for another kind of computer. Among old builds of one version, the self-contained ("static")
/// ones come first, because the others need libraries current systems lack; then the newest
/// Python and C library they were made with.
fn fit(name: &str) -> Option<(bool, u32, u32)> {
    let words: Vec<&str> = name.split('-').filter(|w| !w.is_empty()).collect();
    let ours = match arch().0 {
        "x64" => name == "64" || words.iter().any(|w| *w == "x64" || *w == "x86_64"),
        a => words.iter().any(|w| *w == a || *w == arch().1),
    };
    if !ours {
        return None;
    }
    let number = |prefix: &str| {
        words.iter().find_map(|w| w.strip_prefix(prefix)?.replace('.', "").parse::<u32>().ok()).unwrap_or(0)
    };
    Some((words.contains(&"static"), number("py"), number("glibc")))
}

/// Which of a folder's checksum lists holds this version. SHA-256 lists came with 2.79, MD5 lists
/// before; some old folders have none.
fn sums_for(html: &str, version: Version) -> Option<String> {
    let short = version.to_string().replace('.', "");
    [
        format!("blender-{version}.sha256"),
        format!("release{short}.sha256"),
        format!("blender-{version}.md5"),
        format!("release{short}.md5"),
        "checksums.md5".to_owned(),
    ]
    .into_iter()
    .find(|name| html.contains(&format!("href=\"{name}\"")) || html.contains(&format!("/{name}\"")))
}

/// "08-Dec-2026" or "2026-Dec-08" as Unix time.
fn parse_date(s: &str) -> Option<i64> {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let mut p = s.split('-');
    let (first, name, last): (i64, &str, i64) = (p.next()?.parse().ok()?, p.next()?, p.next()?.parse().ok()?);
    let (day, year) = if first > 31 { (last, first) } else { (first, last) };
    let month = MONTHS.iter().position(|m| *m == name)? as i64 + 1;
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
            <a href=\"Blender2.49b/\">Blender2.49b/</a>  01-Jan-2010 00:00 -\n\
            <a href=\"Blender2.53beta/\">Blender2.53beta/</a>  01-Jan-2010 00:00 -\n";
        let found: Vec<_> = parse_index(html).into_iter().collect();
        assert_eq!(found.len(), 3);
        assert_eq!(found[0].0, ((2, 49), "Blender2.49b".into()));
        assert_eq!(found[2], (((5, 3), "Blender5.3".into()), "08-Dec-2026 10:11".into()));
    }

    #[test]
    fn mirror_pages() {
        // ftp.nluug.nl and mirrors.ocf.berkeley.edu, December 2026
        let index = r#"<tr><td class="link"><a href="Blender5.2/" title="Blender5.2">Blender5.2/</a></td><td class="size">-</td><td class="date">2026-Dec-15 08:50</td></tr>
<tr><td class="link"><a href="Blender5.3/" title="Blender5.3">Blender5.3/</a></td><td class="size">-</td><td class="date">2026-Dec-08 10:11</td></tr>"#;
        let found = parse_index(index);
        assert_eq!(found.get(&((5, 3), "Blender5.3".into())).map(String::as_str), Some("2026-Dec-08 10:11"));
        let folder = r#"<tr><td class="link"><a href="blender-5.3.0-linux-x64.tar.xz" title="blender-5.3.0-linux-x64.tar.xz">blender-5.3.0-linux-x64.tar.xz</a></td><td class="size">388.1 MiB</td><td class="date">2026-Nov-10 09:00</td></tr>
<tr><td class="link"><a href="blender-5.3.1-linux-x64.tar.xz" title="blender-5.3.1-linux-x64.tar.xz">blender-5.3.1-linux-x64.tar.xz</a></td><td class="size">387.1 MiB</td><td class="date">2026-Dec-08 10:06</td></tr>
<tr><td class="link"><a href="blender-5.3.1.sha256" title="blender-5.3.1.sha256">blender-5.3.1.sha256</a></td><td class="size">580 B</td><td class="date">2026-Dec-08 10:06</td></tr>"#;
        let f = newest_in_folder(folder, "s").unwrap();
        assert_eq!((f.file.as_str(), f.version), ("blender-5.3.1-linux-x64.tar.xz", Version::new(5, 3, 1)));
        assert_eq!(f.size, Some((387.1 * 1024.0 * 1024.0) as u64));
        assert_eq!(f.date, parse_date("08-Dec-2026"));
        // mirror.clarkson.edu writes it as download.blender.org does
        let plain = "<a href=\"blender-5.3.1-linux-x64.tar.xz\">blender-5.3.1-linux-x64.tar.xz</a>                     08-Dec-2026 10:06           405880728\n";
        assert_eq!(newest_in_folder(plain, "s").unwrap().size, Some(405_880_728));
        assert_eq!(parse_date("2026-Dec-08"), parse_date("08-Dec-2026"));
    }

    #[test]
    fn old_folders() {
        let page = |files: &[&str]| {
            files.iter().map(|f| format!("<a href=\"{f}\">{f}</a> 01-Jan-2010 00:00 1000\n")).collect::<String>()
        };
        let pick = |files: &[&str]| newest_in_folder(&page(files), "").map(|f| (f.file, f.version.to_string(), f.sums));
        if arch().0 != "x64" {
            return;
        }
        assert_eq!(
            pick(&[
                "blender-2.79a-linux-glibc219-x86_64.tar.bz2",
                "blender-2.79b-linux-glibc219-i686.tar.bz2",
                "blender-2.79b-linux-glibc219-x86_64.tar.bz2",
                "release279b.md5",
                "release279b.sha256",
                "release279a.sha256"
            ]),
            Some((
                "blender-2.79b-linux-glibc219-x86_64.tar.bz2".into(),
                "2.79b".into(),
                Some("release279b.sha256".into())
            ))
        );
        assert_eq!(
            pick(&["blender-2.80rc3-linux-glibc217-x86_64.tar.bz2", "blender-2.80-linux-glibc217-x86_64.tar.bz2"]),
            Some(("blender-2.80-linux-glibc217-x86_64.tar.bz2".into(), "2.80".into(), None))
        );
        assert_eq!(
            pick(&["blender-2.83.9-linux64.tar.xz", "blender-2.83.20-linux-x64.tar.xz", "blender-2.83.20.sha256"]),
            Some(("blender-2.83.20-linux-x64.tar.xz".into(), "2.83.20".into(), Some("blender-2.83.20.sha256".into())))
        );
        assert_eq!(pick(&["blender-2.82a-linux64.tar.xz"]).unwrap().1, "2.82a");
        assert_eq!(
            pick(&[
                "blender-2.49b-linux-glibc236-py25-x86_64.tar.bz2",
                "blender-2.49b-linux-glibc236-py26-x86_64.tar.bz2",
                "blender-2.49b-linux-glibc236-py26-i386.tar.bz2",
                "release249b.md5"
            ]),
            Some((
                "blender-2.49b-linux-glibc236-py26-x86_64.tar.bz2".into(),
                "2.49b".into(),
                Some("release249b.md5".into())
            ))
        );
        assert_eq!(
            pick(&[
                "blender-2.40-linux-glibc2.3.2-x86_64-py24-static.tar.bz2",
                "blender-2.40-linux-glibc2.3.2-x86_64-py24.tar.bz2",
                "blender-2.40-linux-glibc2.3.2-x86_64-py23-static.tar.bz2",
                "blender-2.40-linux-glibc232-py24-i386.tar.bz2"
            ])
            .unwrap()
            .0,
            "blender-2.40-linux-glibc2.3.2-x86_64-py24-static.tar.bz2"
        );
        assert_eq!(
            pick(&["blender-2.65a-linux-glibc27-x86_64.tar.bz2", "blender-2.65a-linux-glibc211-x86_64.tar.bz2"])
                .unwrap()
                .0,
            "blender-2.65a-linux-glibc211-x86_64.tar.bz2"
        );
        assert_eq!(
            pick(&[
                "blender-2.5-alpha2-linux-glibc27-x86_64.tar.bz2",
                "blender-2.27.NewPy1-linux-glibc2.3.2-i386.tar.gz"
            ]),
            None
        );
        assert_eq!(
            pick(&["blender-2.37a-linux-glibc2.2.5-i386.tar.bz2", "blender-2.37a-linux-glibc2.3.2-powerpc.tar.gz"]),
            None
        );
    }

    #[test]
    fn copies_and_checksums() {
        let mut s = Sources::at("https://official/release/", "https://builder/", None);
        s.add_release_mirror("https://one/blender/release");
        s.add_release_mirror("https://two/release/");
        let file = "https://one/blender/release/Blender5.3/blender-5.3.1-linux-x64.tar.xz";
        assert_eq!(
            s.release_copies(file),
            [
                file,
                "https://official/release/Blender5.3/blender-5.3.1-linux-x64.tar.xz",
                "https://two/release/Blender5.3/blender-5.3.1-linux-x64.tar.xz"
            ]
        );
        assert!(s.release_copies("https://elsewhere/x.tar.xz").is_empty());
        // A mirror's file is checked against the lists of the others, never its own.
        let listed = "https://official/release/Blender5.3/blender-5.3.1.sha256";
        assert_eq!(
            s.checksum_copies(listed, file),
            [listed.to_owned(), "https://two/release/Blender5.3/blender-5.3.1.sha256".to_owned()]
        );
        // blender.org's file is checked against blender.org's list first.
        let theirs = "https://official/release/Blender5.3/blender-5.3.1-linux-x64.tar.xz";
        assert_eq!(s.checksum_copies(listed, theirs).len(), 3);
        assert_eq!(s.checksum_copies(listed, theirs)[0], listed);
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
