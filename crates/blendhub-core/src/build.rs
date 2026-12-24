use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

/// Before 2.83, an update to a release got a letter instead of a third number: 2.79b. Such
/// versions are kept with the letter as that number (2.79b is 2.79.2) and written with the letter.
/// Only Blender 2 did this; forks such as UPBGE 0.44 count with numbers.
const LETTERS_UNTIL: (u32, u32) = (2, 83);
/// Releases before this were made for systems from before 2019, and often do not start on newer ones.
const VINTAGE_UNTIL: (u32, u32) = (2, 80);

/// Long-term support series, from blender.org/download/lts. Add new ones here when they are released.
const LTS: [(u32, u32); 7] = [(2, 83), (2, 93), (3, 3), (3, 6), (4, 2), (4, 5), (5, 2)];

impl Version {
    pub const fn new(major: u32, minor: u32, patch: u32) -> Self {
        Self { major, minor, patch }
    }

    pub fn is_lts(self) -> bool {
        LTS.contains(&(self.major, self.minor))
    }

    /// Whether this release is old enough that it may not start on a current system.
    pub fn is_vintage(self) -> bool {
        (self.major, self.minor) < VINTAGE_UNTIL
    }

    fn has_letters(self) -> bool {
        self.major == LETTERS_UNTIL.0 && self.minor < LETTERS_UNTIL.1
    }

    /// The part people say: "5.3".
    pub fn series(self) -> String {
        if self.has_letters() {
            format!("{}.{:02}", self.major, self.minor)
        } else {
            format!("{}.{}", self.major, self.minor)
        }
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.has_letters() {
            return write!(f, "{}.{}.{}", self.major, self.minor, self.patch);
        }
        // Blender wrote these with two digits: 2.79, 2.80.
        write!(f, "{}.{:02}", self.major, self.minor)?;
        match self.patch {
            0 => Ok(()),
            n @ 1..=26 => write!(f, "{}", char::from(b'a' + n as u8 - 1)),
            n => write!(f, ".{n}"),
        }
    }
}

impl FromStr for Version {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, ()> {
        let s = s.trim();
        // "2.79b"
        if let Some(letter) = s.chars().last().filter(char::is_ascii_lowercase) {
            let version: Self = s[..s.len() - 1].parse()?;
            if s[..s.len() - 1].matches('.').count() != 1 || !version.has_letters() {
                return Err(());
            }
            return Ok(Self { patch: letter as u32 - 'a' as u32 + 1, ..version });
        }
        let mut parts = s.trim().split('.').map(|p| p.parse::<u32>().map_err(|_| ()));
        let version = Self::new(parts.next().ok_or(())??, parts.next().ok_or(())??, parts.next().unwrap_or(Ok(0))?);
        if parts.next().is_some() { Err(()) } else { Ok(version) }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    Stable,
    Lts,
    Daily,
    Experimental,
}

impl Channel {
    pub fn name(self) -> &'static str {
        match self {
            Self::Stable => crate::tr("Stable"),
            Self::Lts => crate::tr("LTS"),
            Self::Daily => crate::tr("Daily"),
            Self::Experimental => crate::tr("Experimental"),
        }
    }
}

/// Blender, or a program made from it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Fork {
    #[default]
    Blender,
    /// Blender with a reworked interface, from bforartists.de.
    Bforartists,
    /// Blender with its game engine kept, from upbge.org.
    Upbge,
}

impl Fork {
    pub const ALL: [Self; 3] = [Self::Blender, Self::Bforartists, Self::Upbge];

    pub fn name(self) -> &'static str {
        match self {
            Self::Blender => "Blender",
            Self::Bforartists => "Bforartists",
            Self::Upbge => "UPBGE",
        }
    }

    /// The program in the build's folder.
    pub fn program(self) -> &'static str {
        match self {
            Self::Bforartists => "bforartists",
            Self::Blender | Self::Upbge => "blender",
        }
    }

    /// The folder in `~/.config` with its normal settings.
    pub fn settings_name(self) -> &'static str {
        match self {
            Self::Bforartists => "bforartists",
            Self::Blender | Self::Upbge => "blender",
        }
    }

    /// Where its builds are published.
    pub fn project(self) -> Option<&'static str> {
        match self {
            Self::Blender => None,
            Self::Bforartists => Some("Bforartists/Bforartists"),
            Self::Upbge => Some("UPBGE/upbge"),
        }
    }

    pub fn website(self) -> &'static str {
        match self {
            Self::Blender => "https://www.blender.org",
            Self::Bforartists => "https://www.bforartists.de",
            Self::Upbge => "https://upbge.org",
        }
    }

    fn slug(self) -> &'static str {
        match self {
            Self::Blender => "blender",
            Self::Bforartists => "bforartists",
            Self::Upbge => "upbge",
        }
    }
}

/// The names of all programs that can be a build's.
pub(crate) const PROGRAMS: [&str; 2] = ["blender", "bforartists"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checksum {
    /// The SHA-256 value itself, lowercase.
    Sha256(String),
    /// Address of a text file that lists SHA-256 values by file name.
    ListedAt(String),
    /// Nothing to compare with.
    Unknown,
}

/// A build that can be downloaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteBuild {
    pub channel: Channel,
    pub version: Version,
    /// Release stage, such as "alpha". Empty for finished releases.
    pub cycle: String,
    /// Development branch. Empty for releases.
    pub branch: String,
    pub hash: Option<String>,
    pub url: String,
    pub checksum: Checksum,
    pub size: Option<u64>,
    /// Unix time.
    pub date: Option<i64>,
    pub fork: Fork,
    /// A fork's own version, such as "0.50". `version` is then only known after unpacking, and holds
    /// the fork's version for ordering until then.
    pub label: String,
}

impl RemoteBuild {
    /// Name of the build's place in the library. A newer daily build of the same branch has the same
    /// id, so it replaces the older one and whatever points to it keeps working.
    pub fn id(&self) -> String {
        if self.fork != Fork::Blender {
            return match self.channel {
                Channel::Daily => format!("{}-{}", self.fork.slug(), plain(&self.branch)),
                // The label is a version number, so it is safe as a folder name.
                _ => format!("{}-{}", self.fork.slug(), self.version),
            };
        }
        match self.channel {
            Channel::Stable | Channel::Lts => self.version.to_string(),
            Channel::Daily => format!("daily-{}", plain(&self.branch)),
            Channel::Experimental => format!("experimental-{}", plain(&self.branch)),
        }
    }

    pub fn title(&self) -> String {
        if self.fork != Fork::Blender {
            return fork_title(self.fork, &self.label, self.channel);
        }
        title(self.version, self.channel, &self.cycle)
    }

    pub fn file_name(&self) -> &str {
        let path = self.url.split(['?', '#']).next().unwrap_or_default();
        path.rsplit('/').next().unwrap_or_default()
    }
}

pub(crate) fn fork_title(fork: Fork, label: &str, channel: Channel) -> String {
    match channel {
        Channel::Daily => format!("{} Weekly", fork.name()),
        _ => format!("{} {label}", fork.name()),
    }
}

pub(crate) fn title(version: Version, channel: Channel, cycle: &str) -> String {
    let mut s = format!("Blender {}", version.series());
    if channel == Channel::Lts {
        s += " LTS";
    }
    if !cycle.is_empty() {
        let mut c = cycle.chars();
        s.push(' ');
        s.extend(c.next().map(|f| f.to_ascii_uppercase()));
        s += c.as_str();
    }
    s
}

/// Keeps letters, digits, `-` and `_`, so the text is safe as a folder name.
fn plain(s: &str) -> String {
    let s: String =
        s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect();
    if s.is_empty() { "main".into() } else { s }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_parse_and_sort_by_number() {
        assert_eq!("5.3.1".parse(), Ok(Version::new(5, 3, 1)));
        assert_eq!("4.2".parse(), Ok(Version::new(4, 2, 0)));
        assert!("5.3.1.2".parse::<Version>().is_err());
        assert!("five".parse::<Version>().is_err());
        assert!(Version::new(4, 5, 18) > Version::new(4, 5, 9));
    }

    #[test]
    fn old_versions_have_letters() {
        assert_eq!("2.79b".parse(), Ok(Version::new(2, 79, 2)));
        assert_eq!(Version::new(2, 79, 2).to_string(), "2.79b");
        assert_eq!(Version::new(2, 80, 0).to_string(), "2.80");
        assert_eq!(Version::new(0, 44, 1).to_string(), "0.44.1");
        assert_eq!(Version::new(2, 83, 0).to_string(), "2.83.0");
        assert_eq!("2.83.20".parse::<Version>().map(|v| v.to_string()), Ok("2.83.20".into()));
        assert!("4.2a".parse::<Version>().is_err());
        assert!("2.79.1b".parse::<Version>().is_err());
        assert!(Version::new(2, 79, 2) > Version::new(2, 79, 0) && Version::new(2, 79, 0) < Version::new(2, 80, 0));
        assert!(Version::new(2, 79, 2).is_vintage() && !Version::new(2, 80, 0).is_vintage());
    }

    #[test]
    fn branch_names_cannot_leave_the_library() {
        assert_eq!(plain("../../etc"), "------etc");
        assert_eq!(plain("main"), "main");
    }

    #[test]
    fn titles() {
        assert_eq!(title(Version::new(5, 4, 0), Channel::Daily, "alpha"), "Blender 5.4 Alpha");
        assert_eq!(title(Version::new(5, 2, 6), Channel::Lts, ""), "Blender 5.2 LTS");
    }
}
