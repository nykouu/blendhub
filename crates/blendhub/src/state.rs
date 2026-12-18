//! What all views share: the library, the app's settings, and starting Blender.

use crate::changes::Shelf;
use blendhub_core::{Config, Fit, InstalledBuild, Instance, Library, Sources, rank, saved_with};
use blendhub_core::{tr, trf};
use gtk::{gio, glib, prelude::*};
use std::{
    cell::RefCell,
    env,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    rc::Rc,
    time::{Duration, Instant},
};

pub struct State {
    pub library: Library,
    pub config: RefCell<Config>,
    listeners: RefCell<Vec<Rc<dyn Fn()>>>,
    toasts: RefCell<Option<adw::ToastOverlay>>,
    last_toast: RefCell<Option<adw::Toast>>,
    pub sources: Sources,
    pub shelf: Shelf,
}

/// `~/Blender`, unless `BLENDHUB_LIBRARY` names another folder.
fn library_folder() -> PathBuf {
    env::var_os("BLENDHUB_LIBRARY").map_or_else(|| glib::home_dir().join("Blender"), PathBuf::from)
}

impl State {
    pub fn new() -> Rc<Self> {
        let library = Library::new(library_folder());
        library.recover();
        let config = Config::load(&glib::user_config_dir().join("blendhub/config.json"));
        Rc::new(Self {
            library,
            config: RefCell::new(config),
            listeners: RefCell::default(),
            toasts: RefCell::default(),
            last_toast: RefCell::default(),
            sources: Sources::new(Some(glib::user_cache_dir().join("blendhub"))),
            shelf: Shelf::default(),
        })
    }

    /// Calls `f` after every change to builds, instances or settings.
    pub fn connect_changed(&self, f: impl Fn() + 'static) {
        self.listeners.borrow_mut().push(Rc::new(f));
    }

    pub fn changed(&self) {
        self.shelf.forget();
        let listeners = self.listeners.borrow().clone();
        for f in listeners {
            f();
        }
    }

    /// Views of a closed window must not be called again.
    pub fn reset_views(&self, toasts: Option<adw::ToastOverlay>) {
        self.listeners.borrow_mut().clear();
        *self.toasts.borrow_mut() = toasts;
    }

    pub fn say(&self, text: &str) {
        let Some(overlay) = &*self.toasts.borrow() else { return glib::g_message!("blendhub", "{text}") };
        let toast = adw::Toast::builder().title(text).use_markup(false).build();
        // The newest message replaces the one before, instead of waiting for it.
        if let Some(old) = self.last_toast.replace(Some(toast.clone())) {
            old.dismiss();
        }
        overlay.add_toast(toast);
    }

    /// A message with a button.
    pub fn say_with(&self, text: &str, label: &str, action: impl Fn() + 'static) {
        let Some(overlay) = &*self.toasts.borrow() else { return glib::g_message!("blendhub", "{text}") };
        let toast = adw::Toast::builder().title(text).use_markup(false).button_label(label).timeout(10).build();
        toast.connect_button_clicked(move |_| action());
        if let Some(old) = self.last_toast.replace(Some(toast.clone())) {
            old.dismiss();
        }
        overlay.add_toast(toast);
    }

    pub fn set_config(&self, change: impl FnOnce(&mut Config)) {
        change(&mut self.config.borrow_mut());
        if let Err(e) = self.config.borrow().save() {
            self.say(&trf("Settings could not be saved: {0}", &[&e]));
        }
    }

    pub fn build_of(&self, instance: &Instance) -> Option<InstalledBuild> {
        self.library.list().into_iter().find(|b| b.id == instance.build && !b.is_missing())
    }

    /// Opens an instance, after changes to its add-ons are finished.
    pub fn launch(self: &Rc<Self>, id: &str, file: Option<&Path>) {
        if self.finish_changes(id, file) {
            return self.say(tr("Finishing changes to add-ons, then Blender opens"));
        }
        self.launch_now(id, file);
    }

    pub fn launch_now(self: &Rc<Self>, id: &str, file: Option<&Path>) {
        let Some(instance) = self.library.instance(id) else { return self.say(tr("This instance no longer exists")) };
        let Some(build) = self.build_of(&instance) else {
            return self.say(&trf("Choose another build for {0} first", &[&instance.name]));
        };
        let command = match instance.command(&build, file) {
            Ok(c) if instance.options.terminal => match in_terminal(&c) {
                Some(c) => c,
                None => {
                    self.say(tr("No terminal app was found, opening without one"));
                    c
                }
            },
            Ok(c) => c,
            Err(_) => return self.say(tr("The arguments in Launch Options have an open quote")),
        };
        let name = match file.and_then(Path::file_name) {
            Some(f) => trf("{0} in {1}", &[&f.to_string_lossy(), &instance.name]),
            None => instance.name.clone(),
        };
        self.start(command, &name);
        if let Err(e) = self.library.touch_instance(id) {
            glib::g_warning!("blendhub", "could not save the time of use: {e}");
        }
        self.changed();
    }

    /// Starts Blender and reports when it fails right away.
    pub fn start(self: &Rc<Self>, mut command: Command, name: &str) {
        command.current_dir(glib::home_dir());
        let mut command = blendhub_core::for_host(command);
        let mut child = match command.stdin(Stdio::null()).spawn() {
            Ok(c) => c,
            Err(e) => return self.say(&trf("Blender could not be opened: {0}", &[&e])),
        };
        self.say(&trf("Opening {0}…", &[&name]));
        let running = Rc::new(std::cell::Cell::new(true));
        if self.config.borrow().close_after_launch {
            let (state, running) = (Rc::downgrade(self), running.clone());
            // Long enough to see Blender fail right away, and to say so.
            glib::timeout_add_local_once(Duration::from_secs(3), move || {
                if let Some(state) = state.upgrade()
                    && running.get()
                {
                    state.quit_when_idle();
                }
            });
        }
        let (state, name) = (Rc::downgrade(self), name.to_owned());
        glib::spawn_future_local(async move {
            let start = Instant::now();
            let result = gio::spawn_blocking(move || child.wait()).await;
            running.set(false);
            let Some(state) = state.upgrade() else { return };
            if let Ok(Ok(status)) = result
                && !status.success()
                && start.elapsed() < Duration::from_secs(10)
            {
                state.say(&trf("{0} closed right away. Its launch options may be the cause", &[&name]));
            }
            state.changed();
            state.apply_waiting();
        });
    }

    /// Quits, unless add-ons are being changed: then once that is finished. Changes that wait for
    /// Blender to close are made the next time Blendhub opens.
    pub fn quit_when_idle(self: &Rc<Self>) {
        if self.shelf.is_changing() {
            let s = Rc::downgrade(self);
            glib::timeout_add_local_once(Duration::from_secs(1), move || {
                if let Some(s) = s.upgrade() {
                    s.quit_when_idle();
                }
            });
            return;
        }
        if let Some(app) = gio::Application::default() {
            app.quit();
        }
    }

    /// The window that messages belong to.
    pub fn window(&self) -> Option<gtk::Window> {
        self.toasts.borrow().as_ref()?.root().and_downcast()
    }

    /// What to do with a file that should be opened.
    pub fn plan(&self, file: &Path) -> Plan {
        let usable = rank(self.library.list_instances(), &self.library.list(), saved_with(file));
        if let Some(id) = self.config.borrow().choices.get(file)
            && usable.iter().any(|(i, _, _)| i.id == *id)
        {
            return Plan::Open(id.clone());
        }
        match usable.first() {
            None => Plan::Impossible,
            // An older Blender could damage the file, so that is never decided silently.
            Some((_, _, Some(Fit::Older(_)))) => Plan::Ask,
            Some(_) if self.config.borrow().ask => Plan::Ask,
            Some((best, _, _)) => Plan::Open(best.id.clone()),
        }
    }
}

pub enum Plan {
    Open(String),
    Ask,
    Impossible,
}

/// Terminal apps and what they expect before a command.
const TERMINALS: [(&str, &[&str]); 13] = [
    ("xdg-terminal-exec", &[]),
    ("ptyxis", &["--"]),
    ("kgx", &["--"]),
    ("gnome-terminal", &["--"]),
    ("konsole", &["-e"]),
    ("ghostty", &["-e"]),
    ("kitty", &[]),
    ("foot", &[]),
    ("alacritty", &["-e"]),
    ("wezterm", &["start", "--"]),
    ("xfce4-terminal", &["-x"]),
    ("tilix", &["-e"]),
    ("xterm", &["-e"]),
];

fn in_terminal(command: &Command) -> Option<Command> {
    let (terminal, before) = TERMINALS.iter().find(|(t, _)| blendhub_core::has_program(t))?;
    let mut outer = Command::new(terminal);
    outer.args(*before);
    // The window stays open, so that the last messages can be read.
    outer.args([
        "sh",
        "-c",
        "\"$@\"; printf '\\nBlender has closed. Press Enter to close this window. '; read -r _",
        "sh",
    ]);
    // Some terminals hand the command to a running service, so variables have to travel inside it.
    // `env` accepts `-u` only before the first variable.
    outer.arg("env");
    for (name, _) in command.get_envs().filter(|(_, v)| v.is_none()) {
        outer.arg("-u").arg(name);
    }
    for (name, value) in command.get_envs().filter_map(|(n, v)| Some((n, v?))) {
        let mut pair = name.to_owned();
        pair.push("=");
        pair.push(value);
        outer.arg(pair);
    }
    outer.arg(command.get_program()).args(command.get_args());
    Some(outer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_command_carries_variables() {
        if TERMINALS.iter().all(|(t, _)| glib::find_program_in_path(t).is_none()) {
            return;
        }
        let mut c = Command::new("/b/blender");
        c.env("A", "x y").env_remove("OLD").arg("/f g.blend");
        let args: Vec<_> = in_terminal(&c).unwrap().get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        let at = args.iter().position(|a| a == "env").unwrap();
        assert_eq!(args[at..], ["env", "-u", "OLD", "A=x y", "/b/blender", "/f g.blend"]);
    }
}
