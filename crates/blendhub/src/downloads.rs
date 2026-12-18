//! New versions that arrive in the Downloads folder, such as ones bought on Gumroad.

use crate::state::State;
use adw::prelude::*;
use blendhub_core::{Key, Resource};
use blendhub_core::{tr, trf};
use gtk::{gio, glib};
use std::{
    cell::RefCell,
    collections::BTreeSet,
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

/// How long the folder is watched after Get Update.
const WHILE: Duration = Duration::from_secs(60 * 60);

#[derive(Default)]
pub struct Watch {
    monitor: RefCell<Option<gio::FileMonitor>>,
    /// `None` while the Preferences ask for watching all the time.
    until: RefCell<Option<Instant>>,
    seen: RefCell<BTreeSet<(PathBuf, u64)>>,
}

pub fn folder() -> Option<PathBuf> {
    glib::user_special_dir(glib::UserDirectory::Downloads).filter(|d| d.is_dir() && *d != glib::home_dir())
}

/// Where a resource's new versions are downloaded by hand.
pub fn page_of(r: &Resource) -> Option<String> {
    r.links.product.clone().or_else(|| r.links.github.as_ref().map(|g| g.releases_url()))
}

pub fn is_gumroad(url: &str) -> bool {
    blendhub_core::host(url).is_some_and(|h| h == "gumroad.com" || h.ends_with(".gumroad.com") || h == "gum.co")
}

/// Opens the page with the new version, and adds it when it arrives.
pub fn get_update(state: &Rc<State>, key: &Key, near: &impl IsA<gtk::Widget>) {
    let Some(page) = state.entry(key).and_then(|e| e.resource).as_ref().and_then(page_of) else {
        return state.say(tr("Add a product page or GitHub project first"));
    };
    let window = near.root().and_downcast::<gtk::Window>();
    gtk::UriLauncher::new(&page).launch(window.as_ref(), gio::Cancellable::NONE, |_| {});
    match folder() {
        Some(_) => {
            watch(state, Some(WHILE));
            state.say(tr("Save the new version in your Downloads folder. Blendhub adds it when it arrives"));
        }
        None => state.say(tr("No Downloads folder was found. Add the new version with the + button")),
    }
}

/// Starts watching, or watches longer. `None` watches until the Preferences say otherwise.
pub fn watch(state: &Rc<State>, time: Option<Duration>) {
    let w = &state.shelf.downloads;
    let wanted = time.map(|t| Instant::now() + t);
    {
        let mut until = w.until.borrow_mut();
        let running = w.monitor.borrow().is_some();
        *until = match (running, *until, wanted) {
            (true, None, _) | (_, _, None) => None,
            (true, Some(a), Some(b)) => Some(a.max(b)),
            (false, _, b) => b,
        };
    }
    if let Some(t) = time {
        let s = Rc::downgrade(state);
        glib::timeout_add_local_once(t + Duration::from_secs(1), move || {
            if let Some(s) = s.upgrade() {
                stop_if_done(&s);
            }
        });
    }
    if w.monitor.borrow().is_some() {
        return;
    }
    let Some(dir) = folder() else { return };
    let monitor =
        match gio::File::for_path(&dir).monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE) {
            Ok(m) => m,
            Err(e) => return state.say(&trf("The Downloads folder cannot be watched: {0}", &[&e])),
        };
    let s = Rc::downgrade(state);
    monitor.connect_changed(move |_, file, other, event| {
        let path = match event {
            gio::FileMonitorEvent::ChangesDoneHint | gio::FileMonitorEvent::MovedIn => file.path(),
            gio::FileMonitorEvent::Renamed => other.and_then(|o| o.path()),
            _ => None,
        };
        if let (Some(s), Some(path)) = (s.upgrade(), path) {
            arrived(&s, path);
        }
    });
    *w.monitor.borrow_mut() = Some(monitor);
}

/// Stops when the time is over and the Preferences don't ask for more.
pub fn stop_if_done(state: &State) {
    let w = &state.shelf.downloads;
    let over = w.until.borrow().is_some_and(|u| Instant::now() >= u);
    if over && !state.config.borrow().watch_downloads {
        stop(state);
    }
}

pub fn stop(state: &State) {
    let w = &state.shelf.downloads;
    if let Some(m) = w.monitor.take() {
        m.cancel();
    }
    w.seen.borrow_mut().clear();
    *w.until.borrow_mut() = None;
}

fn arrived(state: &Rc<State>, path: PathBuf) {
    let usable = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip") || e.eq_ignore_ascii_case("py"));
    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    if !usable || size == 0 || !state.shelf.downloads.seen.borrow_mut().insert((path.clone(), size)) {
        return;
    }
    let (state, library) = (state.clone(), state.library.clone());
    glib::spawn_future_local(async move {
        // Some browsers write a little more after saying they are done.
        glib::timeout_future(Duration::from_millis(500)).await;
        let taken = gio::spawn_blocking(move || take(&library, &path)).await.ok().flatten();
        let Some((key, version, name)) = taken else { return };
        state.changed();
        let order = state.entry(&key).map(|e| e.updates()).unwrap_or_default();
        let text = trf("{0} {1} is in the library", &[&name, &version]);
        if order.is_empty() {
            return state.say(&text);
        }
        let s = state.clone();
        state.say_with(&text, tr("Update"), move || s.change(order.clone()));
    });
}

fn take(library: &blendhub_core::Library, path: &Path) -> Option<(Key, String, String)> {
    match library.take_download(path) {
        Ok(Some((key, s))) => Some((key, s.package.version, s.package.name)),
        Ok(None) => None,
        // Anything else that is downloaded is none of Blendhub's business.
        Err(e) => {
            glib::g_debug!("blendhub", "{}: {e}", path.display());
            None
        }
    }
}
