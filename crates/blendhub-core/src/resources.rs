//! The shared library of add-ons, themes and asset libraries, and what instances have installed.
//!
//! ```text
//! Blender/Resources/blender_org/tidy_outliner/resource.json
//! Blender/Resources/blender_org/tidy_outliner/1.8.2.zip       every version that was ever used
//! ```
//!
//! The first folder is Blender's name for the repository. It is part of an add-on's identity: moved to
//! another repository, Blender treats it as a new add-on without its preferences.

use crate::{
    Cancel, Error, GitHub, Instance, Library, Listing, Package, Repository, Result, Sources, Version, compare_versions,
    fetch, library, package, read_folder, read_package,
};
use serde::{Deserialize, Serialize};
use std::{
    fmt, fs,
    path::{Path, PathBuf},
};

/// A repository in Blender and the add-on's ID in it, such as `blender_org/tidy_outliner`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Key {
    repo: String,
    id: String,
}

impl Key {
    /// extensions.blender.org.
    pub const OFFICIAL: &str = "blender_org";
    /// Extensions from files.
    pub const LOCAL: &str = "user_default";
    /// Add-ons without a manifest. Blender has no repository for them.
    pub const LEGACY: &str = "legacy";

    pub fn new(repo: &str, id: &str) -> Option<Self> {
        let fine = package::valid_id(repo, false) && package::valid_id(id, repo == Self::LEGACY);
        fine.then(|| Self { repo: repo.into(), id: id.into() })
    }

    pub fn repo(&self) -> &str {
        &self.repo
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn is_legacy(&self) -> bool {
        self.repo == Self::LEGACY
    }

    /// The place a package from a file goes to.
    fn local(p: &Package) -> Self {
        Self { repo: if p.legacy { Self::LEGACY } else { Self::LOCAL }.into(), id: p.id.clone() }
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.repo, self.id)
    }
}

impl From<Key> for String {
    fn from(k: Key) -> Self {
        k.to_string()
    }
}

impl TryFrom<String> for Key {
    type Error = String;

    fn try_from(s: String) -> std::result::Result<Self, String> {
        s.split_once('/').and_then(|(r, i)| Self::new(r, i)).ok_or_else(|| format!("bad resource key {s}"))
    }
}

/// A version whose file is in the library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stored {
    pub package: Package,
    /// SHA-256 of the file.
    pub hash: String,
    /// Unix time.
    pub added: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resource {
    #[serde(skip, default = "no_key")]
    pub key: Key,
    /// The file or folder it was added from. New versions there are noticed.
    #[serde(default)]
    pub origin: Option<PathBuf>,
    /// Newest first, never empty.
    pub versions: Vec<Stored>,
    /// Where new versions come from, besides `origin`.
    #[serde(default, skip_serializing_if = "Links::is_empty")]
    pub links: Links,
    /// A newer version that is known, but has to be downloaded by hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub announced: Option<String>,
    /// The newest GitHub release that was looked at. Its name can differ from the add-on's version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<String>,
    /// When GitHub was last asked, as Unix time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked: Option<i64>,
}

/// Places that a resource's new versions come from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Links {
    /// A shop page, such as one on Gumroad, where new versions are downloaded by hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product: Option<String>,
    /// A GitHub project whose releases have the files, or at least the versions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github: Option<GitHub>,
}

impl Links {
    pub fn is_empty(&self) -> bool {
        self.product.is_none() && self.github.is_none()
    }
}

fn no_key() -> Key {
    Key { repo: String::new(), id: String::new() }
}

impl Resource {
    pub fn version(&self, version: &str) -> Option<&Stored> {
        self.versions.iter().find(|s| s.package.version == version)
    }

    /// A version that is known to be newer than any in the library, but has to be downloaded by hand.
    pub fn waiting_version(&self) -> Option<&str> {
        let newest = &self.versions.first()?.package.version;
        self.announced.as_deref().filter(|a| compare_versions(a, newest).is_gt())
    }
}

/// Something found in an instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub key: Key,
    pub package: Package,
    /// Its folder, or the file of an older add-on.
    pub path: PathBuf,
}

impl Library {
    pub fn resources_folder(&self) -> PathBuf {
        self.root().join("Resources")
    }

    pub fn resource_folder(&self, key: &Key) -> PathBuf {
        self.resources_folder().join(&key.repo).join(&key.id)
    }

    /// Everything in the library, by name.
    pub fn resources(&self) -> Vec<Resource> {
        let names = |folder: &Path| -> Vec<String> {
            let entries = fs::read_dir(folder).into_iter().flatten().flatten();
            entries.filter_map(|e| e.file_name().into_string().ok()).collect()
        };
        let root = self.resources_folder();
        let mut list: Vec<Resource> = names(&root)
            .iter()
            .flat_map(|repo| {
                names(&root.join(repo)).into_iter().filter_map(|id| Key::new(repo, &id)).collect::<Vec<_>>()
            })
            .filter_map(|key| self.resource(&key))
            .collect();
        list.sort_by_cached_key(|r| (r.versions[0].package.name.to_lowercase(), r.key.clone()));
        list
    }

    pub fn resource(&self, key: &Key) -> Option<Resource> {
        let folder = self.resource_folder(key);
        let mut r: Resource = serde_json::from_str(&fs::read_to_string(folder.join("resource.json")).ok()?).ok()?;
        r.key = key.clone();
        // A file removed by hand is simply no longer offered.
        r.versions.retain(|s| {
            package::valid_version(&s.package.version) && self.resource_file(key, &s.package.version).is_file()
        });
        r.versions.sort_by(|a, b| compare_versions(&b.package.version, &a.package.version));
        (!r.versions.is_empty()).then_some(r)
    }

    pub(crate) fn resource_file(&self, key: &Key, version: &str) -> PathBuf {
        self.resource_folder(key).join(format!("{version}.zip"))
    }

    /// A fresh place in the library's own folder for a file that is not complete yet.
    pub(crate) fn unfinished(&self, name: &str) -> Result<PathBuf> {
        fs::create_dir_all(self.downloads())?;
        Ok(self.downloads().join(name))
    }

    /// Moves a finished file into the library. A version that was only announced is now there.
    pub(crate) fn store(&self, key: &Key, file: &Path, package: Package, origin: Option<&Path>) -> Result<Stored> {
        let stored = Stored { hash: fetch::sha256(file)?, package, added: library::now() };
        let folder = self.resource_folder(key);
        fs::create_dir_all(&folder)?;
        fs::rename(file, self.resource_file(key, &stored.package.version))?;
        let mut r = self.resource(key).unwrap_or(Resource {
            key: key.clone(),
            origin: None,
            versions: Vec::new(),
            links: Links::default(),
            announced: None,
            release: None,
            checked: None,
        });
        r.versions.retain(|s| s.package.version != stored.package.version);
        r.versions.push(stored.clone());
        if r.announced.as_ref().is_some_and(|a| compare_versions(a, &stored.package.version).is_le()) {
            r.announced = None;
        }
        if let Some(o) = origin {
            r.origin = Some(o.to_owned());
        }
        self.save_resource(&r)?;
        Ok(stored)
    }

    pub(crate) fn save_resource(&self, r: &Resource) -> Result<()> {
        let folder = self.resource_folder(&r.key);
        let text = serde_json::to_string_pretty(r).map_err(|e| Error::Format(e.to_string()))?;
        fs::write(folder.join(".resource.json.tmp"), text)?;
        Ok(fs::rename(folder.join(".resource.json.tmp"), folder.join("resource.json"))?)
    }

    /// Adds a zip, a `.py` file or an add-on's folder. The original stays where it is.
    pub fn add_local(&self, path: &Path) -> Result<(Key, Stored)> {
        self.add_file(path, true)
    }

    /// Like `add_local`, but only for a new version of a resource in the library, such as one in the
    /// Downloads folder. That place is not watched afterwards. `None` for anything else.
    pub fn take_download(&self, path: &Path) -> Result<Option<(Key, Stored)>> {
        let package = read_package(path)?;
        let key = Key::local(&package);
        match self.resource(&key) {
            Some(r) if r.version(&package.version).is_none() => self.add_file(path, false).map(Some),
            _ => Ok(None),
        }
    }

    /// Sets where new versions come from.
    pub fn set_links(&self, key: &Key, links: Links) -> Result<()> {
        let Some(mut r) = self.resource(key) else { return Ok(()) };
        if r.links.github != links.github {
            (r.checked, r.announced, r.release) = (None, None, None);
        }
        r.links = links;
        self.save_resource(&r)
    }

    pub(crate) fn add_file(&self, path: &Path, watch: bool) -> Result<(Key, Stored)> {
        let path = path.canonicalize()?;
        let package = if path.is_dir() { read_folder(&path)? } else { read_package(&path)? };
        let key = Key::local(&package);
        let file = self.unfinished(&format!("add-{}-{}.zip", key.repo, key.id))?;
        if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")) && path.is_file() {
            fs::copy(&path, &file)?;
        } else {
            package::pack(&path, &package, &file)?;
        }
        let origin = watch.then_some(path.as_path());
        Ok((key.clone(), self.store(&key, &file, package, origin)?))
    }

    /// Looks for new versions in the files and folders that resources were added from.
    pub fn check_origins(&self) -> Vec<(Key, Stored)> {
        let mut found = Vec::new();
        for r in self.resources() {
            let Some(origin) = r.origin.as_ref().filter(|o| o.exists()) else { continue };
            let Ok(p) = (if origin.is_dir() { read_folder(origin) } else { read_package(origin) }) else { continue };
            if Key::local(&p) == r.key && r.version(&p.version).is_none() {
                found.extend(self.add_local(origin));
            }
        }
        found
    }

    /// Downloads an extension from a repository into the library, unless it is there already.
    pub fn download_extension(
        &self,
        sources: &Sources,
        repo: &Repository,
        token: Option<&str>,
        l: &Listing,
        cancel: &Cancel,
        progress: &dyn Fn(u64, Option<u64>),
    ) -> Result<Stored> {
        let key = Key::new(&repo.module, &l.package.id).ok_or_else(|| Error::Format("id".into()))?;
        if let Some(s) = self.resource(&key).and_then(|r| r.version(&l.package.version).cloned())
            && s.hash == l.hash
        {
            return Ok(s);
        }
        // Named by its checksum, so only the same file is ever continued.
        let file = self.unfinished(&format!("{}.zip", l.hash))?;
        sources.extension_file(repo, token, l, &file, cancel, progress)?;
        let inside = read_package(&file)?;
        if inside.id != l.package.id || inside.version != l.package.version || inside.legacy {
            let _ = fs::remove_file(&file);
            return Err(Error::NotPackage(crate::tr("The server sent a different extension").into()));
        }
        // The listing can be more careful about versions than the file, so it counts.
        self.store(&key, &file, l.package.clone(), None)
    }

    /// Keeps the version an instance has, so that it can come back later.
    pub fn keep_installed(&self, i: &Installed) -> Result<()> {
        if self.resource(&i.key).is_some_and(|r| r.version(&i.package.version).is_some()) {
            return Ok(());
        }
        let file = self.unfinished(&format!("keep-{}-{}.zip", i.key.repo, i.key.id))?;
        package::pack(&i.path, &i.package, &file)?;
        self.store(&i.key, &file, i.package.clone(), None).map(drop)
    }

    /// What an instance has installed, by name. Whether it is turned on is only known to Blender.
    pub fn installed(&self, instance: &Instance, version: Version) -> Vec<Installed> {
        let base = instance.settings_folder(version);
        let read = |folder: PathBuf| fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path());
        let name = |p: &Path| p.file_name().and_then(|n| n.to_str()).map(str::to_owned);
        let mut list = Vec::new();
        if version >= Version::new(4, 2, 0) {
            for repo in read(base.join("extensions")) {
                let Some(repo_name) = name(&repo).filter(|n| n != Key::LEGACY) else { continue };
                for path in read(repo) {
                    // The folder's name counts in Blender, not the manifest.
                    let Some(key) = name(&path).and_then(|id| Key::new(&repo_name, &id)) else { continue };
                    if path.join(package::MANIFEST).is_file()
                        && let Ok(package) = read_folder(&path)
                    {
                        list.push(Installed { key, package, path });
                    }
                }
            }
        }
        for path in read(base.join("scripts/addons")) {
            let fits = path.is_dir() || path.extension().is_some_and(|e| e == "py");
            if fits
                && !path.join(package::MANIFEST).exists()
                && let Ok(package) = read_folder(&path)
                && let Some(key) = Key::new(Key::LEGACY, &package.id)
            {
                list.push(Installed { key, package, path });
            }
        }
        list.sort_by_cached_key(|i| (i.package.name.to_lowercase(), i.key.clone()));
        list
    }
}
