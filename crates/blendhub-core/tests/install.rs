//! Runs the whole path from list to installed build against a small local server.

mod common;

use blendhub_core::*;
use common::Server;
use std::{fs, os::unix::fs::PermissionsExt, path::Path, sync::Mutex, thread, time::Duration};

/// An archive shaped like Blender's, with a script in place of the program.
fn archive(version: &str, program: bool) -> Vec<u8> {
    let mut tar = tar::Builder::new(liblzma::write::XzEncoder::new(Vec::new(), 1));
    let mut add = |name: &str, data: &[u8], mode| {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(mode);
        h.set_cksum();
        tar.append_data(&mut h, format!("blender-{version}-linux-x64/{name}"), data).unwrap();
    };
    if program {
        add("blender", format!("#!/bin/sh\necho 'Blender {version}'\n").as_bytes(), 0o755);
    }
    // Does not compress, so that the archive has some size.
    let mut x = 1u32;
    let noise: Vec<u8> = (0..400_000)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect();
    add("lib/data.bin", &noise, 0o644);
    tar.into_inner().unwrap().finish().unwrap()
}

/// An archive shaped like Blender 2.79b's: packed with bzip2, under a name with the C library in it.
fn old_archive() -> Vec<u8> {
    let mut tar = tar::Builder::new(bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast()));
    let script = b"#!/bin/sh\necho 'Blender 2.79 (sub 0)'\n";
    let mut h = tar::Header::new_gnu();
    h.set_size(script.len() as u64);
    h.set_mode(0o755);
    h.set_cksum();
    tar.append_data(&mut h, "blender-2.79b-linux-glibc219-x86_64/blender", &script[..]).unwrap();
    tar.into_inner().unwrap().finish().unwrap()
}

fn md5(data: &[u8]) -> String {
    use md5::{Digest, Md5};
    Md5::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

fn sha(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

fn release(server: &Server, version: &str, data: &[u8], sum: &str) {
    let series = version.rsplit_once('.').unwrap().0;
    let file = format!("blender-{version}-linux-x64.tar.xz");
    server.put("/release/", format!("<a href=\"Blender{series}/\">Blender{series}/</a>  08-Dec-2026 10:11   -\n"));
    server.put(
        &format!("/release/Blender{series}/"),
        format!(
            "<a href=\"{file}\">{file}</a>  08-Dec-2026 09:12  {}\n\
             <a href=\"blender-{version}.sha256\">blender-{version}.sha256</a>  08-Dec-2026 09:12  90\n",
            data.len()
        ),
    );
    server.put(&format!("/release/Blender{series}/{file}"), data);
    server.put(&format!("/release/Blender{series}/blender-{version}.sha256"), format!("{sum}  {file}\n"));
}

fn daily(server: &Server, hash: &str, data: &[u8]) {
    let path = format!("/download/daily/blender-5.4.0-alpha+main.{hash}-linux.x86_64-release.tar.xz");
    server.put(&path, data);
    server.put(
        "/download/daily/?format=json&v=2",
        format!(
            r#"[{{"url":"{}{path}","version":"5.4.0","branch":"main","patch":"","hash":"{hash}","platform":"linux",
            "architecture":"x86_64","release_cycle":"alpha","checksum":"{}","file_mtime":1797500000,"file_size":{}}}]"#,
            server.url,
            sha(data).to_uppercase(),
            data.len()
        ),
    );
}

fn sources(server: &Server, cache: Option<&Path>) -> Sources {
    Sources::at(&format!("{}/release/", server.url), &format!("{}/download/", server.url), cache.map(Into::into))
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    v.sort();
    v
}

#[test]
fn release_is_listed_downloaded_checked_and_unpacked() {
    let (server, dir) = (Server::new(), tempfile::tempdir().unwrap());
    let data = archive("5.3.1", true);
    release(&server, "5.3.1", &data, &sha(&data));
    let (s, lib) = (sources(&server, None), Library::new(dir.path()));
    let build = s.releases().unwrap().remove(0);
    let steps = Mutex::new(Vec::new());
    let done = install(&s, &lib, &build, &Cancel::default(), &|p| steps.lock().unwrap().push(p)).unwrap();
    assert!(done.verified);
    assert_eq!(lib.list(), vec![done.clone()]);
    assert!(!done.is_missing());
    assert_eq!(names(&dir.path().join("Builds")), ["5.3.1", "5.3.1.json"]);
    assert!(names(&dir.path().join(".downloads")).is_empty());
    let steps = steps.into_inner().unwrap();
    assert!(steps.contains(&Progress::Downloading { done: data.len() as u64, total: Some(data.len() as u64) }));
    assert!(steps.contains(&Progress::Unpacking(0.0)));
}

#[test]
fn broken_connection_continues_where_it_stopped() {
    let (server, dir) = (Server::new(), tempfile::tempdir().unwrap());
    let data = archive("5.3.1", true);
    release(&server, "5.3.1", &data, &sha(&data));
    server.state.lock().unwrap().cut = Some((100_000, 2));
    let (s, lib) = (sources(&server, None), Library::new(dir.path()));
    let build = s.releases().unwrap().remove(0);
    install(&s, &lib, &build, &Cancel::default(), &|_| {}).unwrap();
    let tries = server.requests(".tar.xz");
    assert_eq!(tries.len(), 3);
    assert!(
        tries[0].ends_with("from 0") && tries[1].ends_with("from 100000") && tries[2].ends_with("from 200000"),
        "{tries:?}"
    );
}

#[test]
fn cancelled_download_is_kept_and_continues() {
    let (server, dir) = (Server::new(), tempfile::tempdir().unwrap());
    let data = archive("5.3.1", true);
    release(&server, "5.3.1", &data, &sha(&data));
    server.state.lock().unwrap().slow = true;
    let (s, lib) = (sources(&server, None), Library::new(dir.path()));
    let build = s.releases().unwrap().remove(0);
    let cancel = Cancel::default();
    let r = install(&s, &lib, &build, &cancel, &|p| {
        if matches!(p, Progress::Downloading { done, .. } if done > 50_000) {
            cancel.cancel();
        }
    });
    assert!(matches!(r, Err(Error::Cancelled)), "{r:?}");
    assert!(lib.list().is_empty());
    server.state.lock().unwrap().slow = false;
    install(&s, &lib, &build, &Cancel::default(), &|_| {}).unwrap();
    assert!(!server.requests(".tar.xz")[1].ends_with("from 0"));
}

#[test]
fn damaged_download_is_refused_and_removed() {
    let (server, dir) = (Server::new(), tempfile::tempdir().unwrap());
    let data = archive("5.3.1", true);
    release(&server, "5.3.1", &data, &"0".repeat(64));
    let (s, lib) = (sources(&server, None), Library::new(dir.path()));
    let build = s.releases().unwrap().remove(0);
    assert!(matches!(install(&s, &lib, &build, &Cancel::default(), &|_| {}), Err(Error::Checksum)));
    assert!(lib.list().is_empty() && names(&dir.path().join(".downloads")).is_empty());
}

#[test]
fn archive_without_blender_leaves_nothing() {
    let (server, dir) = (Server::new(), tempfile::tempdir().unwrap());
    let data = archive("5.3.1", false);
    release(&server, "5.3.1", &data, &sha(&data));
    let (s, lib) = (sources(&server, None), Library::new(dir.path()));
    let build = s.releases().unwrap().remove(0);
    assert!(matches!(install(&s, &lib, &build, &Cancel::default(), &|_| {}), Err(Error::NotBlender(_))));
    assert!(names(&dir.path().join("Builds")).is_empty());
}

#[test]
fn newer_daily_replaces_the_older_one_in_place() {
    let (server, dir) = (Server::new(), tempfile::tempdir().unwrap());
    let (s, lib) = (sources(&server, None), Library::new(dir.path()));
    for hash in ["aaaaaaaaaaaa", "bbbbbbbbbbbb"] {
        daily(&server, hash, &archive("5.4.0", true));
        let build = s.daily().unwrap().remove(0);
        install(&s, &lib, &build, &Cancel::default(), &|_| {}).unwrap();
    }
    let list = lib.list();
    assert_eq!(list.len(), 1);
    assert_eq!((list[0].id.as_str(), list[0].hash.as_deref()), ("daily-main", Some("bbbbbbbbbbbb")));
    assert_eq!(names(&dir.path().join("Builds")), ["daily-main", "daily-main.json"]);
}

#[test]
fn running_build_is_not_replaced() {
    let (server, dir) = (Server::new(), tempfile::tempdir().unwrap());
    let (s, lib) = (sources(&server, None), Library::new(dir.path()));
    daily(&server, "aaaaaaaaaaaa", &archive("5.4.0", true));
    let build = s.daily().unwrap().remove(0);
    let done = install(&s, &lib, &build, &Cancel::default(), &|_| {}).unwrap();
    let sleeper = done.folder.join("sleeper");
    fs::copy("/bin/sleep", &sleeper).unwrap();
    let mut child = std::process::Command::new(&sleeper).arg("30").spawn().unwrap();
    thread::sleep(Duration::from_millis(100));
    let r = install(&s, &lib, &build, &Cancel::default(), &|_| {});
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(matches!(r, Err(Error::InUse)), "{r:?}");
    assert!(!is_running(&done.folder));
}

#[test]
fn unchanged_release_folders_are_not_read_again() {
    let (server, cache) = (Server::new(), tempfile::tempdir().unwrap());
    let data = archive("5.2.6", true);
    release(&server, "5.2.6", &data, &sha(&data));
    let s = sources(&server, Some(cache.path()));
    let first = s.releases().unwrap();
    assert_eq!(first[0].channel, Channel::Lts);
    assert_eq!(s.releases().unwrap(), first);
    assert_eq!(server.requests("/release/Blender5.2/").len(), 1);
}

#[test]
fn browser_check_is_recognised() {
    let server = Server::new();
    server.put("/release/", "<title>Just a moment...</title>");
    assert!(matches!(sources(&server, None).releases(), Err(Error::Blocked)));
}

/// A mirror's copy of the release folders, written as ftp.nluug.nl writes them.
fn mirror(server: &Server, base: &str, version: &str, data: &[u8], sum: &str) {
    let series = version.rsplit_once('.').unwrap().0;
    let file = format!("blender-{version}-linux-x64.tar.xz");
    let row = |name: &str, size: &str| {
        format!(
            r#"<tr><td class="link"><a href="{name}" title="{name}">{name}</a></td><td class="size">{size}</td><td class="date">2026-Dec-08 10:06</td></tr>"#
        )
    };
    server.put(&format!("{base}/"), row(&format!("Blender{series}/"), "-"));
    server.put(
        &format!("{base}/Blender{series}/"),
        [row(&file, "1.2 KiB"), row(&format!("blender-{version}.sha256"), "90 B")].join("\n"),
    );
    server.put(&format!("{base}/Blender{series}/{file}"), data);
    server.put(&format!("{base}/Blender{series}/blender-{version}.sha256"), format!("{sum}  {file}\n"));
}

#[test]
fn blocked_blender_org_falls_back_to_mirrors() {
    let (server, dir) = (Server::new(), tempfile::tempdir().unwrap());
    let library = Library::new(dir.path().join("lib"));
    let data = archive("5.3.1", true);
    release(&server, "5.3.1", &data, &sha(&data));
    server.block("/release/");
    mirror(&server, "/one", "5.3.1", &data, &sha(&data));
    mirror(&server, "/two", "5.3.1", &data, &sha(&data));
    let mut sources = sources(&server, None);
    sources.add_release_mirror(&format!("{}/one", server.url));
    sources.add_release_mirror(&format!("{}/two", server.url));

    let list = sources.releases().unwrap();
    assert_eq!((list.len(), list[0].version), (1, Version::new(5, 3, 1)));
    assert!(list[0].url.contains("/one/"), "{}", list[0].url);
    assert_eq!(list[0].size, Some(1228));
    let b = install(&sources, &library, &list[0], &Cancel::default(), &|_| {}).unwrap();
    assert!(b.verified);
    // The file from the first mirror, its checksum from the second: blender.org refused both.
    assert_eq!(server.requests("/one/Blender5.3/blender-5.3.1-linux-x64.tar.xz").len(), 1);
    assert_eq!(server.requests("/two/Blender5.3/blender-5.3.1.sha256").len(), 1);
    assert!(server.requests("/one/Blender5.3/blender-5.3.1.sha256").is_empty());

    // A mirror whose checksum list disagrees with the file is not believed.
    let (server, dir) = (Server::new(), tempfile::tempdir().unwrap());
    let library = Library::new(dir.path().join("lib"));
    server.block("/release/");
    let changed = archive("5.3.1", false);
    mirror(&server, "/one", "5.3.1", &changed, &sha(&changed));
    mirror(&server, "/two", "5.3.1", &data, &sha(&data));
    let mut sources = self::sources(&server, None);
    sources.add_release_mirror(&format!("{}/one", server.url));
    sources.add_release_mirror(&format!("{}/two", server.url));
    let list = sources.releases().unwrap();
    assert!(matches!(install(&sources, &library, &list[0], &Cancel::default(), &|_| {}), Err(Error::Checksum)));

    // Every server refusing still says why.
    let server = Server::new();
    server.block("/");
    let mut sources = self::sources(&server, None);
    sources.add_release_mirror(&format!("{}/one", server.url));
    assert!(matches!(sources.releases(), Err(Error::Blocked)));
}

#[test]
fn existing_blender_is_added_without_moving_it() {
    let dir = tempfile::tempdir().unwrap();
    let (there, lib) = (dir.path().join("mine"), Library::new(dir.path().join("library")));
    fs::create_dir(&there).unwrap();
    assert!(matches!(lib.add_existing(&there), Err(Error::NotBlender(_))));
    let program = there.join("blender");
    fs::write(&program, "#!/bin/sh\necho 'Blender 4.5.18 LTS'\necho '\tbuild hash: 4b433dc91dcc'\n").unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let b = lib.add_existing(&there).unwrap();
    assert_eq!((b.version, b.channel, b.hash.as_deref()), (Version::new(4, 5, 18), Channel::Lts, Some("4b433dc91dcc")));
    assert_eq!(lib.add_existing(&there).unwrap().id, b.id);
    assert_eq!(lib.list().len(), 1);
    lib.forget(&b).unwrap();
    assert!(lib.list().is_empty() && program.exists());
}

#[test]
fn interrupted_update_is_repaired() {
    let dir = tempfile::tempdir().unwrap();
    let builds = dir.path().join("Builds");
    fs::create_dir_all(builds.join(".old-daily-main")).unwrap();
    fs::create_dir_all(builds.join(".unpacking-5.3.1/x")).unwrap();
    Library::new(dir.path()).recover();
    assert_eq!(names(&builds), ["daily-main"]);
}

/// An archive shaped like a fork's: its own program name and a data folder named after Blender's version.
fn fork_archive(top: &str, files: &[(&str, &str, u32)], gz: bool) -> Vec<u8> {
    let mut entries = Vec::new();
    for (name, text, mode) in files {
        let mut h = tar::Header::new_gnu();
        h.set_size(text.len() as u64);
        h.set_mode(*mode);
        h.set_cksum();
        entries.push((h, format!("{top}/{name}"), text.as_bytes().to_vec()));
    }
    if gz {
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
        for (mut h, p, d) in entries {
            tar.append_data(&mut h, p, d.as_slice()).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    } else {
        let mut tar = tar::Builder::new(liblzma::write::XzEncoder::new(Vec::new(), 1));
        for (mut h, p, d) in entries {
            tar.append_data(&mut h, p, d.as_slice()).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }
}

#[test]
fn forks_are_listed_and_installed() {
    let (server, dir) = (Server::new(), tempfile::tempdir().unwrap());
    let library = Library::new(dir.path().join("lib"));
    let bfa = fork_archive(
        "Bforartists-5.3.0-Linux",
        &[("bforartists", "#!/bin/sh\necho 'Bforartists 5.3.0'\n", 0o755), ("5.4/datafiles/x", "x", 0o644)],
        false,
    );
    let weekly = fork_archive(
        "upbge-0.54-alpha-linux-x86_64-2026-12-13",
        &[
            ("blender", "#!/bin/sh\necho 'Blender 5.1.0 Alpha'\n", 0o755),
            ("blenderplayer", "#!/bin/sh\n", 0o755),
            ("5.1/datafiles/x", "x", 0o644),
        ],
        true,
    );
    let u = &server.url;
    server.put("/gh/bfa.tar.xz", bfa.clone());
    server.put("/gh/upbge-0.54-alpha-linux-x86_64-2026-12-13.tar.gz", weekly.clone());
    server.put(
        "/api/repos/Bforartists/Bforartists/releases?per_page=100",
        format!(
            r#"[{{"tag_name":"v5.3.0","prerelease":false,"published_at":"2026-11-25T04:00:00Z","assets":[{{"name":"Bforartists-5.3.0-Linux.tar.xz","size":{},"browser_download_url":"{u}/gh/bfa.tar.xz","digest":"sha256:{}"}}]}}]"#,
            bfa.len(),
            sha(&bfa)
        ),
    );
    server.put(
        "/api/repos/UPBGE/upbge/releases?per_page=100",
        format!(
            r#"[{{"tag_name":"weekly-build-114","prerelease":true,"published_at":"2026-12-13T04:00:00Z","assets":[{{"name":"upbge-0.54-alpha-linux-x86_64-2026-12-13.tar.gz","size":{},"browser_download_url":"{u}/gh/upbge-0.54-alpha-linux-x86_64-2026-12-13.tar.gz"}}]}}]"#,
            weekly.len()
        ),
    );
    let mut sources = sources(&server, None);
    sources.set_github(&format!("{u}/api"));
    let cancel = Cancel::default();

    let list = sources.forks(Fork::Bforartists).unwrap();
    let b = install(&sources, &library, &list[0], &cancel, &|_| {}).unwrap();
    assert_eq!(
        (b.id.as_str(), b.title(), b.number(), b.badge()),
        ("bforartists-5.3.0", "Bforartists 5.3.0".into(), "5.3".into(), "Bforartists".into())
    );
    assert_eq!((b.fork, b.version, b.verified), (Fork::Bforartists, Version::new(5, 4, 0), true));
    assert!(b.program().ends_with("bforartists") && !b.is_missing());

    let list = sources.forks(Fork::Upbge).unwrap();
    let w = install(&sources, &library, &list[0], &cancel, &|_| {}).unwrap();
    assert_eq!(
        (w.id.as_str(), w.title(), w.number(), w.badge()),
        ("upbge-weekly", "UPBGE Weekly".into(), "0.54".into(), "UPBGE Weekly".into())
    );
    assert_eq!((w.fork, w.version, w.verified, w.channel), (Fork::Upbge, Version::new(5, 1, 0), false, Channel::Daily));

    // Read back from disk, they are the same.
    let listed = library.list();
    assert!(listed.contains(&b) && listed.contains(&w), "{listed:?}");

    // One found on the computer is recognised too.
    let other = dir.path().join("Bforartists-5.3.0-Linux");
    fs::create_dir_all(other.join("5.4")).unwrap();
    fs::write(other.join("bforartists"), "#!/bin/sh\necho 'Bforartists 5.3.0'\n").unwrap();
    fs::set_permissions(other.join("bforartists"), fs::Permissions::from_mode(0o755)).unwrap();
    let e = library.add_existing(&other).unwrap();
    assert_eq!((e.fork, e.version, e.label.as_str()), (Fork::Bforartists, Version::new(5, 4, 0), "5.3.0"));
}

#[test]
fn old_release_with_letter_bzip2_and_md5_list() {
    let (server, dir) = (Server::new(), tempfile::tempdir().unwrap());
    let data = old_archive();
    let file = "blender-2.79b-linux-glibc219-x86_64.tar.bz2";
    server.put("/release/", "<a href=\"Blender2.79/\">Blender2.79/</a>  22-Mar-2018 14:00   -\n");
    server.put(
        "/release/Blender2.79/",
        format!(
            "<a href=\"blender-2.79b-linux-glibc219-i686.tar.bz2\">x</a>  22-Mar-2018 14:00  9\n\
             <a href=\"{file}\">{file}</a>  22-Mar-2018 14:00  {}\n\
             <a href=\"release279b.md5\">release279b.md5</a>  22-Mar-2018 14:00  90\n",
            data.len()
        ),
    );
    server.put(&format!("/release/Blender2.79/{file}"), &data[..]);
    server.put("/release/Blender2.79/release279b.md5", format!("{}  {file}\n", md5(&data)));
    let (s, lib) = (sources(&server, None), Library::new(dir.path()));
    let build = s.releases().unwrap().remove(0);
    assert_eq!((build.version.to_string(), build.title()), ("2.79b".into(), "Blender 2.79".into()));
    assert!(build.version.is_vintage());
    let done = install(&s, &lib, &build, &Cancel::default(), &|_| {}).unwrap();
    assert!(done.verified);
    assert_eq!(names(&dir.path().join("Builds")), ["2.79b", "2.79b.json"]);

    // The older way of writing MD5 lists, and a value that does not match
    server.put("/release/Blender2.79/release279b.md5", format!("MD5 ({file}) = {}\n", "0".repeat(32)));
    let again = Library::new(dir.path().join("again"));
    assert!(matches!(install(&s, &again, &build, &Cancel::default(), &|_| {}), Err(Error::Checksum)));
}
