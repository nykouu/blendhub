//! Entries in the desktop's app list, and being the default app for `.blend` files.

use crate::APP_ID;
use blendhub_core::Instance;
use gtk::glib;
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::Command,
};

const TYPE: &str = "application/x-blender";
const DEFAULTS: &str = "Default Applications";
const ICON: &str = include_str!("../data/icon.svg");
const MADE_HERE: &str = "X-Blendhub-Generated=true";

/// The computer's own folders, also from inside a Flatpak sandbox, which has folders of its own.
fn data_home() -> PathBuf {
    if blendhub_core::in_flatpak() { glib::home_dir().join(".local/share") } else { glib::user_data_dir() }
}

fn config_home() -> PathBuf {
    if blendhub_core::in_flatpak() { glib::home_dir().join(".config") } else { glib::user_config_dir() }
}

fn applications() -> PathBuf {
    data_home().join("applications")
}

fn own_name() -> String {
    format!("{APP_ID}.desktop")
}

/// Makes the app icon available to this app, installed or not.
pub fn load_icon() {
    let folder = glib::user_cache_dir().join("blendhub/icons");
    if write_icon(&folder).is_ok()
        && let Some(display) = gtk::gdk::Display::default()
    {
        gtk::IconTheme::for_display(&display).add_search_path(folder);
    }
    gtk::Window::set_default_icon_name(APP_ID);
}

fn write_icon(theme: &std::path::Path) -> io::Result<()> {
    let file = theme.join(format!("hicolor/scalable/apps/{APP_ID}.svg"));
    if fs::read_to_string(&file).is_ok_and(|t| t == ICON) {
        return Ok(());
    }
    fs::create_dir_all(file.parent().unwrap())?;
    fs::write(file, ICON)
}

/// A value for an entry, on one line.
fn line(s: &str) -> String {
    s.replace('\\', "\\\\").replace(['\n', '\r'], " ")
}

/// An argument for `Exec`, quoted as the desktop entry specification asks.
fn quoted(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            // Escaped once for the argument and once more for the file.
            '\\' => out.push_str("\\\\\\\\"),
            '"' | '`' | '$' => out.extend(['\\', '\\', c]),
            '%' => out.push_str("%%"),
            _ => out.push(c),
        }
    }
    out + "\""
}

fn program() -> io::Result<String> {
    if blendhub_core::in_flatpak() {
        return Ok(format!("flatpak run {APP_ID}"));
    }
    // Inside an AppImage the program is in a folder that is gone once it closes.
    if let Some(image) = env::var_os("APPIMAGE").filter(|p| Path::new(p).is_absolute()) {
        return Ok(quoted(&image.to_string_lossy()));
    }
    Ok(quoted(&env::current_exe()?.to_string_lossy()))
}

fn write_entry(name: &str, text: &str) -> io::Result<()> {
    write_icon(&data_home().join("icons"))?;
    fs::create_dir_all(applications())?;
    fs::write(applications().join(name), text)?;
    // Optional on most systems, and missing on some.
    if !blendhub_core::in_flatpak() {
        let _ = Command::new("update-desktop-database").arg(applications()).status();
    }
    Ok(())
}

fn installed_by_system() -> bool {
    glib::system_data_dirs().iter().any(|d| d.join("applications").join(own_name()).exists())
}

fn write_own() -> io::Result<()> {
    if installed_by_system() {
        return Ok(());
    }
    let text = format!(
        "[Desktop Entry]\nType=Application\nName=Blendhub\nComment=Download, launch and manage Blender\n\
         Exec={} %F\nIcon={APP_ID}\nCategories=Graphics;3DGraphics;\nMimeType={TYPE};\n\
         StartupNotify=true\n{MADE_HERE}\n",
        program()?
    );
    write_entry(&own_name(), &text)
}

fn defaults_file() -> PathBuf {
    config_home().join("mimeapps.list")
}

fn read_defaults() -> glib::KeyFile {
    let file = glib::KeyFile::new();
    // A missing file is the same as an empty one.
    let _ =
        file.load_from_file(defaults_file(), glib::KeyFileFlags::KEEP_COMMENTS | glib::KeyFileFlags::KEEP_TRANSLATIONS);
    file
}

fn current_default(file: &glib::KeyFile) -> Option<String> {
    let value = file.string(DEFAULTS, TYPE).ok()?;
    value.split(';').map(str::trim).find(|v| !v.is_empty()).map(str::to_owned)
}

/// Whether `.blend` files open with Blendhub.
pub fn opens_blend_files() -> bool {
    current_default(&read_defaults()).is_some_and(|d| d == own_name())
}

/// Makes Blendhub the default app for `.blend` files. Returns the app that was it before.
pub fn take_blend_files() -> Result<Option<String>, Box<dyn std::error::Error>> {
    write_own()?;
    let file = read_defaults();
    let before = current_default(&file).filter(|d| *d != own_name());
    file.set_string(DEFAULTS, TYPE, &format!("{};", own_name()));
    fs::create_dir_all(config_home())?;
    file.save_to_file(defaults_file())?;
    Ok(before)
}

/// Gives `.blend` files back to the app that opened them before, or to the system's choice.
pub fn return_blend_files(before: Option<&str>) -> Result<(), glib::Error> {
    let file = read_defaults();
    match before {
        Some(app) => file.set_string(DEFAULTS, TYPE, &format!("{app};")),
        None => file.remove_key(DEFAULTS, TYPE)?,
    }
    file.save_to_file(defaults_file())
}

fn instance_entry(id: &str) -> String {
    format!("{APP_ID}.instance-{id}.desktop")
}

pub fn has_entry(instance: &Instance) -> bool {
    applications().join(instance_entry(&instance.id)).exists()
}

/// Puts an instance into the desktop's app list.
pub fn add_entry(instance: &Instance) -> io::Result<()> {
    let text = format!(
        "[Desktop Entry]\nType=Application\nName={}\nComment=Open this Blender instance\n\
         Exec={} --launch {}\nIcon={APP_ID}\nCategories=Graphics;3DGraphics;\n{MADE_HERE}\n",
        line(&instance.name),
        program()?,
        quoted(&instance.id)
    );
    write_entry(&instance_entry(&instance.id), &text)
}

pub fn remove_entry(instance: &Instance) {
    let _ = fs::remove_file(applications().join(instance_entry(&instance.id)));
}

/// Entries made earlier follow the program when it was moved, and instances when they were renamed.
pub fn refresh_entries(instances: &[Instance]) {
    let made_here = fs::read_to_string(applications().join(own_name())).is_ok_and(|t| t.contains(MADE_HERE));
    if made_here {
        let _ = write_own();
    }
    for i in instances.iter().filter(|i| has_entry(i)) {
        let _ = add_entry(i);
    }
}

#[cfg(test)]
mod tests {
    use super::quoted;

    #[test]
    fn exec_arguments() {
        assert_eq!(quoted("/opt/My Apps/100%/b"), r#""/opt/My Apps/100%%/b""#);
        assert_eq!(quoted(r#"a"b$c\d"#), r#""a\\"b\\$c\\\\d""#);
    }
}
