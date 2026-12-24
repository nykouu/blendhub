//! Downloading, checking and unpacking a build.

use crate::{
    Cancel, Checksum, Error, Fork, InstalledBuild, Library, RemoteBuild, Result, Sources,
    build::PROGRAMS,
    fetch,
    library::{self, OLD, UNPACKING},
};
use md5::Md5;
use sha2::{Digest, Sha256};
use std::{
    cell::Cell,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Progress {
    Downloading {
        done: u64,
        total: Option<u64>,
    },
    /// Share from 0 to 1.
    Verifying(f64),
    /// Share from 0 to 1.
    Unpacking(f64),
}

/// Space needed for a build, as a multiple of its archive: the archive itself and the unpacked files.
const SPACE: u64 = 5;

/// Installs `build`, replacing an older build with the same id. Blocks until done.
///
/// The library only ever shows complete builds: files are unpacked beside their final place and moved
/// there at the end. A cancelled download is kept and continues next time.
pub fn install(
    sources: &Sources,
    library: &Library,
    build: &RemoteBuild,
    cancel: &Cancel,
    progress: &dyn Fn(Progress),
) -> Result<InstalledBuild> {
    let id = build.id();
    let place = library.builds().join(&id);
    if library::is_running(&place) {
        return Err(Error::InUse);
    }
    fs::create_dir_all(library.downloads())?;
    fs::create_dir_all(library.builds())?;

    let name = build.file_name();
    if name.is_empty() || name.starts_with('.') {
        return Err(Error::Format(build.url.clone()));
    }
    // blender.org's own copy first, then its mirrors, when it refuses or cannot be reached.
    let mut copies = sources.release_copies(&build.url);
    if copies.is_empty() {
        copies.push(build.url.clone());
    }

    let archive = library.downloads().join(format!("{name}.part"));
    if let Some(size) = build.size {
        let have = archive.metadata().map_or(0, |m| m.len());
        let disk = rustix::fs::statvfs(library.downloads()).map_err(io::Error::from)?;
        let (needed, free) = ((size * SPACE).saturating_sub(have), disk.f_bavail * disk.f_frsize);
        if free < needed {
            return Err(Error::Space { needed, free });
        }
    }

    let mut used = None;
    let mut first_error = None;
    for url in &copies {
        match fetch::file(&sources.agent, None, url, &archive, cancel, &|done, total| {
            progress(Progress::Downloading { done, total: total.or(build.size) });
        }) {
            Ok(()) => {
                used = Some(url.clone());
                break;
            }
            Err(e @ (Error::Network(_) | Error::Server(_) | Error::Blocked)) => {
                first_error.get_or_insert(e);
            }
            Err(e) => return Err(e),
        }
    }
    let Some(used) = used else { return Err(first_error.unwrap_or(Error::Blocked)) };

    let sum = match &build.checksum {
        Checksum::Sha256(s) => Some(s.clone()),
        Checksum::Unknown => None,
        Checksum::ListedAt(listed) => listed_sum(sources, listed, &used, name)?,
    };

    if let Some(sum) = &sum {
        let mut file = Watched::open(&archive, cancel, |s| progress(Progress::Verifying(s)))?;
        // Lists before Blender 2.79 give MD5 values, which are half as long.
        let (mut sha, mut md5) = (Sha256::new(), Md5::new());
        let md5_list = sum.len() == 32;
        let mut buffer = vec![0; 1024 * 1024];
        loop {
            let n = file.read(&mut buffer).map_err(|e| file.explain(e))?;
            if n == 0 {
                break;
            }
            if md5_list { md5.update(&buffer[..n]) } else { sha.update(&buffer[..n]) }
        }
        let digest = if md5_list { md5.finalize().to_vec() } else { sha.finalize().to_vec() };
        let got: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        if got != *sum {
            fs::remove_file(&archive)?;
            return Err(Error::Checksum);
        }
    }

    let workspace = library.builds().join(format!("{UNPACKING}{id}"));
    let _ = fs::remove_dir_all(&workspace);
    fs::create_dir_all(&workspace)?;
    let result = unpack(&archive, &workspace, cancel, progress).and_then(|unpacked| {
        cancel.check()?;
        // A fork names the Blender version it is made from only in its data folder.
        let version = match build.fork {
            Fork::Blender => build.version,
            _ => library::data_version(&unpacked).ok_or_else(|| Error::NotBlender(build.file_name().into()))?,
        };
        put_in_place(library, &id, &unpacked, &place)?;
        let installed = InstalledBuild {
            id: id.clone(),
            channel: build.channel,
            version,
            fork: build.fork,
            label: build.label.clone(),
            cycle: build.cycle.clone(),
            branch: build.branch.clone(),
            hash: build.hash.clone(),
            date: build.date.or_else(|| Some(library::now())),
            verified: sum.is_some(),
            external: None,
            folder: place.clone(),
        };
        library.save(&installed)?;
        Ok(installed)
    });
    let _ = fs::remove_dir_all(&workspace);
    // A cancel while unpacking keeps the archive, so trying again is quick.
    if !matches!(result, Err(Error::Cancelled)) {
        let _ = fs::remove_file(&archive);
    }
    result
}

/// Finds a file's value in text like `<64 hex digits>  blender-5.3.1-linux-x64.tar.xz`, or in the
/// older `MD5 (blender-2.49b-linux-glibc236-py26-x86_64.tar.bz2) = <32 hex digits>`.
/// The checksum from a list on blender.org or a mirror that did not give the file. `None` when the
/// list does not exist there (older releases have none).
fn listed_sum(sources: &Sources, listed: &str, file: &str, name: &str) -> Result<Option<String>> {
    let mut missing = false;
    let mut first_error = None;
    for url in sources.checksum_copies(listed, file) {
        match fetch::text(&sources.agent, &url) {
            Ok(list) => {
                return find_sum(&list, name).map(Some).ok_or_else(|| Error::Format("no checksum for file".into()));
            }
            Err(Error::Server(404)) => missing = true,
            Err(e) => {
                first_error.get_or_insert(e);
            }
        }
    }
    match first_error {
        // One server that has no list and none that failed: there is none.
        None if missing => Ok(None),
        e => Err(e.unwrap_or(Error::Blocked)),
    }
}

fn find_sum(list: &str, name: &str) -> Option<String> {
    let value = |s: &str| {
        (matches!(s.len(), 32 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())).then(|| s.to_ascii_lowercase())
    };
    list.lines().find_map(|line| {
        if let Some((left, sum)) = line.split_once(") = ") {
            let file = left.split_once(" (")?.1;
            return if file == name { value(sum.trim()) } else { None };
        }
        let mut words = line.split_whitespace();
        let (sum, file) = (words.next()?, words.next()?);
        if file.trim_start_matches('*') == name { value(sum) } else { None }
    })
}

/// Unpacks into `workspace` and returns the folder that holds the `blender` program.
fn unpack(archive: &Path, workspace: &Path, cancel: &Cancel, progress: &dyn Fn(Progress)) -> Result<PathBuf> {
    let file = Watched::open(archive, cancel, |s| progress(Progress::Unpacking(s)))?;
    let name = archive.to_string_lossy();
    let name = name.trim_end_matches(".part");
    let reader: Box<dyn Read + '_> = if name.ends_with(".gz") {
        Box::new(flate2::read::GzDecoder::new(file))
    } else if name.ends_with(".bz2") {
        // Releases before 2.82 came packed this way.
        Box::new(bzip2::read::MultiBzDecoder::new(file))
    } else {
        Box::new(liblzma::read::XzDecoder::new(file))
    };
    let mut tar = tar::Archive::new(reader);
    tar.set_preserve_permissions(true);
    let cancelled = |e: io::Error| if cancel.is_cancelled() { Error::Cancelled } else { Error::Io(e) };
    for entry in tar.entries()? {
        // `unpack_in` refuses paths that lead outside the folder.
        entry.map_err(cancelled)?.unpack_in(workspace).map_err(cancelled)?;
    }
    let mut folders = vec![workspace.to_owned()];
    folders.extend(fs::read_dir(workspace)?.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
    folders
        .into_iter()
        .find(|f| PROGRAMS.iter().any(|p| library::is_program(&f.join(p))))
        .ok_or_else(|| Error::NotBlender(archive.display().to_string()))
}

fn put_in_place(library: &Library, id: &str, unpacked: &Path, place: &Path) -> Result<()> {
    let old = library.builds().join(format!("{OLD}{id}"));
    let replacing = place.exists();
    if replacing {
        if library::is_running(place) {
            return Err(Error::InUse);
        }
        let _ = fs::remove_dir_all(&old);
        fs::rename(place, &old)?;
    }
    if let Err(e) = fs::rename(unpacked, place) {
        if replacing {
            fs::rename(&old, place)?;
        }
        return Err(e.into());
    }
    if replacing {
        let _ = fs::remove_dir_all(&old);
    }
    Ok(())
}

/// A file that reports how far it has been read and stops when cancelled.
struct Watched<'a, F: Fn(f64)> {
    file: File,
    read: u64,
    size: u64,
    cancel: &'a Cancel,
    report: F,
    shown: Cell<Instant>,
}

impl<'a, F: Fn(f64)> Watched<'a, F> {
    fn open(path: &Path, cancel: &'a Cancel, report: F) -> Result<Self> {
        let file = File::open(path)?;
        let size = file.metadata()?.len().max(1);
        report(0.0);
        Ok(Self { file, read: 0, size, cancel, report, shown: Cell::new(Instant::now()) })
    }

    fn explain(&self, e: io::Error) -> Error {
        if self.cancel.is_cancelled() { Error::Cancelled } else { Error::Io(e) }
    }
}

impl<F: Fn(f64)> Read for Watched<'_, F> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.cancel.is_cancelled() {
            return Err(io::Error::other("cancelled"));
        }
        let n = self.file.read(buffer)?;
        self.read += n as u64;
        if self.shown.get().elapsed() > Duration::from_millis(100) {
            self.shown.set(Instant::now());
            (self.report)(self.read as f64 / self.size as f64);
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::find_sum;

    #[test]
    fn checksum_lists() {
        let a = "a".repeat(64);
        let list = format!(
            "{}  blender-5.3.1-windows-x64.zip\n{}  blender-5.3.1-linux-x64.tar.xz\n",
            "b".repeat(64),
            a.to_uppercase()
        );
        assert_eq!(find_sum(&list, "blender-5.3.1-linux-x64.tar.xz"), Some(a));
        assert_eq!(find_sum(&list, "blender-5.3.0-linux-x64.tar.xz"), None);
    }
}
