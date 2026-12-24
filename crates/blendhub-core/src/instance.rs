//! Instances: a build with its own settings and launch options.
//!
//! ```text
//! Blender/Instances/client-work/instance.json
//! Blender/Instances/client-work/settings/      Blender's user folder: config, scripts, extensions
//! ```

use crate::{Change, Error, Fork, InstalledBuild, Key, Library, Result, Version, build::PROGRAMS, library};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Reverse,
    collections::BTreeSet,
    env, fmt, fs, io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::Command,
    time::SystemTime,
};

/// Marks a Blender that was started for an instance, so that it is recognised as running.
const MARK: &str = "BLENDHUB_INSTANCE";
/// `BLENDER_USER_RESOURCES` was tested from this version on.
const ONE_FOLDER: Version = Version::new(4, 2, 0);

/// The color that marks an instance: one of a set chosen to carry white text, or any other.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Color {
    #[default]
    Blue,
    Indigo,
    Purple,
    Pink,
    Red,
    Orange,
    Yellow,
    Green,
    Teal,
    Brown,
    Gray,
    Charcoal,
    /// Saved as `{"custom": "#rrggbb"}`.
    Custom(Rgb),
}

/// A color as red, green and blue, written `#rrggbb`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgb(pub [u8; 3]);

impl fmt::Display for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [r, g, b] = self.0;
        write!(f, "#{r:02x}{g:02x}{b:02x}")
    }
}

impl std::str::FromStr for Rgb {
    type Err = ();
    fn from_str(s: &str) -> std::result::Result<Self, ()> {
        let hex = s.strip_prefix('#').filter(|h| h.len() == 6 && h.is_ascii()).ok_or(())?;
        let part = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).map_err(|_| ());
        Ok(Self([part(0)?, part(2)?, part(4)?]))
    }
}

impl Serialize for Rgb {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Rgb {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        text.parse().map_err(|_| serde::de::Error::custom(format!("not a #rrggbb color: {text}")))
    }
}

impl Color {
    /// The set, in the order of the rainbow, then the ones without much color.
    pub const ALL: [Self; 12] = [
        Self::Blue,
        Self::Indigo,
        Self::Purple,
        Self::Pink,
        Self::Red,
        Self::Orange,
        Self::Yellow,
        Self::Green,
        Self::Teal,
        Self::Brown,
        Self::Gray,
        Self::Charcoal,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Blue => crate::tr("Blue"),
            Self::Indigo => crate::tr("Indigo"),
            Self::Purple => crate::tr("Purple"),
            Self::Pink => crate::tr("Pink"),
            Self::Red => crate::tr("Red"),
            Self::Orange => crate::tr("Orange"),
            Self::Yellow => crate::tr("Yellow"),
            Self::Green => crate::tr("Green"),
            Self::Teal => crate::tr("Teal"),
            Self::Brown => crate::tr("Brown"),
            Self::Gray => crate::tr("Gray"),
            Self::Charcoal => crate::tr("Charcoal"),
            Self::Custom(_) => crate::tr("Custom Color"),
        }
    }

    /// The set's colors are dark enough for white text, so that they read the same in light
    /// and dark style.
    pub fn rgb(self) -> Rgb {
        Rgb(match self {
            Self::Blue => [0x1c, 0x71, 0xd8],
            Self::Indigo => [0x4a, 0x4d, 0xbf],
            Self::Purple => [0x81, 0x3d, 0x9c],
            Self::Pink => [0xb5, 0x28, 0x6b],
            Self::Red => [0xc0, 0x1c, 0x28],
            Self::Orange => [0xc6, 0x46, 0x00],
            Self::Yellow => [0x94, 0x62, 0x00],
            Self::Green => [0x1d, 0x7a, 0x45],
            Self::Teal => [0x11, 0x77, 0x7f],
            Self::Brown => [0x86, 0x5e, 0x3c],
            Self::Gray => [0x5e, 0x5c, 0x64],
            Self::Charcoal => [0x2e, 0x2c, 0x33],
            Self::Custom(rgb) => return rgb,
        })
    }

    /// A short name for the color, usable in a style class: "blue", or "c1a2b3c" for a custom one.
    pub fn slug(self) -> String {
        match self {
            Self::Custom(rgb) => format!("c{}", &rgb.to_string()[1..]),
            set => format!("{set:?}").to_lowercase(),
        }
    }

    /// Whether black text reads better than white on this color, as WCAG measures contrast.
    pub fn wants_dark_text(self) -> bool {
        let light = |v: u8| {
            let v = f64::from(v) / 255.0;
            if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        let [r, g, b] = self.rgb().0;
        let l = 0.2126 * light(r) + 0.7152 * light(g) + 0.0722 * light(b);
        (l + 0.05) / 0.05 > 1.05 / (l + 0.05)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Settings {
    /// A folder of its own.
    #[default]
    Private,
    /// The settings Blender uses when it is started without Blendhub.
    Shared,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Graphics {
    #[default]
    Automatic,
    Vulkan,
    OpenGl,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    /// Extra arguments, written as in a terminal.
    pub arguments: String,
    pub graphics: Graphics,
    pub terminal: bool,
    pub environment: Vec<(String, String)>,
}

impl Options {
    /// The arguments one by one, or `None` when a quote is not closed.
    pub fn split_arguments(&self) -> Option<Vec<String>> {
        shlex::split(&self.arguments)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Instance {
    #[serde(skip)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub color: Color,
    /// The name of a picture in the instance's folder, shown behind its version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub banner: Option<String>,
    /// Id of an installed build.
    pub build: String,
    #[serde(default)]
    pub settings: Settings,
    /// The program of its build, which decides where shared settings are.
    #[serde(default, skip_serializing_if = "is_blender")]
    pub fork: Fork,
    #[serde(default)]
    pub options: Options,
    /// Resources that keep their version when others are updated.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub pinned: BTreeSet<Key>,
    /// Changes that wait until Blender closes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waiting: Vec<Change>,
    /// Unix time.
    #[serde(default)]
    pub last_used: Option<i64>,
    /// The instance's own folder. Filled in when it is read.
    #[serde(skip)]
    pub folder: PathBuf,
}

/// What a new instance starts with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    Fresh,
    /// A private copy of the normal Blender settings.
    CopyNormal,
    UseNormal,
}

/// Pictures larger than this are refused, as no banner needs them.
pub const BANNER_LIMIT: u64 = 25 * 1024 * 1024;

impl Instance {
    /// The picture shown behind the instance's version, if it has one and it is there.
    pub fn banner_file(&self) -> Option<PathBuf> {
        let name = self.banner.as_deref()?;
        Some(self.folder.join(name)).filter(|f| f.is_file())
    }

    /// The folder with this instance's `config` and `scripts`.
    pub fn settings_folder(&self, version: Version) -> PathBuf {
        match self.settings {
            Settings::Private => self.folder.join("settings"),
            Settings::Shared => normal_settings(self.fork).join(version.series()),
        }
    }

    /// The command that opens this instance, with `file` if given.
    pub fn command(&self, build: &InstalledBuild, file: Option<&Path>) -> Result<Command> {
        let mut command = Command::new(build.program());
        match self.options.graphics {
            Graphics::Automatic => {}
            Graphics::Vulkan => drop(command.args(["--gpu-backend", "vulkan"])),
            Graphics::OpenGl => drop(command.args(["--gpu-backend", "opengl"])),
        }
        command.args(self.options.split_arguments().ok_or_else(|| Error::Format("arguments".into()))?);
        command.args(file);
        self.prepare(&mut command, build.version)?;
        command.env(MARK, &self.id);
        Ok(command)
    }

    /// Leads Blender to this instance's settings.
    pub(crate) fn prepare(&self, command: &mut Command, version: Version) -> Result<()> {
        for (name, _) in env::vars_os() {
            // Variables from outside would lead Blender to other settings.
            if name.as_bytes().starts_with(b"BLENDER_USER_") {
                command.env_remove(name);
            }
        }
        if self.settings == Settings::Private {
            let folder = self.settings_folder(version);
            if version >= ONE_FOLDER {
                fs::create_dir_all(&folder)?;
                command.env("BLENDER_USER_RESOURCES", folder);
            } else {
                for (name, part) in [("CONFIG", "config"), ("SCRIPTS", "scripts"), ("DATAFILES", "datafiles")] {
                    let part = folder.join(part);
                    fs::create_dir_all(&part)?;
                    command.env(format!("BLENDER_USER_{name}"), part);
                }
            }
        }
        command.envs(self.options.environment.iter().filter(|(n, _)| valid_variable(n)).map(|(n, v)| (n, v)));
        Ok(())
    }

    /// Files opened recently in this instance, newest first, from Blender's own list.
    fn recent_files(&self, version: Version) -> Option<(SystemTime, Vec<PathBuf>)> {
        let list = self.settings_folder(version).join("config/recent-files.txt");
        let time = list.metadata().ok()?.modified().ok()?;
        let files = fs::read(list).ok()?;
        let files = files.split(|b| *b == b'\n').filter(|l| !l.is_empty());
        Some((time, files.map(|l| PathBuf::from(std::ffi::OsStr::from_bytes(l))).collect()))
    }
}

fn valid_variable(name: &str) -> bool {
    !name.is_empty() && !name.contains(['=', '\0'])
}

/// Where Blender keeps its settings when nothing else is set. Holds one folder for each series.
pub fn normal_settings(fork: Fork) -> PathBuf {
    // The sandbox has a folder of its own there; Blender uses the computer's.
    let config = env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute() && !crate::in_flatpak());
    config.unwrap_or_else(|| env::home_dir().unwrap_or_default().join(".config")).join(fork.settings_name())
}

fn is_blender(f: &Fork) -> bool {
    *f == Fork::Blender
}

/// The normal settings that suit `version`: its own, else those of the newest older series.
pub fn normal_settings_for(fork: Fork, version: Version) -> Option<(Version, PathBuf)> {
    let found = fs::read_dir(normal_settings(fork)).ok()?.flatten().filter_map(|e| {
        let series: Version = e.file_name().to_str()?.parse().ok()?;
        e.path().is_dir().then(|| (series, e.path()))
    });
    found.filter(|(v, _)| (v.major, v.minor) <= (version.major, version.minor)).max_by_key(|(v, _)| *v)
}

impl Library {
    fn instances(&self) -> PathBuf {
        self.root().join("Instances")
    }

    /// All instances, the last used first.
    pub fn list_instances(&self) -> Vec<Instance> {
        let Ok(entries) = fs::read_dir(self.instances()) else { return Vec::new() };
        let mut list: Vec<Instance> =
            entries.flatten().filter_map(|e| self.instance(e.file_name().to_str()?)).collect();
        list.sort_by(|a, b| (Reverse(a.last_used), &a.name, &a.id).cmp(&(Reverse(b.last_used), &b.name, &b.id)));
        list
    }

    pub fn instance(&self, id: &str) -> Option<Instance> {
        if id.is_empty() || id.starts_with('.') || id.contains('/') {
            return None;
        }
        let folder = self.instances().join(id);
        let text = fs::read_to_string(folder.join("instance.json")).ok()?;
        Some(Instance { id: id.to_owned(), folder, ..serde_json::from_str(&text).ok()? })
    }

    pub fn save_instance(&self, instance: &Instance) -> Result<()> {
        let text = serde_json::to_string_pretty(instance).map_err(|e| Error::Format(e.to_string()))?;
        let temporary = instance.folder.join(".instance.json.tmp");
        fs::write(&temporary, text)?;
        Ok(fs::rename(temporary, instance.folder.join("instance.json"))?)
    }

    pub fn create_instance(&self, name: &str, color: Color, build: &InstalledBuild, start: Start) -> Result<Instance> {
        let source = match start {
            Start::CopyNormal => Some(normal_settings_for(build.fork, build.version).ok_or(Error::NoSettings)?.1),
            _ => None,
        };
        let settings = if start == Start::UseNormal { Settings::Shared } else { Settings::Private };
        self.new_instance(name, source.as_deref(), |id, folder| Instance {
            id,
            name: name.trim().to_owned(),
            color,
            banner: None,
            build: build.id.clone(),
            settings,
            fork: build.fork,
            options: Options::default(),
            pinned: BTreeSet::new(),
            waiting: Vec::new(),
            last_used: None,
            folder,
        })
    }

    /// A separate copy with the same build, options and settings. The copy's settings are always private.
    /// Puts a copy of a picture in the instance's folder as its banner, or takes the banner away.
    /// Each picture gets a new name, so that a picture that was shown before is not shown again
    /// from memory.
    pub fn set_banner(&self, id: &str, picture: Option<&Path>) -> Result<Instance> {
        let mut instance = self.instance(id).ok_or(io::Error::from(io::ErrorKind::NotFound))?;
        let old = instance.banner_file();
        instance.banner = match picture {
            None => None,
            Some(picture) => {
                if fs::metadata(picture)?.len() > BANNER_LIMIT {
                    return Err(Error::TooLarge);
                }
                let kind = picture
                    .extension()
                    .and_then(|e| e.to_str())
                    .filter(|e| e.len() <= 5 && e.chars().all(|c| c.is_ascii_alphanumeric()));
                let stamp =
                    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
                let name = match kind {
                    Some(kind) => format!("banner-{stamp}.{}", kind.to_ascii_lowercase()),
                    None => format!("banner-{stamp}"),
                };
                let temporary = instance.folder.join(format!(".{name}.tmp"));
                fs::copy(picture, &temporary)?;
                fs::rename(&temporary, instance.folder.join(&name))?;
                Some(name)
            }
        };
        self.save_instance(&instance)?;
        if let Some(old) = old.filter(|old| Some(old) != instance.banner_file().as_ref()) {
            let _ = fs::remove_file(old);
        }
        Ok(instance)
    }

    pub fn duplicate_instance(&self, original: &Instance, version: Version) -> Result<Instance> {
        if original.is_running() {
            return Err(Error::InUse);
        }
        let source = original.settings_folder(version);
        let name = format!("{} Copy", original.name);
        let banner = original.banner_file();
        self.new_instance(&name, source.is_dir().then_some(source.as_path()), |id, folder| Instance {
            id,
            name: name.clone(),
            settings: Settings::Private,
            waiting: Vec::new(),
            last_used: None,
            // The copy gets its own copy of the banner.
            banner: banner.and_then(|b| {
                let name = b.file_name()?.to_owned();
                fs::copy(&b, folder.join(&name)).ok()?;
                name.into_string().ok()
            }),
            folder,
            ..original.clone()
        })
    }

    /// Builds the instance in a hidden folder and shows it only when it is complete.
    fn new_instance(
        &self,
        name: &str,
        settings: Option<&Path>,
        make: impl FnOnce(String, PathBuf) -> Instance,
    ) -> Result<Instance> {
        let base = folder_name(name);
        let id = (1..)
            .map(|n| if n == 1 { base.clone() } else { format!("{base}-{n}") })
            .find(|id| !self.instances().join(id).exists())
            .unwrap();
        let hidden = self.instances().join(format!(".new-{id}"));
        let _ = fs::remove_dir_all(&hidden);
        fs::create_dir_all(&hidden)?;
        let result = (|| {
            match settings {
                Some(source) => copy_folder(source, &hidden.join("settings"))?,
                None => fs::create_dir(hidden.join("settings"))?,
            }
            let mut instance = make(id.clone(), hidden.clone());
            self.save_instance(&instance)?;
            instance.folder = self.instances().join(&id);
            fs::rename(&hidden, &instance.folder)?;
            Ok(instance)
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(&hidden);
        }
        result
    }

    /// Sets `last_used` to now. Reads the instance again, so newer changes are kept.
    pub fn touch_instance(&self, id: &str) -> Result<()> {
        let Some(mut instance) = self.instance(id) else { return Ok(()) };
        instance.last_used = Some(library::now());
        self.save_instance(&instance)
    }

    /// Recently opened files that still exist, each with the instance that used it last, newest first.
    pub fn recent_files(&self) -> Vec<(PathBuf, Instance)> {
        let builds = self.list();
        let mut lists: Vec<_> = self
            .list_instances()
            .into_iter()
            .filter_map(|i| {
                let build = builds.iter().find(|b| b.id == i.build)?;
                let (time, files) = i.recent_files(build.version)?;
                Some((time, files, i))
            })
            .collect();
        lists.sort_by_key(|(time, _, _)| Reverse(*time));
        let mut found: Vec<(PathBuf, Instance)> = Vec::new();
        for (_, files, instance) in lists {
            for file in files {
                if file.is_file() && !found.iter().any(|(f, _)| *f == file) {
                    found.push((file, instance.clone()));
                }
            }
        }
        // Blender stores no times, so the file's own time orders the lists of several instances.
        found.sort_by_key(|(f, _)| Reverse(f.metadata().and_then(|m| m.modified()).ok()));
        found
    }
}

impl Instance {
    pub fn is_running(&self) -> bool {
        running_instances().contains(&self.id)
    }

    /// Whether a Blender is open that could overwrite these settings. With shared settings, that is also
    /// any Blender started outside Blendhub.
    pub fn is_in_use(&self) -> bool {
        self.is_running()
            || self.settings == Settings::Shared
                && blenders().any(|env| !env.split(|b| *b == 0).any(|v| v.starts_with(b"BLENDER_USER_")))
    }
}

/// The environment of every open Blender.
fn blenders() -> impl Iterator<Item = Vec<u8>> {
    fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter(|p| p.file_name().as_bytes().iter().all(u8::is_ascii_digit))
        // Programs started by Blender inherit the mark, so only Blender itself counts.
        .filter(|p| {
            let exe = crate::host::program_of(&p.path());
            exe.is_some_and(|e| e.file_name().and_then(|n| n.to_str()).is_some_and(|n| PROGRAMS.contains(&n)))
        })
        .filter_map(|p| fs::read(p.path().join("environ")).ok())
}

/// Ids of all instances with an open Blender.
pub fn running_instances() -> Vec<String> {
    let mark = format!("{MARK}=");
    let mut ids: Vec<String> = blenders()
        .filter_map(|env| {
            let id = env.split(|b| *b == 0).find_map(|v| v.strip_prefix(mark.as_bytes()))?;
            String::from_utf8(id.to_vec()).ok()
        })
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

/// How well a Blender fits a file, best first when sorted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fit {
    Same,
    /// Opens it, and saves it in the newer form. The number grows with the distance.
    Newer(u32),
    /// May lose data that the older version does not know.
    Older(u32),
}

impl Fit {
    pub fn of(blender: Version, file: Version) -> Self {
        let number = |v: Version| v.major * 100 + v.minor;
        let (b, f) = (number(blender), number(file));
        match b.cmp(&f) {
            std::cmp::Ordering::Equal => Self::Same,
            std::cmp::Ordering::Greater => Self::Newer(b - f),
            std::cmp::Ordering::Less => Self::Older(f - b),
        }
    }
}

/// Instances that can be started, the best for a file first. Equal ones keep their order.
pub fn rank(
    instances: Vec<Instance>,
    builds: &[InstalledBuild],
    file: Option<Version>,
) -> Vec<(Instance, Version, Option<Fit>)> {
    let mut list: Vec<_> = instances
        .into_iter()
        .filter_map(|i| {
            let build = builds.iter().find(|b| b.id == i.build && !b.is_missing())?;
            Some((i, build.version, file.map(|f| Fit::of(build.version, f))))
        })
        .collect();
    list.sort_by_key(|(_, _, fit)| *fit);
    list
}

/// "Client Work" as "client-work".
fn folder_name(name: &str) -> String {
    let words: Vec<String> =
        name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(|w| w.to_lowercase()).collect();
    let mut text = words.join("-");
    while text.len() > 60 {
        text.pop();
    }
    if text.is_empty() { "instance".into() } else { text }
}

pub(crate) fn copy_folder(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let (kind, target) = (entry.file_type()?, to.join(entry.file_name()));
        if kind.is_dir() {
            copy_folder(&entry.path(), &target)?;
        } else if kind.is_symlink() {
            std::os::unix::fs::symlink(fs::read_link(entry.path())?, target)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), &target)?;
            // The newest list of recent files decides which instance a file belongs to. A missing
            // time only affects that order, so it is no reason to fail.
            let _ = entry
                .metadata()?
                .modified()
                .and_then(|t| fs::File::options().write(true).open(&target)?.set_modified(t));
        } // Sockets and pipes have no place in settings.
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn colors() {
        assert!(Color::ALL.iter().all(|c| !c.wants_dark_text()), "the set carries white text");
        assert!(Color::Custom(Rgb([0xf6, 0xd3, 0x2d])).wants_dark_text());
        assert!(!Color::Custom(Rgb([0x10, 0x10, 0x60])).wants_dark_text());
        let custom = Color::Custom("#1A2b3c".parse().unwrap());
        assert_eq!((custom.slug(), Color::Charcoal.slug()), ("c1a2b3c".into(), "charcoal".into()));
        assert_eq!(serde_json::to_string(&custom).unwrap(), r##"{"custom":"#1a2b3c"}"##);
        assert_eq!(serde_json::from_str::<Color>(r##"{"custom":"#1a2b3c"}"##).unwrap(), custom);
        assert_eq!(serde_json::from_str::<Color>(r#""teal""#).unwrap(), Color::Teal);
        assert!(serde_json::from_str::<Color>(r##"{"custom":"red"}"##).is_err());
        assert!("#12345".parse::<Rgb>().is_err() && "#ééé".parse::<Rgb>().is_err());
    }

    use super::*;

    #[test]
    fn folder_names() {
        assert_eq!(folder_name("Client Work"), "client-work");
        assert_eq!(folder_name("../../etc"), "etc");
        assert_eq!(folder_name(" Été 2026! "), "été-2026");
        assert_eq!(folder_name("!!!"), "instance");
        assert!(folder_name(&"é".repeat(200)).len() <= 60);
    }

    #[test]
    fn fit_prefers_same_then_nearest_newer_then_older() {
        let v = |a, b| Version::new(a, b, 0);
        let mut fits = [v(4, 5), v(5, 4), v(5, 3), v(5, 2), v(4, 2)].map(|b| Fit::of(b, v(5, 2)));
        fits.sort();
        assert_eq!(fits, [Fit::Same, Fit::Newer(1), Fit::Newer(2), Fit::Older(97), Fit::Older(100)]);
    }
}
