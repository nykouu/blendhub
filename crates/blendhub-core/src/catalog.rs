//! The lists of extensions in repositories, such as extensions.blender.org.

use crate::{Cancel, Error, Repository, Result, Sources, Version, fetch, package};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

/// An extension that can be downloaded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listing {
    /// Blender's name for the repository it is in.
    #[serde(default)]
    pub repo: String,
    pub package: package::Package,
    pub url: String,
    pub size: u64,
    /// SHA-256 as hexadecimal text.
    pub hash: String,
    /// Why Blender's repository warns about it.
    pub blocked: Option<String>,
}

impl Sources {
    /// Everything on blender.org that works with `blender`.
    pub fn extensions(&self, blender: Option<Version>) -> Result<Vec<Listing>> {
        self.catalog(&Repository::official(self), None, blender)
    }

    /// Everything in a repository that works with `blender`, or the newest of everything. The server chooses
    /// the version that suits, so each Blender version has its own list.
    pub fn catalog(&self, repo: &Repository, token: Option<&str>, blender: Option<Version>) -> Result<Vec<Listing>> {
        let url = match blender {
            // The same question that Blender asks.
            Some(v) => with_query(&repo.url, &[("platform", package::platform()), ("blender_version", &v.to_string())]),
            None => repo.url.clone(),
        };
        let text = fetch::text_with(&self.agent, &url, token)?;
        let list = parse(&text, repo)?;
        if let Some(file) = self.cache_file(repo, blender) {
            // Only saves time at the next start.
            let _ = file.parent().map(fs::create_dir_all);
            let _ = fs::write(&file, &text);
        }
        Ok(list)
    }

    /// The last list that was received, and its age.
    pub fn saved_catalog(&self, repo: &Repository, blender: Option<Version>) -> Option<(Vec<Listing>, Duration)> {
        let file = self.cache_file(repo, blender)?;
        let age = file.metadata().ok()?.modified().ok()?.elapsed().unwrap_or_default();
        Some((parse(&fs::read_to_string(file).ok()?, repo).ok()?, age))
    }

    pub fn saved_extensions(&self, blender: Option<Version>) -> Option<(Vec<Listing>, Duration)> {
        self.saved_catalog(&Repository::official(self), blender)
    }

    fn cache_file(&self, repo: &Repository, blender: Option<Version>) -> Option<PathBuf> {
        let name = blender.map_or("all".into(), |v| v.to_string());
        let file = if repo.module == crate::Key::OFFICIAL {
            format!("extensions-{name}.json")
        } else {
            format!("repository-{}-{name}.json", repo.module)
        };
        Some(self.cache.as_ref()?.join(file))
    }

    /// Downloads to `file` and checks it. The token only goes to the repository's own site.
    pub(crate) fn extension_file(
        &self,
        repo: &Repository,
        token: Option<&str>,
        l: &Listing,
        file: &Path,
        cancel: &Cancel,
        progress: &dyn Fn(u64, Option<u64>),
    ) -> Result<()> {
        let token = token.filter(|_| same_site(&l.url, &repo.url));
        fetch::file(&self.agent, token, &l.url, file, cancel, progress)?;
        if fetch::sha256(file)? != l.hash {
            let _ = fs::remove_file(file);
            return Err(Error::Checksum);
        }
        Ok(())
    }
}

/// Adds query values, replacing any with the same name.
fn with_query(url: &str, values: &[(&str, &str)]) -> String {
    let (base, query) = url.split_once('?').unwrap_or((url, ""));
    let mut parts: Vec<String> = query
        .split('&')
        .filter(|p| !p.is_empty() && !values.iter().any(|(k, _)| p.split('=').next() == Some(k)))
        .map(str::to_owned)
        .collect();
    parts.extend(values.iter().map(|(k, v)| format!("{k}={}", v.replace('+', "%2B"))));
    format!("{base}?{}", parts.join("&"))
}

/// The host of an address, in lower case.
/// The host of an address, in lower case.
pub fn host(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?;
    Some(host.to_lowercase())
}

/// The same host, or two hosts of one site such as `cdn.example.com` and `example.com`.
fn same_site(a: &str, b: &str) -> bool {
    let site = |h: String| {
        // Addresses by number are only the same when they are equal, port included.
        if h.parse::<std::net::SocketAddr>().is_ok() || h.parse::<std::net::IpAddr>().is_ok() || h.starts_with('[') {
            return h;
        }
        let h = h.split(':').next().unwrap_or_default().to_owned();
        let labels: Vec<&str> = h.split('.').collect();
        if labels.len() > 2 { labels[labels.len() - 2..].join(".") } else { h }
    };
    match (host(a), host(b)) {
        (Some(a), Some(b)) => a == b || site(a) == site(b),
        _ => false,
    }
}

/// Where `./name.zip` in a list leads, as Blender resolves it.
fn resolve(archive: &str, list_url: &str) -> String {
    let Some(rest) = archive.strip_prefix("./") else { return archive.to_owned() };
    let base = list_url.split(['?', '#']).next().unwrap_or_default();
    let base =
        if base.ends_with("/index.json") { base.rsplit_once('/').unwrap().0 } else { base.trim_end_matches('/') };
    format!("{base}/{rest}")
}

fn parse(text: &str, repo: &Repository) -> Result<Vec<Listing>> {
    let root: serde_json::Value = serde_json::from_str(text).map_err(|e| Error::Format(e.to_string()))?;
    let data = root.get("data").and_then(|d| d.as_array()).ok_or_else(|| Error::Format("no data".into()))?;
    let blocked: Vec<(&str, String)> = root
        .get("blocklist")
        .and_then(|b| b.as_array())
        .into_iter()
        .flatten()
        .filter_map(|b| match b {
            serde_json::Value::String(id) => Some((id.as_str(), String::new())),
            b => Some((b.get("id")?.as_str()?, b.get("reason").and_then(|r| r.as_str()).unwrap_or_default().into())),
        })
        .collect();
    // One damaged or unknown entry does not hide the others.
    let mut list: Vec<Listing> = data
        .iter()
        .filter_map(|e| {
            let package = package::from_fields(e).ok()?;
            let url = resolve(e.get("archive_url")?.as_str()?, &repo.url);
            let hash = e.get("archive_hash")?.as_str()?.strip_prefix("sha256:")?.to_lowercase();
            // Plain http only for repositories that use it themselves, such as one on this computer.
            let safe = url.starts_with("https://") || repo.url.starts_with("http://") && same_site(&url, &repo.url);
            if !safe || hash.len() != 64 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            let blocked = blocked.iter().find(|(id, _)| *id == package.id).map(|(_, why)| why.clone());
            let size = e.get("archive_size").and_then(|s| s.as_u64()).unwrap_or(0);
            let here = package.platforms.is_empty() || package.platforms.iter().any(|p| p == package::platform());
            here.then_some(Listing { repo: repo.module.clone(), package, url, size, hash, blocked })
        })
        .collect();
    list.sort_by(|a, b| {
        let name = |l: &Listing| (l.package.name.to_lowercase(), l.package.id.clone());
        name(a).cmp(&name(b)).then_with(|| package::compare_versions(&b.package.version, &a.package.version))
    });
    list.dedup_by(|b, a| a.package.id == b.package.id);
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listing() {
        let hash = "a".repeat(64);
        let entry = |id: &str, v: &str, url: &str, more: &str| {
            format!(
                r#"{{"id":"{id}","name":"{id}","version":"{v}","type":"add-on","tagline":"t","archive_url":"{url}","archive_hash":"sha256:{hash}","archive_size":9,"blender_version_min":"4.2.0"{more}}}"#
            )
        };
        let text = format!(
            r#"{{"version":"v1","blocklist":[{{"id":"bad","reason":"Steals"}},"old"],"data":[{}]}}"#,
            [
                entry("zed", "1.0.0", "https://x/z.zip", r#","permissions":{"files":"Saves"}"#),
                entry("bad", "1.0.0", "https://x/b.zip", ""),
                entry("two", "1.2.0", "https://x/1.zip", r#","platforms":["linux-x64","linux-arm64"]"#),
                entry("two", "1.10.0", "https://x/2.zip", ""),
                entry("win", "1.0.0", "https://x/w.zip", r#","platforms":["windows-x64"]"#),
                entry("plain", "1.0.0", "http://x/p.zip", ""),
                entry("../up", "1.0.0", "https://x/p.zip", ""),
                r#"{"id":"odd"}"#.into(),
            ]
            .join(",")
        );
        let repo = Repository { url: "https://x/api/".into(), ..Repository::default() };
        let list = parse(&text, &repo).unwrap();
        let ids: Vec<_> = list.iter().map(|l| (l.package.id.as_str(), l.package.version.as_str())).collect();
        assert_eq!(ids, [("bad", "1.0.0"), ("two", "1.10.0"), ("zed", "1.0.0")]);
        assert_eq!(list[0].blocked.as_deref(), Some("Steals"));
        assert_eq!(list[2].package.permissions, [("files".into(), "Saves".into())]);
        assert!(parse("<html>", &repo).is_err());
    }

    #[test]
    fn addresses() {
        let q = with_query("https://s.example/r/?key=1&blender_version=4.2.0", &[("blender_version", "5.3.1")]);
        assert_eq!(q, "https://s.example/r/?key=1&blender_version=5.3.1");
        assert_eq!(resolve("./a.zip", "https://s.example/r/index.json?x=1"), "https://s.example/r/a.zip");
        assert_eq!(resolve("./a.zip", "https://s.example/r/"), "https://s.example/r/a.zip");
        assert_eq!(resolve("https://o/a.zip", "https://s.example/r/"), "https://o/a.zip");
        assert!(same_site("https://cdn.shop.example/a", "https://shop.example/r"));
        assert!(same_site("https://me@shop.example:443/a", "https://shop.example/r"));
        assert!(!same_site("https://evil.example/shop.example", "https://shop.example/r"));
    }
}
