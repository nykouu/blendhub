//! The app's own settings.

use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Ask which instance to use each time a file is opened.
    pub ask: bool,
    /// Files that always open with the same instance.
    pub choices: BTreeMap<PathBuf, String>,
    /// The default app for `.blend` files before Blendhub.
    pub previous_app: Option<String>,
    /// Add new versions of resources in the library when they arrive in the Downloads folder.
    pub watch_downloads: bool,
    /// Quit once Blender is open.
    pub close_after_launch: bool,
    /// The Welcome screen was seen.
    pub welcomed: bool,
    #[serde(skip)]
    path: PathBuf,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            ask: true,
            choices: BTreeMap::new(),
            previous_app: None,
            watch_downloads: false,
            close_after_launch: false,
            welcomed: false,
            path: PathBuf::new(),
        }
    }
}

impl Config {
    /// A missing or unreadable file gives the defaults.
    pub fn load(path: &Path) -> Self {
        let config: Self =
            fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        Self { path: path.to_owned(), ..config }
    }

    pub fn save(&self) -> Result<()> {
        if let Some(folder) = self.path.parent() {
            fs::create_dir_all(folder)?;
        }
        let text = serde_json::to_string_pretty(self).map_err(|e| Error::Format(e.to_string()))?;
        let temporary = self.path.with_extension("tmp");
        fs::write(&temporary, text)?;
        Ok(fs::rename(temporary, &self.path)?)
    }
}
