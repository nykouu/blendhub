//! Instances with a script in place of Blender that writes down how it was started.

mod common;

use blendhub_core::*;
use common::add;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::Duration,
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
    fn build(&self, version: &str) -> InstalledBuild {
        let folder = self.root.join(version);
        fs::create_dir_all(&folder).unwrap();
        let program = folder.join("blender");
        let text = format!(
            "#!/bin/sh\n[ \"$1\" = --version ] && echo 'Blender {version}' && exit\necho \"$@\"\nenv | grep -E '^(BLEND|EXTRA)' | sort\n"
        );
        fs::write(&program, text).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        add(&self.library, &folder)
    }
}

fn run(i: &Instance, b: &InstalledBuild, file: Option<&Path>) -> Vec<String> {
    let out = i.command(b, file).unwrap().output().unwrap();
    String::from_utf8(out.stdout).unwrap().lines().map(str::to_owned).collect()
}

#[test]
fn private_instance_gets_its_own_settings_folder() {
    let s = setup();
    let b = s.build("5.3.1");
    let i = s.library.create_instance("Client Work", Color::Purple, &b, Start::Fresh).unwrap();
    assert_eq!(i.id, "client-work");
    let out = run(&i, &b, Some(Path::new("/a b.blend")));
    let settings = s.library.root().join("Instances/client-work/settings");
    assert_eq!(
        out,
        ["/a b.blend", &format!("BLENDER_USER_RESOURCES={}", settings.display()), "BLENDHUB_INSTANCE=client-work"]
    );
    assert!(settings.is_dir());
    assert_eq!(s.library.list_instances(), vec![i]);
}

#[test]
fn old_versions_get_separate_folders() {
    let s = setup();
    let b = s.build("3.6.23");
    let i = s.library.create_instance("Old", Color::Gray, &b, Start::Fresh).unwrap();
    let out = run(&i, &b, None);
    for part in ["CONFIG", "DATAFILES", "SCRIPTS"] {
        let line = out.iter().find(|l| l.starts_with(&format!("BLENDER_USER_{part}="))).unwrap();
        assert!(Path::new(line.split_once('=').unwrap().1).is_dir());
    }
    assert!(!out.iter().any(|l| l.contains("RESOURCES")));
}

#[test]
fn options_reach_blender() {
    let s = setup();
    let b = s.build("5.3.1");
    let mut i = s.library.create_instance("A", Color::Blue, &b, Start::UseNormal).unwrap();
    i.options = Options {
        arguments: "--window-maximized --python-expr 'print(1 + 1)'".into(),
        graphics: Graphics::Vulkan,
        terminal: false,
        environment: vec![
            ("EXTRA_ONE".into(), "x y".into()),
            ("BAD=NAME".into(), "1".into()),
            (String::new(), "1".into()),
        ],
    };
    s.library.save_instance(&i).unwrap();
    let i = s.library.instance("a").unwrap();
    let out = run(&i, &b, None);
    assert_eq!(
        out,
        ["--gpu-backend vulkan --window-maximized --python-expr print(1 + 1)", "BLENDHUB_INSTANCE=a", "EXTRA_ONE=x y"]
    );
    i.command(&b, None).unwrap();
    let broken = Instance { options: Options { arguments: "'open".into(), ..Options::default() }, ..i };
    assert!(broken.command(&b, None).is_err());
}

#[test]
fn duplicate_is_separate_and_complete() {
    let s = setup();
    let b = s.build("5.3.1");
    let first = s.library.create_instance("Everyday", Color::Blue, &b, Start::Fresh).unwrap();
    let config = first.folder.join("settings/config");
    fs::create_dir(&config).unwrap();
    fs::write(config.join("userpref.blend"), "one").unwrap();
    std::os::unix::fs::symlink("userpref.blend", config.join("link")).unwrap();
    let second = s.library.duplicate_instance(&first, b.version).unwrap();
    assert_eq!((second.id.as_str(), second.name.as_str()), ("everyday-copy", "Everyday Copy"));
    fs::write(config.join("userpref.blend"), "changed").unwrap();
    let copy = second.folder.join("settings/config");
    assert_eq!(fs::read_to_string(copy.join("userpref.blend")).unwrap(), "one");
    assert_eq!(fs::read_link(copy.join("link")).unwrap(), Path::new("userpref.blend"));
    assert_eq!(s.library.duplicate_instance(&first, b.version).unwrap().id, "everyday-copy-2");
}

#[test]
fn ids_cannot_leave_the_library() {
    let s = setup();
    for id in ["", "..", "../x", "a/b", ".new-x"] {
        assert!(s.library.instance(id).is_none());
    }
}

#[test]
fn recent_files_name_their_instance() {
    let s = setup();
    let b = s.build("5.3.1");
    let i = s.library.create_instance("Everyday", Color::Blue, &b, Start::Fresh).unwrap();
    let (old, new) = (s.root.join("old.blend"), s.root.join("new.blend"));
    fs::write(&old, "").unwrap();
    std::thread::sleep(Duration::from_millis(20));
    fs::write(&new, "").unwrap();
    fs::create_dir(i.folder.join("settings/config")).unwrap();
    let list = format!("{}\n/gone.blend\n{}\n", old.display(), new.display());
    fs::write(i.folder.join("settings/config/recent-files.txt"), list).unwrap();
    let found: Vec<_> = s.library.recent_files().into_iter().map(|(f, i)| (f, i.id)).collect();
    let expected = [(new, "everyday".to_owned()), (old, "everyday".to_owned())];
    assert_eq!(found, expected);

    // A copy brings the list along, but the files stay with the instance that opened them.
    s.library.touch_instance(&i.id).unwrap();
    std::thread::sleep(Duration::from_millis(20));
    s.library.duplicate_instance(&i, b.version).unwrap();
    let found: Vec<_> = s.library.recent_files().into_iter().map(|(f, i)| (f, i.id)).collect();
    assert_eq!(found, expected);
}

#[test]
fn best_instance_for_a_file_comes_first() {
    let s = setup();
    for v in ["4.5.18", "5.2.6", "5.3.1"] {
        let b = s.build(v);
        s.library.create_instance(v, Color::Blue, &b, Start::Fresh).unwrap();
    }
    let order = |v| -> Vec<String> {
        rank(s.library.list_instances(), &s.library.list(), v).into_iter().map(|(i, _, _)| i.name).collect()
    };
    assert_eq!(order(Some(Version::new(5, 2, 0))), ["5.2.6", "5.3.1", "4.5.18"]);
    assert_eq!(order(Some(Version::new(5, 4, 0)))[0], "5.3.1");
    fs::remove_file(s.root.join("5.2.6/blender")).unwrap();
    assert_eq!(order(Some(Version::new(5, 2, 0))), ["5.3.1", "4.5.18"]);
}

#[test]
fn running_instance_is_recognised() {
    let s = setup();
    let b = s.build("5.3.1");
    let i = s.library.create_instance("Run", Color::Blue, &b, Start::Fresh).unwrap();
    // A real program is needed here, because a script runs as its interpreter.
    fs::remove_file(b.program()).unwrap();
    fs::copy("/bin/sleep", b.program()).unwrap();
    let mut command = i.command(&b, None).unwrap();
    let mut child = command.arg("30").spawn().unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let (running, copy) = (i.is_running(), s.library.duplicate_instance(&i, b.version));
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(running);
    assert!(matches!(copy, Err(Error::InUse)));
    assert!(!i.is_running());
}

#[test]
fn settings_of_the_app_are_kept() {
    let s = setup();
    let path = s.root.join("app/config.json");
    let mut c = Config::load(&path);
    assert!(c.ask);
    c.ask = false;
    c.choices.insert("/x.blend".into(), "everyday".into());
    c.save().unwrap();
    assert_eq!(Config::load(&path), c);
    fs::write(&path, "broken").unwrap();
    assert!(Config::load(&path).ask);
}

#[test]
fn banner_is_copied_replaced_duplicated_and_removed() {
    let s = setup();
    let b = s.build("5.3.1");
    let i = s.library.create_instance("Banner", Color::Blue, &b, Start::Fresh).unwrap();
    assert_eq!(i.banner_file(), None);
    let picture = s.root.join("My Picture.PNG");
    fs::write(&picture, b"first").unwrap();

    let i = s.library.set_banner(&i.id, Some(&picture)).unwrap();
    let first = i.banner_file().unwrap();
    assert!(first.starts_with(&i.folder) && first.extension().unwrap() == "png");
    assert_eq!(fs::read(&first).unwrap(), b"first");
    assert_eq!(s.library.instance(&i.id).unwrap().banner, i.banner, "saved");
    fs::remove_file(&picture).unwrap();
    assert!(first.is_file(), "the instance keeps its own copy");

    // A new picture takes the old one's place.
    std::thread::sleep(Duration::from_millis(5));
    let other = s.root.join("other");
    fs::write(&other, b"second").unwrap();
    let i = s.library.set_banner(&i.id, Some(&other)).unwrap();
    let second = i.banner_file().unwrap();
    assert_ne!(first, second);
    assert!(!first.exists());

    let copy = s.library.duplicate_instance(&i, b.version).unwrap();
    let copied = copy.banner_file().unwrap();
    assert!(copied.starts_with(&copy.folder));
    assert_eq!(fs::read(copied).unwrap(), b"second");

    let i = s.library.set_banner(&i.id, None).unwrap();
    assert_eq!((i.banner.as_deref(), second.exists()), (None, false));
    assert!(copy.banner_file().is_some(), "the copy keeps its banner");

    let big = s.root.join("big");
    fs::File::create(&big).unwrap().set_len(BANNER_LIMIT + 1).unwrap();
    assert!(matches!(s.library.set_banner(&i.id, Some(&big)), Err(Error::TooLarge)));
}
