//! The resource library, and changes to instances.
//!
//! Tests that need Blender itself only run when `TEST_BLENDER` names a folder with one:
//!
//! ```sh
//! TEST_BLENDER=~/Blender/Builds/5.3.1 cargo test -p blendhub-core --test resources
//! ```

mod common;

use blendhub_core::*;
use common::{Server, add};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{Cursor, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};

struct Setup {
    _dir: tempfile::TempDir,
    root: PathBuf,
    library: Library,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    Setup { library: Library::new(root.join("library")), root, _dir: dir }
}

impl Setup {
    /// A script in place of Blender. `$last` is the answer file.
    fn fake(&self, script: &str) -> InstalledBuild {
        let folder = self.root.join("fake");
        fs::create_dir_all(&folder).unwrap();
        let text = format!(
            "#!/bin/sh\n[ \"$1\" = --version ] && echo 'Blender 5.3.1' && exit\nfor last; do T=$P; P=$last; done\nS=$BLENDER_USER_RESOURCES\n{script}\n"
        );
        fs::write(folder.join("blender"), text).unwrap();
        fs::set_permissions(folder.join("blender"), fs::Permissions::from_mode(0o755)).unwrap();
        add(&self.library, &folder)
    }

    fn file(&self, name: &str, data: &[u8]) -> PathBuf {
        fs::write(self.root.join(name), data).unwrap();
        self.root.join(name)
    }
}

const CODE: &str = "import bpy
CODE = '@V'
class P(bpy.types.AddonPreferences):
    bl_idname = __package__ or __name__
    level: bpy.props.IntProperty(default=1)
def register(): bpy.utils.register_class(P)
def unregister(): bpy.utils.unregister_class(P)
";

fn zip(files: &[(&str, &str)]) -> Vec<u8> {
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in files {
        z.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(text.as_bytes()).unwrap();
    }
    z.finish().unwrap().into_inner()
}

fn manifest(id: &str, version: &str) -> String {
    format!(
        "schema_version = \"1.0.0\"\nid = \"{id}\"\nversion = \"{version}\"\nname = \"{id} name\"\ntagline = \"Test\"\nmaintainer = \"Me\"\ntype = \"add-on\"\nblender_version_min = \"4.2.0\"\nlicense = [\"SPDX:GPL-3.0-or-later\"]\n"
    )
}

fn extension(id: &str, version: &str) -> Vec<u8> {
    zip(&[("blender_manifest.toml", &manifest(id, version)), ("__init__.py", &CODE.replace("@V", version))])
}

fn legacy(version: &str) -> Vec<u8> {
    let tuple = version.replace('.', ", ");
    let info =
        format!("bl_info = {{'name': 'Old One', 'version': ({tuple}), 'blender': (3, 0, 0), 'category': 'X'}}\n");
    zip(&[("old_one/__init__.py", &(info + &CODE.replace("@V", version)))])
}

fn key(s: &str) -> Key {
    Key::try_from(s.to_owned()).unwrap()
}

fn install(k: &str, version: &str) -> Change {
    Change::Install { key: key(k), version: version.into() }
}

#[test]
fn keys_cannot_leave_the_library() {
    for bad in ["", "a", "../x/y", "a/../b", "a/b/c", "a/", "/b", "a/.b", "blender_org/a-b"] {
        assert!(Key::try_from(bad.to_owned()).is_err(), "{bad}");
    }
    assert!(Key::try_from("legacy/a-b".to_owned()).is_ok());
}

#[test]
fn files_and_folders_are_added_and_watched() {
    let s = setup();
    let zip = s.file("demo.zip", &extension("demo", "1.0.0"));
    let (k, v) = s.library.add_local(&zip).unwrap();
    assert_eq!((k.to_string(), v.package.version), ("user_default/demo".into(), "1.0.0".into()));
    let (k, _) = s.library.add_local(&s.file("old.zip", &legacy("1.2.0"))).unwrap();
    assert_eq!(k.to_string(), "legacy/old_one");

    // A folder that someone works on, without caches and earlier zips.
    let work = s.root.join("work");
    fs::create_dir_all(work.join("__pycache__")).unwrap();
    fs::create_dir_all(work.join("parts")).unwrap();
    for (name, text) in [
        ("blender_manifest.toml", manifest("work", "0.1.0").as_str()),
        ("__init__.py", "x"),
        ("parts/a.py", "y"),
        ("__pycache__/a.pyc", "z"),
        ("work-0.1.0.zip", "z"),
    ] {
        fs::write(work.join(name), text).unwrap();
    }
    s.library.add_local(&work).unwrap();
    let file = fs::File::open(s.library.resource_folder(&key("user_default/work")).join("0.1.0.zip")).unwrap();
    let mut names: Vec<_> = zip::ZipArchive::new(file).unwrap().file_names().map(str::to_owned).collect();
    names.sort();
    assert_eq!(names, ["__init__.py", "blender_manifest.toml", "parts/a.py"]);

    assert!(s.library.check_origins().is_empty());
    fs::write(work.join("blender_manifest.toml"), manifest("work", "0.2.0")).unwrap();
    s.file("demo.zip", &extension("other", "9.0.0"));
    let found = s.library.check_origins();
    assert_eq!(found.len(), 1, "another add-on in the same place is not an update");
    let versions: Vec<_> = s
        .library
        .resource(&key("user_default/work"))
        .unwrap()
        .versions
        .into_iter()
        .map(|v| v.package.version)
        .collect();
    assert_eq!(versions, ["0.2.0", "0.1.0"]);

    for (name, data) in [("no.zip", b"nothing".to_vec()), ("empty.zip", zip_of_text()), ("no.py", b"print(1)".to_vec())]
    {
        assert!(matches!(s.library.add_local(&s.file(name, &data)), Err(Error::NotPackage(_))), "{name}");
    }
    assert_eq!(s.library.resources().len(), 3);
}

fn zip_of_text() -> Vec<u8> {
    zip(&[("readme.txt", "hi")])
}

#[test]
fn downloads_are_checked() {
    let s = setup();
    let server = Server::new();
    let data = extension("demo", "1.0.0");
    let hash: String = Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect();
    let list = |hash: &str| {
        format!(
            r#"{{"version":"v1","blocklist":[],"data":[{{"id":"demo","name":"Demo","version":"1.0.0","type":"add-on","tagline":"","archive_url":"{}/demo.zip","archive_hash":"sha256:{hash}","archive_size":1,"blender_version_min":"4.2.0"}}]}}"#,
            server.url
        )
    };
    let platform = if cfg!(target_arch = "aarch64") { "linux-arm64" } else { "linux-x64" };
    let path = format!("/api/v1/extensions/?platform={platform}&blender_version=5.3.1");
    server.put(&path, list(&hash));
    server.put("/demo.zip", data);
    let mut sources = Sources::at(&server.url, &server.url, Some(s.root.join("cache")));
    sources.set_extensions(&server.url);
    let blender = Some(Version::new(5, 3, 1));
    let official = Repository::official(&sources);
    assert!(sources.saved_extensions(blender).is_none());
    let found = sources.extensions(blender).unwrap();
    assert_eq!(sources.saved_extensions(blender).unwrap().0, found);
    let stored =
        s.library.download_extension(&sources, &official, None, &found[0], &Cancel::default(), &|_, _| {}).unwrap();
    assert_eq!(stored.hash, hash);
    s.library.download_extension(&sources, &official, None, &found[0], &Cancel::default(), &|_, _| {}).unwrap();
    assert_eq!(server.requests("demo.zip").len(), 1, "a known file is not downloaded again");

    server.put(&path, list(&"0".repeat(64)));
    let wrong = sources.extensions(blender).unwrap();
    let r = s.library.download_extension(&sources, &official, None, &wrong[0], &Cancel::default(), &|_, _| {});
    assert!(matches!(r, Err(Error::Checksum)));
    assert_eq!(s.library.resource(&key("blender_org/demo")).unwrap().versions[0].hash, hash);
}

#[test]
fn repositories_with_tokens() {
    let s = setup();
    let (shop, other) = (Server::new(), Server::new());
    shop.state.lock().unwrap().token = Some(("/shop/".into(), "secret".into()));
    let mine = extension("bought", "2.0.0");
    let hash: String = Sha256::digest(&mine).iter().map(|b| format!("{b:02x}")).collect();
    let entry = |id: &str, url: &str| {
        format!(
            r#"{{"id":"{id}","name":"{id}","version":"2.0.0","type":"add-on","tagline":"","archive_url":"{url}","archive_hash":"sha256:{hash}","archive_size":1,"blender_version_min":"4.2.0"}}"#
        )
    };
    let list = format!(
        r#"{{"version":"v1","data":[{},{}]}}"#,
        entry("bought", "./files/bought.zip"),
        entry("elsewhere", &format!("{}/e.zip", other.url))
    );
    let platform = if cfg!(target_arch = "aarch64") { "linux-arm64" } else { "linux-x64" };
    shop.put(&format!("/shop/r/?key=7&platform={platform}&blender_version=5.3.1"), list);
    shop.put("/shop/r/files/bought.zip", mine.clone());
    other.put("/e.zip", mine);
    let sources = Sources::at(&shop.url, &shop.url, None);
    let repo = Repository {
        module: Repository::module_for("Superhive", &[]),
        name: "Superhive".into(),
        url: format!("{}/shop/r/?key=7", shop.url),
        token: true,
    };
    let blender = Some(Version::new(5, 3, 1));
    assert!(matches!(sources.catalog(&repo, None, blender), Err(Error::Server(401))));
    assert!(matches!(sources.catalog(&repo, Some("wrong"), blender), Err(Error::Server(401))));
    let found = sources.catalog(&repo, Some("secret"), blender).unwrap();
    assert_eq!(found[0].url, format!("{}/shop/r/files/bought.zip", shop.url));
    assert_eq!(found[0].repo, "superhive");
    for l in &found {
        let stored = s.library.download_extension(&sources, &repo, Some("secret"), l, &Cancel::default(), &|_, _| {});
        assert!(stored.is_ok(), "{stored:?}");
    }
    // Plain http to another site is not trusted at all. Over https it would get no token.
    assert_eq!(found.len(), 1);
    assert!(other.requests("e.zip").is_empty());
    assert_eq!(shop.requests("bought.zip"), ["/shop/r/files/bought.zip from 0 with token"]);
    assert!(s.library.resource(&key("superhive/bought")).is_some());

    s.library.save_repositories(std::slice::from_ref(&repo)).unwrap();
    assert_eq!(s.library.repositories(), [repo]);
}

#[test]
fn a_crash_changes_nothing() {
    let s = setup();
    // Destroys things and stops before it is done.
    let b = s.fake("grep -q demo \"$T\" && rm -rf $S/extensions/user_default/demo; rm -rf $S/extensions/.local; echo broken > $S/config/userpref.blend; exit 11");
    let i = s.library.create_instance("One", Color::Blue, &b, Start::Fresh).unwrap();
    let settings = i.folder.join("settings");
    let demo = settings.join("extensions/user_default/demo");
    for (file, text) in [
        (settings.join("config/userpref.blend"), "fine"),
        (demo.join("blender_manifest.toml"), &manifest("demo", "1.0.0")),
        (demo.join("parts/data.txt"), "data"),
        (settings.join("extensions/.local/lib/x.py"), "wheel"),
    ] {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    s.library.add_local(&s.file("demo.zip", &extension("demo", "1.1.0"))).unwrap();
    s.library.add_local(&s.file("new.zip", &extension("new", "1.0.0"))).unwrap();
    let out = s
        .library
        .apply(&i, &b, &[install("user_default/demo", "1.1.0"), install("user_default/new", "1.0.0")])
        .unwrap();
    assert!(out.iter().all(|o| matches!(&o.result, Err(Error::Change(m)) if m.contains("stopped"))), "{out:?}");
    assert_eq!(fs::read_to_string(settings.join("config/userpref.blend")).unwrap(), "fine");
    assert_eq!(fs::read_to_string(demo.join("parts/data.txt")).unwrap(), "data");
    assert_eq!(fs::read_to_string(settings.join("extensions/.local/lib/x.py")).unwrap(), "wheel");
    assert_eq!(s.library.installed(&i, b.version)[0].package.version, "1.0.0");
    assert!(!i.folder.join(".undo").exists());

    // Blender says that all is well, but nothing happened.
    let b = s.fake("echo '[{\"error\":null,\"enabled\":true}]' > \"$last\"");
    let out = s.library.apply(&i, &b, &[install("user_default/demo", "1.1.0")]).unwrap();
    assert!(out[0].result.is_err());

    // Linked folders belong to someone's work.
    fs::rename(&demo, s.root.join("mine")).unwrap();
    std::os::unix::fs::symlink(s.root.join("mine"), &demo).unwrap();
    let out = s.library.apply(&i, &b, &[Change::Remove { key: key("user_default/demo") }]).unwrap();
    assert!(matches!(out[0].result, Err(Error::Linked)));
}

#[test]
fn waiting_changes_replace_each_other() {
    let s = setup();
    let b = s.fake("");
    let i = s.library.create_instance("One", Color::Blue, &b, Start::Fresh).unwrap();
    s.library.queue(&i.id, &[install("a/x", "1"), install("a/y", "1")]).unwrap();
    s.library.queue(&i.id, &[Change::Remove { key: key("a/x") }]).unwrap();
    s.library.pin(&i.id, &key("a/y"), true).unwrap();
    let i = s.library.instance(&i.id).unwrap();
    assert_eq!(i.waiting, [install("a/y", "1"), Change::Remove { key: key("a/x") }]);
    assert!(i.pinned.contains(&key("a/y")));
    let copy = s.library.duplicate_instance(&i, b.version).unwrap();
    assert!(copy.waiting.is_empty() && copy.pinned.contains(&key("a/y")));
}

#[test]
fn updates_fit_each_instance() {
    let s = setup();
    let b = s.fake("");
    let (blender, k) = (Some(b.version), key("blender_org/demo"));
    let make = |name| s.library.create_instance(name, Color::Blue, &b, Start::Fresh).unwrap();
    let (one, two) = (make("One"), make("Two"));
    for i in [&one, &two] {
        let folder = i.folder.join("settings/extensions/blender_org/demo");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("blender_manifest.toml"), manifest("demo", "1.0.0")).unwrap();
    }
    let l = |version: &str, max: Option<Version>| {
        let mut package = read_folder(&one.folder.join("settings/extensions/blender_org/demo")).unwrap();
        (package.version, package.blender_max) = (version.into(), max);
        Listing { repo: Key::OFFICIAL.into(), package, url: String::new(), size: 0, hash: String::new(), blocked: None }
    };
    let mut catalogs = Catalogs::from([
        ((Key::OFFICIAL.into(), blender), vec![l("1.2.0", None)]),
        ((Key::OFFICIAL.into(), Some(Version::new(5, 9, 0))), vec![l("2.0.0", None)]),
    ]);
    let here = (Key::OFFICIAL.to_owned(), blender);
    s.library.pin(&two.id, &k, true).unwrap();
    let o = s.library.overview(&catalogs);
    let e = o.entry(&k).unwrap();
    assert_eq!(e.updates(), [(one.id.clone(), Change::Install { key: k.clone(), version: "1.2.0".into() })]);
    assert_eq!((e.versions(), e.package.version.as_str(), e.places.len()), (vec!["1.0.0"], "2.0.0", 2));
    assert_eq!(browse(&catalogs, Key::OFFICIAL)[0].package.version, "2.0.0");
    assert_eq!(s.library.catalog_versions(), [blender].into());

    // Not for this Blender, or withdrawn.
    catalogs.insert(here.clone(), vec![l("1.2.0", Some(b.version))]);
    assert!(!s.library.overview(&catalogs).entry(&k).unwrap().has_update());
    catalogs.insert(here.clone(), vec![Listing { blocked: Some("bad".into()), ..l("1.2.0", None) }]);
    assert!(!s.library.overview(&catalogs).entry(&k).unwrap().has_update());

    // Waiting changes show up before they happen, and are not offered twice.
    catalogs.insert(here.clone(), vec![l("1.2.0", None)]);
    s.library.queue(&one.id, &[install("blender_org/demo", "1.2.0")]).unwrap();
    assert!(!s.library.overview(&catalogs).entry(&k).unwrap().has_update());

    // The installed version is kept before it is replaced.
    let here = &s.library.installed(&one, b.version)[0];
    s.library.keep_installed(here).unwrap();
    assert!(s.library.resource(&k).unwrap().version("1.0.0").is_some());
}

/// Runs Python in an instance and returns the line it printed after "SAYS ".
fn ask(i: &Instance, b: &InstalledBuild, dir: &Path, code: &str) -> String {
    fs::write(dir.join("ask.py"), code).unwrap();
    let mut c = Command::new(b.program());
    c.env("BLENDER_USER_RESOURCES", i.folder.join("settings")).args(["--background", "--python"]);
    let out = c.arg(dir.join("ask.py")).output().unwrap();
    let out = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    out.lines().find_map(|l| l.strip_prefix("SAYS ")).unwrap_or(&out).to_owned()
}

const LEVELS: &str = "import bpy, sys
print('SAYS', sorted((a.module, getattr(a.preferences, 'level', 0), getattr(sys.modules.get(a.module), 'CODE', '')) for a in bpy.context.preferences.addons if a.module.endswith(('demo', 'old_one', 'bad'))))
";

#[test]
fn blender_installs_updates_rolls_back_and_removes() {
    let Some(folder) = env::var_os("TEST_BLENDER") else {
        return eprintln!("skipped, TEST_BLENDER is not set");
    };
    let s = setup();
    let b = s.library.add_existing(Path::new(&folder)).unwrap();
    let i = s.library.create_instance("One", Color::Blue, &b, Start::Fresh).unwrap();
    for (n, data) in
        [extension("demo", "1.0.0"), extension("demo", "1.1.0"), legacy("1.0.0"), legacy("1.1.0")].iter().enumerate()
    {
        s.library.add_local(&s.file(&format!("{n}.zip"), data)).unwrap();
    }
    let bad = CODE
        .replace("@V", "1")
        .replace("def register(): ", "def register(): raise RuntimeError('needs a window')\ndef other(): ");
    let bad = zip(&[("blender_manifest.toml", &manifest("bad", "1.0.0")), ("__init__.py", &bad)]);
    s.library.add_local(&s.file("bad.zip", &bad)).unwrap();
    // Looks fine from outside, but Blender refuses it.
    let odd = manifest("odd", "1.0.0").replace("schema_version = \"1.0.0\"", "schema_version = \"oops\"");
    s.library.add_local(&s.file("odd.zip", &zip(&[("blender_manifest.toml", &odd), ("__init__.py", "")]))).unwrap();

    let versions = || -> Vec<String> {
        s.library.installed(&i, b.version).iter().map(|x| format!("{} {}", x.key, x.package.version)).collect()
    };
    let both = |v| [install("user_default/demo", v), install("legacy/old_one", v)];
    let mut first = both("1.0.0").to_vec();
    first.extend([install("user_default/bad", "1.0.0"), install("user_default/odd", "1.0.0")]);
    let out = s.library.apply(&i, &b, &first).unwrap();
    let log = || fs::read_to_string(i.folder.join("last-change.log")).unwrap();
    assert_eq!(
        out.iter().map(|o| o.result.is_ok()).collect::<Vec<_>>(),
        [true, true, true, false],
        "{out:?}\n{}",
        log()
    );
    assert!(out[2].trouble.as_ref().is_some_and(|t| t.contains("needs a window")), "{out:?}");
    assert_eq!(versions(), ["user_default/bad 1.0.0", "user_default/demo 1.0.0", "legacy/old_one 1.0.0"]);

    let set = "import bpy
for m in ('bl_ext.user_default.demo', 'old_one'): bpy.context.preferences.addons[m].preferences.level = 42
bpy.ops.wm.save_userpref()
print('SAYS ok')";
    assert_eq!(ask(&i, &b, &s.root, set), "ok");
    for v in ["1.1.0", "1.0.0"] {
        let out = s.library.apply(&i, &b, &both(v)).unwrap();
        assert!(out.iter().all(|o| o.result.is_ok() && o.trouble.is_none()), "{out:?}\n{}", log());
        let expected = format!(
            "[('bl_ext.user_default.bad', 0, ''), ('bl_ext.user_default.demo', 42, '{v}'), ('old_one', 42, '{v}')]"
        );
        assert_eq!(ask(&i, &b, &s.root, LEVELS), expected);
    }
    let gone = ["user_default/demo", "legacy/old_one", "user_default/bad"].map(|k| Change::Remove { key: key(k) });
    s.library.pin(&i.id, &key("legacy/old_one"), true).unwrap();
    let out = s.library.apply(&i, &b, &gone).unwrap();
    assert!(out.iter().all(|o| o.result.is_ok()), "{out:?}");
    assert!(versions().is_empty() && s.library.instance(&i.id).unwrap().pinned.is_empty());
    assert_eq!(ask(&i, &b, &s.root, LEVELS), "[]");

    let set = "import bpy
r = bpy.context.preferences.extensions.repos.new(name='Shop', module='shop', remote_url='https://shop.example/r/')
r.use_access_token = True
r.access_token = 'secret'
bpy.ops.wm.save_userpref()
print('SAYS ok')";
    assert_eq!(ask(&i, &b, &s.root, set), "ok");
    let found = s.library.blender_repositories(&i, &b).unwrap();
    let shop = found.iter().find(|r| r.module == "shop").unwrap();
    assert_eq!((shop.url.as_str(), shop.token), ("https://shop.example/r/", true));
    assert!(found.iter().any(|r| r.module == "user_default" && r.url.is_empty()));
}

fn release(tag: &str, assets: &[(&str, &str, Option<String>)], zipball: &str) -> String {
    let assets: Vec<String> = assets
        .iter()
        .map(|(name, url, digest)| {
            let d = digest.as_ref().map(|d| format!(r#","digest":"sha256:{d}""#)).unwrap_or_default();
            format!(r#"{{"name":"{name}","size":1,"browser_download_url":"{url}"{d}}}"#)
        })
        .collect();
    format!(
        r#"{{"tag_name":"{tag}","draft":false,"prerelease":false,"published_at":"2026-01-01T00:00:00Z","zipball_url":"{zipball}","assets":[{}]}}"#,
        assets.join(",")
    )
}

fn sha(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn github_releases() {
    let s = setup();
    let server = Server::new();
    let u = &server.url;
    let mut sources = Sources::at(u, u, None);
    sources.set_github(&format!("{u}/api"));
    let project = GitHub::parse("https://github.com/someone/Old-One").unwrap();
    let list = |items: &[String]| format!("[{}]", items.join(","));
    let v1 = legacy("1.0.0");
    server.put("/files/old_one-1.0.0.zip", v1.clone());
    server.put("/files/old_one-windows.zip", b"no".to_vec());
    let draft = r#"{"tag_name":"v9.0.0","draft":true,"prerelease":false,"assets":[]}"#.to_string();
    let first = release(
        "v1.0.0",
        &[
            ("old_one-windows.zip", &format!("{u}/files/old_one-windows.zip"), None),
            ("old_one-1.0.0.zip", &format!("{u}/files/old_one-1.0.0.zip"), Some(sha(&v1))),
        ],
        "",
    );
    let path = "/api/repos/someone/Old-One/releases?per_page=20";
    server.put(path, list(&[draft.clone(), first.clone()]));
    let (k, stored) = s.library.add_github(&sources, &project, &Cancel::default()).unwrap();
    assert_eq!((k.to_string(), stored.package.version.as_str()), ("legacy/old_one".into(), "1.0.0"));
    let r = s.library.resource(&k).unwrap();
    assert_eq!(r.links.github.as_ref(), Some(&project));
    assert!(r.origin.is_none());
    assert!(server.requests("windows").is_empty());

    // Checked a moment ago: nothing is asked without a reason.
    assert!(s.library.check_github(&sources, false).is_empty());

    // A newer release with a wrong checksum is refused, and the library is unchanged.
    let v2 = legacy("1.1.0");
    server.put("/files/old_one-1.1.0.zip", v2.clone());
    let second = |hash: String| {
        release("v1.1.0", &[("old_one-1.1.0.zip", &format!("{u}/files/old_one-1.1.0.zip"), Some(hash))], "")
    };
    server.put(path, list(&[second("00".repeat(32)), first.clone()]));
    let found = s.library.check_github(&sources, true);
    assert!(matches!(found[0].1, Err(Error::Checksum)), "{found:?}");
    assert_eq!(s.library.resource(&k).unwrap().versions.len(), 1);

    server.put(path, list(&[second(sha(&v2)), first.clone()]));
    let found = s.library.check_github(&sources, true);
    assert!(matches!(&found[0].1, Ok(Found::Added(_, st)) if st.package.version == "1.1.0"), "{found:?}");
    let r = s.library.resource(&k).unwrap();
    assert_eq!(r.versions.len(), 2);
    assert!(r.checked.is_some() && r.announced.is_none());

    // A release with only the source archive: its folder is named after the project.
    let info = "bl_info = {'name': 'Old One', 'version': (1, 2, 0), 'blender': (3, 0, 0), 'category': 'X'}\n";
    let source = zip(&[("someone-Old-One-abc123/__init__.py", &(info.to_owned() + &CODE.replace("@V", "1.2.0")))]);
    server.put("/zip/v1.2.0", source);
    server.put(path, list(&[release("v1.2.0", &[], &format!("{u}/zip/v1.2.0")), second(sha(&v2)), first]));
    let found = s.library.check_github(&sources, true);
    let Ok(Found::Added(k2, st)) = &found[0].1 else { panic!("{found:?}") };
    assert_eq!((k2.to_string(), st.package.version.as_str()), ("legacy/old_one".into(), "1.2.0"));

    // A shop's add-on whose project only publishes versions: the newer one is announced.
    let (shop, _) = s.library.add_local(&s.file("shop_tool.zip", &extension("shop_tool", "2.0.0"))).unwrap();
    let mut links = Links { product: Some("https://someone.gumroad.com/l/tool".into()), github: None };
    links.github = GitHub::parse("someone/shop-tool");
    s.library.set_links(&shop, links).unwrap();
    server.put(
        "/api/repos/someone/shop-tool/releases?per_page=20",
        list(&[release("2.1.0", &[], &format!("{u}/zip/none"))]),
    );
    let found = s.library.check_github(&sources, true);
    let shop_found = found.iter().find(|(k, _)| *k == shop).unwrap();
    assert!(matches!(&shop_found.1, Ok(Found::Announced(_, v)) if v == "2.1.0"), "{found:?}");
    assert_eq!(s.library.resource(&shop).unwrap().waiting_version(), Some("2.1.0"));
    assert!(server.requests("/zip/none").is_empty());

    // The new version arrives in the Downloads folder.
    let downloads = s.root.join("Downloads");
    fs::create_dir_all(&downloads).unwrap();
    let other = downloads.join("unrelated.zip");
    fs::write(&other, extension("unrelated", "1.0.0")).unwrap();
    assert!(s.library.take_download(&other).unwrap().is_none());
    let same = downloads.join("shop_tool_2.0.0.zip");
    fs::write(&same, extension("shop_tool", "2.0.0")).unwrap();
    assert!(s.library.take_download(&same).unwrap().is_none());
    let new = downloads.join("shop_tool_2.1.0.zip");
    fs::write(&new, extension("shop_tool", "2.1.0")).unwrap();
    let (k3, st) = s.library.take_download(&new).unwrap().unwrap();
    assert_eq!((k3, st.package.version.as_str()), (shop.clone(), "2.1.0"));
    let r = s.library.resource(&shop).unwrap();
    assert!(r.waiting_version().is_none() && r.announced.is_none());
    assert!(r.links.product.is_some(), "links are kept");
    assert!(r.origin.as_deref().is_some_and(|o| o.ends_with("shop_tool.zip")), "the Downloads folder is not watched");
}

/// Real answers from GitHub, saved in `GITHUB_SAMPLES`: `magic.json`, `magic_uv.zip`, `photo.json` and
/// `photo.zip`. Their addresses are changed to the local server.
#[test]
fn real_github_answers() {
    let Some(dir) = std::env::var_os("GITHUB_SAMPLES").map(PathBuf::from) else { return };
    let s = setup();
    let server = Server::new();
    let u = server.url.clone();
    let mut sources = Sources::at(&u, &u, None);
    sources.set_github(&format!("{u}/api"));
    for (project, list, file) in [
        ("nutti/Magic-UV", "magic.json", "magic_uv.zip"),
        ("SBCV/Blender-Addon-Photogrammetry-Importer", "photo.json", "photo.zip"),
    ] {
        let text = fs::read_to_string(dir.join(list)).unwrap().replace("https://github.com/", &format!("{u}/gh/"));
        let mut parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
        let first = &mut parsed[0]["assets"][0]["browser_download_url"];
        let path = first.as_str().unwrap().strip_prefix(&u).unwrap().to_owned();
        server.put(&path, fs::read(dir.join(file)).unwrap());
        server.put(&format!("/api/repos/{project}/releases?per_page=20"), parsed.to_string());
        let project = GitHub::parse(project).unwrap();
        let releases = sources.github_releases(&project).unwrap();
        println!("{project}: newest {} of {}", releases[0].tag, releases.len());
        let (k, st) = s.library.add_github(&sources, &project, &Cancel::default()).unwrap();
        println!("  added {k} {} ({})", st.package.version, st.package.name);
        // The same release again is nothing new, even when its name is not the add-on's version.
        let again = s.library.check_github_for(&sources, &k).unwrap().unwrap();
        assert!(matches!(again, Found::Nothing), "{again:?}");
        assert_eq!(server.requests(&path).len(), 1);
    }
}
