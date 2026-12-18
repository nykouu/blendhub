//! Builds of Blender forks, from their GitHub releases.

use crate::{Channel, Checksum, Error, Fork, RemoteBuild, Result, Sources, Version, fetch};
use serde::Deserialize;
use std::{collections::BTreeMap, env};

/// How many series of a fork are offered, newest first.
const SERIES: usize = 4;

#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<ApiAsset>,
}

#[derive(Deserialize)]
struct ApiAsset {
    name: String,
    size: Option<u64>,
    browser_download_url: String,
    digest: Option<String>,
}

/// Unix time of the day in "2026-12-13T10:00:00Z", which is precise enough for ordering.
fn iso_date(s: &str) -> Option<i64> {
    let mut p = s.get(..10)?.split('-').map(|n| n.parse::<i64>().ok());
    let (year, month, day) = (p.next()??, p.next()??, p.next()??);
    let y = if month <= 2 { year - 1 } else { year };
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let time = s.get(11..19).and_then(|t| {
        let mut t = t.split(':').map(|n| n.parse::<i64>().ok());
        Some(t.next()?? * 3600 + t.next()?? * 60 + t.next()??)
    });
    Some((y * 365 + y / 4 - y / 100 + y / 400 + of_year - 719_468) * 86_400 + time.unwrap_or(0))
}

/// A Linux archive for this computer.
fn linux_file(assets: &[ApiAsset]) -> Option<&ApiAsset> {
    let arm = env::consts::ARCH == "aarch64";
    assets.iter().find(|a| {
        let n = a.name.to_lowercase();
        let archive = n.ends_with(".tar.xz") || n.ends_with(".tar.gz");
        let other = if arm {
            !(n.contains("arm64") || n.contains("aarch64"))
        } else {
            n.contains("arm64") || n.contains("aarch64")
        };
        archive && n.contains("linux") && !other
    })
}

/// "0.54" from "upbge-0.54-alpha-linux-x86_64-2026-12-13.tar.gz".
fn number_in(name: &str) -> Option<String> {
    name.split(['-', '_']).find(|w| w.parse::<Version>().is_ok()).map(str::to_owned)
}

fn parse(text: &str, fork: Fork) -> Result<Vec<RemoteBuild>> {
    let list: Vec<ApiRelease> = serde_json::from_str(text).map_err(|e| Error::Format(e.to_string()))?;
    let mut stable: BTreeMap<(u32, u32), RemoteBuild> = BTreeMap::new();
    let mut weekly: Option<RemoteBuild> = None;
    for r in list.iter().filter(|r| !r.draft) {
        let Some(file) = linux_file(&r.assets) else { continue };
        let checksum = file
            .digest
            .as_deref()
            .and_then(|d| d.strip_prefix("sha256:"))
            .map_or(Checksum::Unknown, |d| Checksum::Sha256(d.to_lowercase()));
        let date = r.published_at.as_deref().and_then(iso_date);
        let weekly_build = r.prerelease || r.tag_name.starts_with("weekly");
        let label = if weekly_build {
            number_in(&file.name).unwrap_or_default()
        } else {
            r.tag_name.trim_start_matches(['v', 'V']).to_owned()
        };
        let Ok(version) = label.parse::<Version>() else { continue };
        let build = RemoteBuild {
            channel: if weekly_build { Channel::Daily } else { Channel::Stable },
            version,
            cycle: if weekly_build { "alpha".into() } else { String::new() },
            branch: if weekly_build { "weekly".into() } else { String::new() },
            hash: None,
            url: file.browser_download_url.clone(),
            checksum,
            size: file.size,
            date,
            fork,
            label,
        };
        if weekly_build {
            // Only UPBGE publishes them; the newest is enough.
            if fork == Fork::Upbge && weekly.as_ref().is_none_or(|w| w.date < build.date) {
                weekly = Some(build);
            }
            continue;
        }
        let series = (version.major, version.minor);
        if stable.get(&series).is_none_or(|b| b.version < version) {
            stable.insert(series, build);
        }
    }
    let mut builds: Vec<RemoteBuild> = stable.into_values().rev().take(SERIES).collect();
    builds.extend(weekly);
    Ok(builds)
}

impl Sources {
    /// A fork's newest releases, newest first, and its newest weekly build, if it has them.
    pub fn forks(&self, fork: Fork) -> Result<Vec<RemoteBuild>> {
        let Some(project) = fork.project() else { return Ok(Vec::new()) };
        let text = fetch::text(&self.agent, &format!("{}repos/{project}/releases?per_page=100", self.github))?;
        parse(&text, fork)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, pre: bool, date: &str, assets: &[(&str, Option<&str>)]) -> String {
        let assets: Vec<String> = assets
            .iter()
            .map(|(n, d)| {
                let d = d.map(|d| format!(r#","digest":"sha256:{d}""#)).unwrap_or_default();
                format!(r#"{{"name":"{n}","size":10,"browser_download_url":"https://x/{n}"{d}}}"#)
            })
            .collect();
        format!(
            r#"{{"tag_name":"{tag}","draft":false,"prerelease":{pre},"published_at":"{date}T10:00:00Z","assets":[{}]}}"#,
            assets.join(",")
        )
    }

    #[test]
    fn releases_and_weekly_builds() {
        let list = [
            release(
                "weekly-build-114",
                true,
                "2026-12-13",
                &[("upbge-0.54-alpha-linux-x86_64-2026-12-13.tar.gz", Some("AB"))],
            ),
            release(
                "weekly-build-113",
                true,
                "2026-12-10",
                &[("upbge-0.53-alpha-linux-x86_64-2026-12-10.tar.gz", None)],
            ),
            release(
                "v0.50",
                false,
                "2026-01-04",
                &[
                    ("upbge-0.50-macos-arm64.dmg", None),
                    ("upbge-0.50-linux-x64.tar.xz", Some("cd")),
                    ("upbge-0.50-windows-x64.7z", None),
                ],
            ),
            release("v0.44.1", false, "2025-05-01", &[("upbge-0.44.1-linux-x64.tar.xz", None)]),
            release("v0.44", false, "2025-03-01", &[("upbge-0.44-linux-x64.tar.xz", None)]),
            release("v0.36", false, "2024-03-01", &[("notes.txt", None)]),
        ];
        let b = parse(&format!("[{}]", list.join(",")), Fork::Upbge).unwrap();
        let names: Vec<_> = b.iter().map(|b| (b.id(), b.title())).collect();
        assert_eq!(
            names,
            [
                ("upbge-0.50.0".into(), "UPBGE 0.50".into()),
                ("upbge-0.44.1".into(), "UPBGE 0.44.1".into()),
                ("upbge-weekly".into(), "UPBGE Weekly".into())
            ]
        );
        assert_eq!(b[0].checksum, Checksum::Sha256("cd".into()));
        assert_eq!(b[1].checksum, Checksum::Unknown);
        assert_eq!((b[2].label.as_str(), b[2].checksum.clone()), ("0.54", Checksum::Sha256("ab".into())));
        assert!(b[2].date > b[0].date);
        assert_eq!(iso_date("2026-01-04T10:00:00Z"), Some(1_767_520_800));

        let list = [release("v5.3.0", false, "2026-11-25", &[("Bforartists-5.3.0-Linux.tar.xz", Some("ef"))])];
        let b = parse(&format!("[{}]", list.join(",")), Fork::Bforartists).unwrap();
        assert_eq!(
            (b[0].id(), b[0].title(), b[0].file_name()),
            ("bforartists-5.3.0".into(), "Bforartists 5.3.0".into(), "Bforartists-5.3.0-Linux.tar.xz")
        );
    }
}
