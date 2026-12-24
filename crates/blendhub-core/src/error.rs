use std::{fmt, io};

#[derive(Debug)]
pub enum Error {
    /// The user stopped the operation.
    Cancelled,
    /// The server could not be reached, or the connection broke.
    Network(String),
    /// The server answered, but not with what was asked for.
    Server(u16),
    /// blender.org returned its browser check instead of the list.
    Blocked,
    /// The server's answer has a form Blendhub does not know.
    Format(String),
    /// The download does not match the checksum published for it.
    Checksum,
    /// Not enough free space. Values are in bytes.
    Space {
        needed: u64,
        free: u64,
    },
    /// The folder or archive holds no Blender.
    NotBlender(String),
    /// There are no normal Blender settings to copy.
    NoSettings,
    /// The file or folder is no add-on, theme or asset library. Holds the reason.
    NotPackage(String),
    /// The add-on's folder is a link, so someone works on it elsewhere.
    Linked,
    /// Blender could not make a change. Holds its message.
    Change(String),
    /// Blender is running from the build that should be replaced.
    InUse,
    /// A picture chosen as a banner is over [`crate::BANNER_LIMIT`].
    TooLarge,
    Io(io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let gb = |b: &u64| *b as f64 / 1e9;
        match self {
            Self::Cancelled => f.write_str(crate::tr("Canceled")),
            Self::Network(_) => f.write_str(crate::tr("The server could not be reached")),
            Self::Server(401 | 403) => f.write_str(crate::tr("The token was refused. It may be mistyped or revoked")),
            Self::Server(404) => f.write_str(crate::tr("The file is no longer on the server")),
            Self::Server(code) => f.write_str(&crate::trf("The server answered with error {0}", &[code])),
            Self::Blocked => {
                f.write_str(crate::tr("blender.org asked for a browser check. Try again in a few minutes"))
            }
            Self::Format(_) => f.write_str(crate::tr("The server sent an unexpected answer")),
            Self::Checksum => f.write_str(crate::tr("The download was damaged and has been removed")),
            Self::Space { needed, free } => {
                let (needed, free) = (format!("{:.1}", gb(needed)), format!("{:.1}", gb(free)));
                f.write_str(&crate::trf("Not enough free space: {0} GB needed, {1} GB free", &[&needed, &free]))
            }
            Self::NotBlender(_) => f.write_str(crate::tr("No Blender program was found there")),
            Self::NoSettings => f.write_str(crate::tr("No existing Blender settings were found")),
            Self::NotPackage(why) => write!(f, "{why}"),
            Self::Linked => f.write_str(crate::tr("It is linked to a folder elsewhere, so it was left alone")),
            Self::Change(why) => write!(f, "{why}"),
            Self::InUse => f.write_str(crate::tr("Close this Blender first")),
            Self::TooLarge => f.write_str(crate::tr("The picture is too large. Choose one under 25 MB")),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
