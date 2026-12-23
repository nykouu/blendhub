//! Running programs from inside a Flatpak sandbox, where Blender runs on the computer itself.
//!
//! Inside the sandbox, Blender is started through `flatpak-spawn --host`. The variables it needs are
//! passed along, and also set on `flatpak-spawn` itself, so that open Blenders can be found among the
//! sandbox's own processes. Blenders started by an earlier run of Blendhub are not visible from there.
//!
//! A program started that way gets the environment of the user's service manager, which often lacks
//! the display, and the sandbox's own display names differ from the computer's (X11 is `:99` inside).
//! So the computer's display settings are read once and passed along too.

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
    if in_flatpak() { through_flatpak(&command, &SESSION) } else { command }
}

/// What a program needs to open a window, and to fit in with the desktop.
const SESSION_NAMES: [&str; 7] = [
    "WAYLAND_DISPLAY",
    "DISPLAY",
    "XAUTHORITY",
    "XDG_SESSION_TYPE",
    "XDG_CURRENT_DESKTOP",
    "XDG_SESSION_DESKTOP",
    "DESKTOP_SESSION",
];

/// The computer's display settings: from the user's service manager when it has them, otherwise from
/// one of the user's own programs that has a display.
static SESSION: LazyLock<Vec<(String, String)>> = LazyLock::new(|| {
    let names = SESSION_NAMES.join("|");
    let script = format!(
        r#"systemctl --user show-environment 2>/dev/null | grep -E '^({names})='
echo ---
for p in /proc/[0-9]*; do
    [ -O "$p" ] || continue
    e=$({{ tr '\0' '\n' < "$p/environ"; }} 2>/dev/null) || continue
    case "$e" in *WAYLAND_DISPLAY=*|*DISPLAY=*) printf '%s\n' "$e" | grep -E '^({names})='; break ;; esac
done"#
    );
    let out = Command::new("flatpak-spawn").args(["--host", "sh", "-c", &script]).output();
    out.map(|o| parse_session(&String::from_utf8_lossy(&o.stdout))).unwrap_or_default()
});

fn parse_session(text: &str) -> Vec<(String, String)> {
    let (manager, programs) = text.split_once("---").unwrap_or((text, ""));
    let read = |part: &str| -> Vec<(String, String)> {
        part.lines()
            .filter_map(|l| l.split_once('='))
            .filter(|(k, v)| SESSION_NAMES.contains(k) && !v.is_empty())
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect()
    };
    let has_display = |vars: &[(String, String)]| vars.iter().any(|(k, _)| k == "WAYLAND_DISPLAY" || k == "DISPLAY");
    let from_manager = read(manager);
    if has_display(&from_manager) { from_manager } else { read(programs) }
}

fn through_flatpak(command: &Command, session: &[(String, String)]) -> Command {
    let mut outer = Command::new("flatpak-spawn");
    outer.arg("--host");
    // The command's own values come after these and win.
    for (name, value) in session {
        if !command.get_envs().any(|(k, _)| k == name.as_str()) {
            outer.arg(format!("--env={name}={value}"));
        }
    }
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
        let session = parse_session(
            "XDG_CURRENT_DESKTOP=pleamar\n---\nWAYLAND_DISPLAY=wayland-1\nDISPLAY=:0\nXAUTHORITY=/run/user/1000/xauth_x\n",
        );
        assert_eq!(session.len(), 3, "the service manager has no display, so a program's settings are used");
        let outer = through_flatpak(&c, &session[..1]);
        let args: Vec<_> = outer.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(outer.get_program(), "flatpak-spawn");
        assert_eq!(
            args,
            [
                "--host",
                "--env=WAYLAND_DISPLAY=wayland-1",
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

    #[test]
    fn session_from_the_service_manager_first() {
        let both = "WAYLAND_DISPLAY=wayland-0\nXDG_SESSION_TYPE=wayland\n---\nWAYLAND_DISPLAY=wayland-9\nDISPLAY=:5\n";
        assert_eq!(
            parse_session(both),
            [("WAYLAND_DISPLAY".into(), "wayland-0".into()), ("XDG_SESSION_TYPE".into(), "wayland".into())]
        );
        assert!(parse_session("").is_empty());
        assert!(parse_session("PATH=/bin\n---\nHOME=/home/x\n").is_empty());
    }
}
