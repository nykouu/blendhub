//! The folder that holds installed builds.
//!
//! ```text
//! Blender/
//! ├─ Builds/5.3.1/          an unpacked Blender, changed only by Blender's own Python caches
//! ├─ Builds/5.3.1.json      what Blendhub knows about it
//! └─ .downloads/            unfinished downloads, kept so that they can continue
//! ```

use crate::{Channel, Error, Fork, Result, Version, build, change};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime},
};

pub(crate) const UNPACKING: &str = ".unpacking-";
pub(crate) const OLD: &str = ".old-";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledBuild {
    pub id: String,
    pub channel: Channel,
    pub version: Version,
    #[serde(default)]
    pub cycle: String,
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub hash: Option<String>,
    /// Unix time of the build itself.
    #[serde(default)]
    pub date: Option<i64>,
    /// Whether the download was compared with a published checksum.
    #[serde(default)]
    pub verified: bool,
    /// Set for a Blender outside the library that was added by hand.
    #[serde(default)]
    pub external: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "is_blender")]
    pub fork: Fork,
    /// A fork's own version, such as "0.50". `version` is the Blender version it is made from.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// The folder with the program. Filled in when the library is read.
    #[serde(skip)]
    pub folder: PathBuf,
}

impl InstalledBuild {
    pub fn title(&self) -> String {
        if self.fork != Fork::Blender {
            return build::fork_title(self.fork, &self.label, self.channel);
        }
        build::title(self.version, self.channel, &self.cycle)
    }

    /// "Blender 5.3.1" or "UPBGE 0.50", for messages.
    pub fn full_name(&self) -> String {
        match self.fork {
            Fork::Blender => format!("Blender {}", self.version),
            _ => self.title(),
        }
    }

    /// The big number on cards: "5.3", or "0.50" for UPBGE 0.50.
    pub fn number(&self) -> String {
        match self.fork {
            Fork::Blender => self.version.series(),
            _ => self.label.split('.').take(2).collect::<Vec<_>>().join("."),
        }
    }

    /// The word above the number: "LTS", or "UPBGE".
    pub fn badge(&self) -> String {
        match (self.fork, self.channel) {
            (Fork::Blender, c) => c.name().into(),
            (f, Channel::Daily) => format!("{} Weekly", f.name()),
            (f, _) => f.name().into(),
        }
    }

    pub fn program(&self) -> PathBuf {
        self.folder.join(self.fork.program())
    }

    pub fn is_missing(&self) -> bool {
        !is_program(&self.program())
    }
}

#[derive(Debug, Clone)]
pub struct Library {
    root: PathBuf,
}

impl Library {
    /// Nothing is created until something is stored.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn builds(&self) -> PathBuf {
        self.root.join("Builds")
    }

    pub(crate) fn downloads(&self) -> PathBuf {
        self.root.join(".downloads")
    }

    /// Installed builds, newest first.
    pub fn list(&self) -> Vec<InstalledBuild> {
        let Ok(entries) = fs::read_dir(self.builds()) else { return Vec::new() };
        let mut builds: Vec<InstalledBuild> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
            .filter_map(|p| {
                let mut b: InstalledBuild = serde_json::from_str(&fs::read_to_string(&p).ok()?).ok()?;
                // The file name decides, so an edited or copied file cannot point elsewhere.
                b.id = p.file_stem()?.to_str()?.to_owned();
                b.folder = b.external.clone().unwrap_or_else(|| self.builds().join(&b.id));
                Some(b)
            })
            .collect();
        builds.sort_by(|a, b| (b.version, &a.id).cmp(&(a.version, &b.id)));
        builds
    }

    pub(crate) fn save(&self, build: &InstalledBuild) -> Result<()> {
        fs::create_dir_all(self.builds())?;
        let text = serde_json::to_string_pretty(build).map_err(|e| Error::Format(e.to_string()))?;
        // Written beside and renamed, so a crash never leaves half a file.
        let temporary = self.builds().join(format!(".{}.tmp", build.id));
        fs::write(&temporary, text)?;
        fs::rename(temporary, self.builds().join(format!("{}.json", build.id)))?;
        Ok(())
    }

    /// Removes a build from the list. Its folder is left alone.
    pub fn forget(&self, build: &InstalledBuild) -> Result<()> {
        Ok(fs::remove_file(self.builds().join(format!("{}.json", build.id)))?)
    }

    /// Adds a Blender that is already on the computer. It stays where it is.
    pub fn add_existing(&self, folder: &Path) -> Result<InstalledBuild> {
        let folder = folder.canonicalize()?;
        if let Some(known) = self.list().into_iter().find(|b| b.folder.canonicalize().is_ok_and(|f| f == folder)) {
            return Ok(known);
        }
        let Some(name) = build::PROGRAMS.into_iter().find(|p| is_program(&folder.join(p))) else {
            return Err(Error::NotBlender(folder.display().to_string()));
        };
        let about = version_text(&folder.join(name))?;
        let (version, cycle, hash) =
            parse_version_text(&about).ok_or_else(|| Error::NotBlender(about.chars().take(200).collect()))?;
        let fork = fork_in(&folder);
        let (version, label) = match fork {
            Fork::Blender => (version, String::new()),
            // The fork's own number; the Blender one is in the name of its data folder.
            _ => (data_version(&folder).unwrap_or(version), version.to_string()),
        };
        let label = if fork == Fork::Upbge { upbge_label(&folder).unwrap_or(label) } else { label };
        let taken: Vec<_> = self.list().into_iter().map(|b| b.id).collect();
        let id = (1..)
            .map(|n| if n == 1 { format!("{version}-local") } else { format!("{version}-local-{n}") })
            .find(|id| !taken.contains(id))
            .unwrap();
        let build = InstalledBuild {
            id,
            channel: match () {
                _ if !cycle.is_empty() => Channel::Daily,
                _ if version.is_lts() => Channel::Lts,
                _ => Channel::Stable,
            },
            version,
            cycle,
            branch: String::new(),
            hash,
            date: None,
            verified: false,
            external: Some(folder.clone()),
            fork,
            label,
            folder,
        };
        self.save(&build)?;
        Ok(build)
    }

    /// Tidies up after a crash or power loss. Call once at startup, before anything is installed.
    pub fn recover(&self) {
        for entry in fs::read_dir(self.root().join("Instances")).into_iter().flatten().flatten() {
            if entry.file_name().to_str().is_some_and(|n| n.starts_with(".new-")) {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
        for instance in self.list_instances().iter().filter(|i| !i.is_in_use()) {
            change::undo_unfinished(instance);
        }
        let Ok(entries) = fs::read_dir(self.builds()) else { return };
        for path in entries.flatten().map(|e| e.path()) {
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
            if name.starts_with(UNPACKING) {
                let _ = fs::remove_dir_all(&path);
            } else if let Some(id) = name.strip_prefix(OLD) {
                // An update stopped halfway: bring the old build back unless the new one arrived.
                let place = self.builds().join(id);
                let _ = if place.exists() { fs::remove_dir_all(&path) } else { fs::rename(&path, place) };
            }
        }
    }
}

fn is_blender(f: &Fork) -> bool {
    *f == Fork::Blender
}

/// Which program an unpacked build is.
pub(crate) fn fork_in(folder: &Path) -> Fork {
    if is_program(&folder.join("bforartists")) {
        Fork::Bforartists
    } else if is_program(&folder.join("blenderplayer")) {
        Fork::Upbge
    } else {
        Fork::Blender
    }
}

/// The Blender version a build is made from, from its data folder such as `5.4`.
pub(crate) fn data_version(folder: &Path) -> Option<Version> {
    fs::read_dir(folder)
        .ok()?
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().to_str()?.parse::<Version>().ok())
        .max()
}

/// "0.50" from a folder named like `upbge-0.50-linux-x64`. Its own files name an older version.
fn upbge_label(folder: &Path) -> Option<String> {
    let name = folder.file_name()?.to_str()?;
    name.split(['-', '_']).find(|w| w.contains('.') && w.parse::<Version>().is_ok()).map(str::to_owned)
}

pub(crate) fn is_program(path: &Path) -> bool {
    path.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// Whether any program from this folder is running.
pub fn is_running(folder: &Path) -> bool {
    let Ok(folder) = folder.canonicalize() else { return false };
    let Ok(processes) = fs::read_dir("/proc") else { return false };
    processes.flatten().filter_map(|p| crate::host::program_of(&p.path())).any(|exe| exe.starts_with(&folder))
}

fn version_text(program: &Path) -> Result<String> {
    let mut command = Command::new(program);
    command.arg("--version");
    let mut child =
        crate::for_host(command).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let start = Instant::now();
    while child.try_wait()?.is_none() {
        if start.elapsed() > Duration::from_secs(20) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Error::NotBlender("no answer to --version".into()));
        }
        thread::sleep(Duration::from_millis(30));
    }
    let out = child.wait_with_output()?;
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Reads "Blender 5.4.0 Alpha" and the "build hash" line.
fn parse_version_text(text: &str) -> Option<(Version, String, Option<String>)> {
    let line =
        text.lines().find_map(|l| l.trim().strip_prefix("Blender ").or(l.trim().strip_prefix("Bforartists ")))?;
    let mut words = line.split_whitespace();
    let version = words.next()?.parse().ok()?;
    let cycle = words.next().filter(|w| *w != "LTS" && w.chars().all(char::is_alphabetic)).unwrap_or_default();
    let hash = text.lines().find_map(|l| l.trim().strip_prefix("build hash:")).map(|h| h.trim().to_owned());
    Some((version, cycle.to_lowercase(), hash))
}

pub(crate) fn now() -> i64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_texts() {
        let t = "Blender 5.3.1\n\tbuild date: 2026-12-08\n\tbuild hash: 6dba84d904e6\n";
        assert_eq!(parse_version_text(t), Some((Version::new(5, 3, 1), String::new(), Some("6dba84d904e6".into()))));
        assert_eq!(parse_version_text("Blender 5.2.6 LTS").unwrap().1, "");
        assert_eq!(parse_version_text("noise\nBlender 5.4.0 Alpha\n").unwrap().1, "alpha");
        assert_eq!(parse_version_text("GIMP 3.0"), None);
    }
}
