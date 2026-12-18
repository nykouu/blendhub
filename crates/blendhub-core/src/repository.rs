//! Repositories besides blender.org, such as Superhive or a creator's own.
//!
//! Only the address is kept here. Tokens belong in the system keyring, which the app takes care of.

use crate::{Error, InstalledBuild, Instance, Key, Library, Result, Sources, Version, package};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const SCRIPT: &str = include_str!("repositories.py");

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repository {
    /// Blender's name for it, which is also the folder its add-ons go to.
    pub module: String,
    pub name: String,
    /// The address of its list, as Blender takes it.
    pub url: String,
    /// Whether it needs a token.
    pub token: bool,
}

impl Repository {
    pub fn official(sources: &Sources) -> Self {
        Self {
            module: Key::OFFICIAL.into(),
            name: "Blender.org".into(),
            url: format!("{}api/v1/extensions/", sources.extensions),
            token: false,
        }
    }

    pub fn is_official(&self) -> bool {
        self.module == Key::OFFICIAL
    }

    /// Whether two addresses lead to the same list. The query can hold a token or a Blender version.
    pub fn same_url(a: &str, b: &str) -> bool {
        let plain = |u: &str| u.split(['?', '#']).next().unwrap_or_default().trim_end_matches('/').to_lowercase();
        plain(a) == plain(b)
    }

    /// A name for Blender, made from what people call it.
    pub fn module_for(name: &str, taken: &[String]) -> String {
        let mut base: String = name
            .to_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect::<String>()
            .split('_')
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join("_");
        if base.is_empty() || base.starts_with(|c: char| c.is_ascii_digit()) {
            base = format!("repo_{base}");
        }
        base.truncate(60);
        let reserved = [Key::OFFICIAL, Key::LOCAL, Key::LEGACY, "system", "user"];
        let free = |m: &str| !reserved.contains(&m) && !taken.iter().any(|t| t == m);
        let found = (1..).map(|n| if n == 1 { base.clone() } else { format!("{base}_{n}") }).find(|m| free(m));
        found.unwrap_or(base)
    }
}

/// A repository as an instance's Blender has it set up.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct BlenderRepository {
    pub module: String,
    pub name: String,
    pub url: String,
    pub token: bool,
}

impl Library {
    fn repositories_file(&self) -> std::path::PathBuf {
        self.resources_folder().join("repositories.json")
    }

    /// Connected repositories, without blender.org.
    pub fn repositories(&self) -> Vec<Repository> {
        let text = fs::read_to_string(self.repositories_file()).unwrap_or_default();
        let list: Vec<Repository> = serde_json::from_str(&text).unwrap_or_default();
        list.into_iter().filter(|r| package::valid_id(&r.module, false) && !r.is_official()).collect()
    }

    pub fn save_repositories(&self, list: &[Repository]) -> Result<()> {
        fs::create_dir_all(self.resources_folder())?;
        let text = serde_json::to_string_pretty(list).map_err(|e| Error::Format(e.to_string()))?;
        let file = self.repositories_file();
        fs::write(file.with_extension("tmp"), text)?;
        Ok(fs::rename(file.with_extension("tmp"), file)?)
    }

    /// Asks an instance's Blender which repositories it knows. Changes nothing, so it may also run while
    /// that Blender is open.
    pub fn blender_repositories(&self, instance: &Instance, build: &InstalledBuild) -> Result<Vec<BlenderRepository>> {
        if build.version < Version::new(4, 2, 0) {
            return Ok(Vec::new());
        }
        // Inside the library, which Blender can also reach when Blendhub runs in a sandbox.
        fs::create_dir_all(self.root())?;
        let work = tempfile::Builder::new().prefix(".ask-").tempdir_in(self.root())?;
        let (script, answer) = (work.path().join("repositories.py"), work.path().join("answer.json"));
        fs::write(&script, SCRIPT)?;
        let mut command = Command::new(build.program());
        command.args(["--background", "--offline-mode", "--python"]).arg(&script).arg("--").arg(&answer);
        instance.prepare(&mut command, build.version)?;
        command.current_dir(work.path());
        let mut child =
            crate::for_host(command).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
        let start = Instant::now();
        while child.try_wait()?.is_none() {
            if start.elapsed() > Duration::from_secs(120) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Error::Change(crate::tr("Blender took too long").into()));
            }
            thread::sleep(Duration::from_millis(50));
        }
        let text = fs::read_to_string(answer).map_err(|_| Error::Change(crate::tr("Blender gave no answer").into()))?;
        serde_json::from_str(&text).map_err(|e| Error::Format(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::Repository;

    #[test]
    fn names_for_blender() {
        let taken = vec!["superhive".to_owned()];
        assert_eq!(Repository::module_for("Superhive", &[]), "superhive");
        assert_eq!(Repository::module_for("Superhive", &taken), "superhive_2");
        assert_eq!(Repository::module_for("  Jo's Tools! ", &[]), "jo_s_tools");
        assert_eq!(Repository::module_for("3D Shop", &[]), "repo_3d_shop");
        assert_eq!(Repository::module_for("Blender.org", &[]), "blender_org_2");
        assert!(Repository::same_url("https://a.example/r/?t=1", "https://A.example/r"));
    }
}
