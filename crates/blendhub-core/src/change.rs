//! Installing, updating and removing resources in an instance.
//!
//! Blender does the work, so that Python dependencies and preferences end up as it expects. Blendhub
//! checks the files afterwards and puts everything back when something went wrong.

use crate::{Error, InstalledBuild, Instance, Key, Library, Result, Version, instance::copy_folder, read_folder};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const SCRIPT: &str = include_str!("change.py");
const LIMIT: Duration = Duration::from_secs(15 * 60);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Change {
    /// Installs this version, whether newer or older than the one there.
    Install {
        key: Key,
        version: String,
    },
    Remove {
        key: Key,
    },
}

impl Change {
    pub fn key(&self) -> &Key {
        match self {
            Self::Install { key, .. } | Self::Remove { key } => key,
        }
    }
}

#[derive(Debug)]
pub struct Outcome {
    pub change: Change,
    /// When this is an error, the instance is as it was before.
    pub result: Result<()>,
    /// It was installed, but the add-on reported a problem when it was turned on.
    pub trouble: Option<String>,
}

#[derive(Debug, Serialize)]
struct Job<'a> {
    #[serde(rename = "do")]
    what: &'a str,
    repo: &'a str,
    /// What Blender shows when it has to set the repository up.
    title: String,
    id: &'a str,
    file: Option<PathBuf>,
    path: PathBuf,
    new: bool,
    addon: bool,
}

#[derive(Debug, Deserialize)]
struct Answer {
    error: Option<String>,
    enabled: Option<bool>,
}

struct Step {
    change: Change,
    /// Where it is, or will be.
    path: PathBuf,
    before: Option<String>,
    addon: bool,
}

impl Library {
    /// Makes all changes with a single start of Blender. Nothing may run in the instance meanwhile.
    pub fn apply(&self, instance: &Instance, build: &InstalledBuild, changes: &[Change]) -> Result<Vec<Outcome>> {
        if instance.is_in_use() {
            return Err(Error::InUse);
        }
        undo_unfinished(instance);
        let installed = self.installed(instance, build.version);
        let (mut steps, mut done) = (Vec::new(), Vec::new());
        for change in changes {
            let here = installed.iter().find(|i| i.key == *change.key());
            let before = here.map(|i| i.package.version.clone());
            let path = here.map_or_else(|| place(instance, build.version, change.key()), |i| i.path.clone());
            let mut addon = true;
            let ready = match change {
                _ if path.is_symlink() => Some(Err(Error::Linked)),
                Change::Remove { .. } if here.is_none() => Some(Ok(())),
                Change::Install { version, .. } if before.as_ref() == Some(version) => Some(Ok(())),
                Change::Remove { .. } => None,
                Change::Install { key, version } => {
                    match self.resource(key).and_then(|r| r.version(version).cloned()) {
                        None => Some(Err(Error::NotPackage(crate::tr("This version is not in the library").into()))),
                        Some(s) => {
                            addon = s.package.kind == crate::Kind::AddOn;
                            s.package.unfit(build.version).map(|why| Err(Error::NotPackage(why)))
                        }
                    }
                }
            };
            match ready {
                Some(result) => done.push(Outcome { change: change.clone(), result, trouble: None }),
                None => steps.push(Step { change: change.clone(), path, before, addon }),
            }
        }
        if !steps.is_empty() {
            let all: Vec<&Step> = steps.iter().collect();
            let mut results = self.attempt(instance, build, &all)?;
            if results.iter().any(|o| o.result.is_err()) && steps.len() > 1 {
                // Everything was put back. One by one, the others are not held up by the one that fails.
                results = Vec::new();
                for step in &steps {
                    results.extend(self.attempt(instance, build, &[step])?);
                }
            }
            done.extend(results);
        }
        let gone =
            |k: &Key| done.iter().any(|o| o.result.is_ok() && matches!(&o.change, Change::Remove { key } if key == k));
        if let Some(mut i) = self.instance(&instance.id)
            && i.pinned.iter().any(gone)
        {
            i.pinned.retain(|k| !gone(k));
            self.save_instance(&i)?;
        }
        Ok(done)
    }

    /// Runs Blender once. If any step failed, all of them are undone.
    fn attempt(&self, instance: &Instance, build: &InstalledBuild, steps: &[&Step]) -> Result<Vec<Outcome>> {
        let undo = instance.folder.join(".undo");
        let base = instance.settings_folder(build.version);
        let mut paths = vec![
            base.join("config/userpref.blend"),
            // Python packages and their list, shared by all extensions.
            base.join("extensions/.local"),
            base.join("extensions/.cache"),
        ];
        paths.extend(steps.iter().map(|s| s.path.clone()));
        remember(&undo, &paths)?;

        let answers = self.run(instance, build, steps);
        let outcomes: Vec<Outcome> = steps
            .iter()
            .enumerate()
            .map(|(n, step)| {
                let now = read_folder(&step.path).ok().map(|p| p.version);
                let worked = match &step.change {
                    Change::Install { version, .. } => now.as_ref() == Some(version),
                    Change::Remove { .. } => fs::symlink_metadata(&step.path).is_err(),
                };
                let answer = answers.as_ref().ok().and_then(|a| a.get(n));
                let message = answer.and_then(|a| a.error.as_deref()).map(summary);
                let result =
                    match (&answers, worked) {
                        (Ok(_), true) => Ok(()),
                        (Ok(_), false) => Err(Error::Change(message.clone().unwrap_or_else(|| {
                            crate::tr("Blender did not make the change and gave no reason").into()
                        }))),
                        (Err(e), _) => Err(Error::Change(e.to_string())),
                    };
                let off = answer.is_some_and(|a| a.enabled == Some(false) || a.error.is_some());
                let trouble = (result.is_ok() && off && matches!(step.change, Change::Install { .. }))
                    .then(|| message.unwrap_or_else(|| crate::tr("It did not start during the update").into()));
                Outcome { change: step.change.clone(), result, trouble }
            })
            .collect();
        if outcomes.iter().any(|o| o.result.is_err()) {
            undo_unfinished(instance);
        } else {
            let _ = fs::remove_dir_all(&undo);
        }
        Ok(outcomes)
    }

    fn run(&self, instance: &Instance, build: &InstalledBuild, steps: &[&Step]) -> Result<Vec<Answer>> {
        let work = instance.folder.join(".undo");
        let repositories = self.repositories();
        let title = |module: &str| {
            let r = repositories.iter().find(|r| r.module == module);
            r.map_or_else(|| module.to_owned(), |r| r.name.clone())
        };
        let jobs: Vec<Job> = steps
            .iter()
            .map(|s| {
                let key = s.change.key();
                let file = match &s.change {
                    Change::Install { version, .. } => Some(self.resource_file(key, version)),
                    Change::Remove { .. } => None,
                };
                Job {
                    what: if file.is_some() { "install" } else { "remove" },
                    repo: key.repo(),
                    title: title(key.repo()),
                    id: key.id(),
                    file: file.map(|f| f.canonicalize().unwrap_or(f)),
                    path: s.path.clone(),
                    new: s.before.is_none(),
                    addon: s.addon,
                }
            })
            .collect();
        let (script, list, answer) = (work.join("change.py"), work.join("jobs.json"), work.join("answer.json"));
        fs::write(&script, SCRIPT)?;
        fs::write(&list, serde_json::to_string(&jobs).map_err(|e| Error::Format(e.to_string()))?)?;
        // Kept for finding out why something failed.
        let log = File::create(instance.folder.join("last-change.log"))?;
        let mut command = Command::new(build.program());
        command.arg("--background");
        if build.version >= Version::new(4, 2, 0) {
            command.arg("--offline-mode");
        }
        command.arg("--python").arg(script).arg("--").arg(list).arg(&answer);
        instance.prepare(&mut command, build.version)?;
        command.current_dir(&work);
        let mut command = crate::for_host(command);
        command.stdin(Stdio::null()).stdout(log.try_clone()?).stderr(log);
        let mut child = command.spawn()?;
        let start = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if start.elapsed() > LIMIT {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Error::Change(crate::tr("Blender took too long").into()));
            }
            thread::sleep(Duration::from_millis(50));
        };
        let text = fs::read_to_string(answer)
            .map_err(|_| Error::Change(crate::trf("Blender stopped before it was done ({0})", &[&status])))?;
        serde_json::from_str(&text).map_err(|e| Error::Format(e.to_string()))
    }

    /// Leaves changes for later. A newer change to the same resource replaces the older one.
    pub fn queue(&self, id: &str, changes: &[Change]) -> Result<()> {
        let Some(mut i) = self.instance(id) else { return Ok(()) };
        for c in changes {
            i.waiting.retain(|w| w.key() != c.key());
            i.waiting.push(c.clone());
        }
        self.save_instance(&i)
    }

    /// Takes these changes off the list again.
    pub fn unqueue(&self, id: &str, changes: &[Change]) -> Result<()> {
        let Some(mut i) = self.instance(id) else { return Ok(()) };
        i.waiting.retain(|w| !changes.contains(w));
        self.save_instance(&i)
    }

    /// Pins or unpins a resource in an instance.
    pub fn pin(&self, id: &str, key: &Key, pinned: bool) -> Result<()> {
        let Some(mut i) = self.instance(id) else { return Ok(()) };
        if pinned {
            i.pinned.insert(key.clone())
        } else {
            i.pinned.remove(key)
        };
        self.save_instance(&i)
    }
}

fn place(instance: &Instance, version: Version, key: &Key) -> PathBuf {
    let base = instance.settings_folder(version);
    if key.is_legacy() {
        base.join("scripts/addons").join(key.id())
    } else {
        base.join("extensions").join(key.repo()).join(key.id())
    }
}

/// The line of a Python error that says what happened.
fn summary(error: &str) -> String {
    let line = error
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty() && !l.starts_with([' ', '\t']) && !l.starts_with("Location:"));
    let line = line.unwrap_or(error).trim().trim_start_matches("Error: ").trim_start_matches("Python: ");
    line.chars().take(200).collect()
}

/// Copies `paths`, and then notes that the copy is complete.
fn remember(undo: &Path, paths: &[PathBuf]) -> Result<()> {
    let _ = fs::remove_dir_all(undo);
    fs::create_dir_all(undo)?;
    let mut list = Vec::new();
    for (n, path) in paths.iter().enumerate() {
        let copy = undo.join(n.to_string());
        let exists = path.exists();
        if path.is_dir() {
            link_folder(path, &copy)?;
        } else if exists {
            fs::copy(path, &copy)?;
        }
        list.push((path, exists));
    }
    fs::write(undo.join("undo.tmp"), serde_json::to_string(&list).map_err(|e| Error::Format(e.to_string()))?)?;
    Ok(fs::rename(undo.join("undo.tmp"), undo.join("undo.json"))?)
}

/// Like a copy, but without needing space: Blender replaces these files instead of writing into them.
fn link_folder(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let (kind, target) = (entry.file_type()?, to.join(entry.file_name()));
        if kind.is_dir() {
            link_folder(&entry.path(), &target)?;
        } else if kind.is_symlink() {
            std::os::unix::fs::symlink(fs::read_link(entry.path())?, target)?;
        } else if kind.is_file() && fs::hard_link(entry.path(), &target).is_err() {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// Puts everything back if a change was started but not finished, also after a crash.
pub(crate) fn undo_unfinished(instance: &Instance) {
    let undo = instance.folder.join(".undo");
    let list = fs::read_to_string(undo.join("undo.json")).ok();
    let list: Vec<(PathBuf, bool)> = list.and_then(|l| serde_json::from_str(&l).ok()).unwrap_or_default();
    for (n, (path, existed)) in list.into_iter().enumerate() {
        let copy = undo.join(n.to_string());
        if existed && !copy.exists() {
            continue; // Put back by an earlier try that was interrupted.
        }
        let _ = if path.is_dir() && !path.is_symlink() { fs::remove_dir_all(&path) } else { fs::remove_file(&path) };
        if existed {
            let _ = path.parent().map(fs::create_dir_all);
            // Shared settings can be on another disk, where renaming does not work.
            if fs::rename(&copy, &path).is_err() {
                let _ = if copy.is_dir() {
                    copy_folder(&copy, &path)
                } else {
                    fs::copy(&copy, &path).map(drop).map_err(Into::into)
                };
            }
        }
    }
    let _ = fs::remove_dir_all(&undo);
}

#[cfg(test)]
mod tests {
    use super::summary;

    #[test]
    fn error_lines() {
        let e = "Error: Python: Traceback (most recent call last):\n  File \"x\", line 1\nIndexError: list index out of range\nLocation: /x.py:1";
        assert_eq!(summary(e), "IndexError: list index out of range");
        assert_eq!(summary("Error: needs a window"), "needs a window");
    }
}
