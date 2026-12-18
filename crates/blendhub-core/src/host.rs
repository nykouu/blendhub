//! Running programs from inside a Flatpak sandbox, where Blender runs on the computer itself.
//!
//! Inside the sandbox, Blender is started through `flatpak-spawn --host`. The variables it needs are
//! passed along, and also set on `flatpak-spawn` itself, so that open Blenders can be found among the
//! sandbox's own processes. Blenders started by an earlier run of Blendhub are not visible from there.

use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::LazyLock,
};

static FLATPAK: LazyLock<bool> = LazyLock::new(|| Path::new("/.flatpak-info").exists());

/// Whether Blendhub runs in a Flatpak sandbox.
pub fn in_flatpak() -> bool {
    *FLATPAK
}

/// The command as it has to be started: unchanged, or through `flatpak-spawn --host`. Call it before
/// setting the input and output, which are kept by `flatpak-spawn`.
pub fn for_host(command: Command) -> Command {
    if in_flatpak() { through_flatpak(&command) } else { command }
}

fn through_flatpak(command: &Command) -> Command {
    let mut outer = Command::new("flatpak-spawn");
    outer.arg("--host");
    if let Some(dir) = command.get_current_dir() {
        let mut a = OsString::from("--directory=");
        a.push(dir);
        outer.arg(a).current_dir(dir);
    }
    for (name, value) in command.get_envs() {
        match value {
            Some(v) => {
                let mut a = OsString::from("--env=");
                a.push(name);
                a.push("=");
                a.push(v);
                outer.arg(a);
                outer.env(name, v);
            }
            None => {
                let mut a = OsString::from("--unset-env=");
                a.push(name);
                outer.arg(a);
            }
        }
    }
    outer.arg(command.get_program()).args(command.get_args());
    outer
}

/// Whether a program of this name can be started on the computer.
pub fn has_program(name: &str) -> bool {
    if in_flatpak() {
        let found = Command::new("flatpak-spawn").args(["--host", "sh", "-c", "command -v \"$0\"", name]).output();
        found.is_ok_and(|o| o.status.success())
    } else {
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).any(|d| d.join(name).is_file())
    }
}

/// The program that a running process stands for: its own, or the one that `flatpak-spawn` started.
pub(crate) fn program_of(process: &Path) -> Option<PathBuf> {
    let exe = fs::read_link(process.join("exe")).ok()?;
    if exe.file_name().is_some_and(|n| n == "flatpak-spawn") {
        let line = fs::read(process.join("cmdline")).ok()?;
        let arg = line.split(|b| *b == 0).skip(1).find(|a| !a.is_empty() && !a.starts_with(b"-"))?;
        return Some(PathBuf::from(String::from_utf8_lossy(arg).into_owned()));
    }
    Some(exe)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_for_the_host() {
        let mut c = Command::new("/home/me/Blender/Builds/5.3.1/blender");
        c.arg("--background")
            .env("BLENDER_USER_RESOURCES", "/home/me/x y")
            .env_remove("PYTHONPATH")
            .current_dir("/tmp");
        let outer = through_flatpak(&c);
        let args: Vec<_> = outer.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(outer.get_program(), "flatpak-spawn");
        assert_eq!(
            args,
            [
                "--host",
                "--directory=/tmp",
                "--env=BLENDER_USER_RESOURCES=/home/me/x y",
                "--unset-env=PYTHONPATH",
                "/home/me/Blender/Builds/5.3.1/blender",
                "--background"
            ]
        );
        // Also on flatpak-spawn itself, where open Blenders are looked for.
        assert!(outer.get_envs().any(|(k, v)| k == "BLENDER_USER_RESOURCES" && v.is_some()));
    }
}
