//! Resources as the app sees them, and the queue of changes to instances.
//!
//! All changes run one after the other, so that two of them never touch the same settings.

use crate::{secrets, state::State};
use adw::prelude::*;
use blendhub_core::{
    Cancel, Catalogs, Change, Entry, Error, Found, Key, Kind, Library, Links, Listing, Overview, Repository, Resource,
    Result, Sources, Stored, Version, listing,
};
use blendhub_core::{tr, trf, trn};
use gtk::{gio, glib};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

/// How long a repository's list counts as new.
const FRESH: Duration = Duration::from_secs(6 * 60 * 60);

/// Changes for instances, named by their IDs.
pub type Order = Vec<(String, Change)>;

#[derive(Default)]
pub struct Shelf {
    /// The build that the Welcome screen makes an instance for, once it is downloaded.
    pub first_instance: RefCell<Option<(String, blendhub_core::Start)>>,
    pub downloads: crate::downloads::Watch,
    pub catalogs: RefCell<Catalogs>,
    /// Why the last attempt to read a repository's list failed, by repository.
    pub problems: RefCell<BTreeMap<String, String>>,
    /// Tokens that were read from the keyring, by repository.
    pub tokens: RefCell<BTreeMap<String, String>>,
    pub loading: Cell<bool>,
    overview: RefCell<Option<Rc<Overview>>>,
    queue: RefCell<VecDeque<Order>>,
    /// The order that is being carried out.
    current: RefCell<Order>,
    /// What to open once an instance is ready.
    launches: RefCell<Vec<(String, Option<PathBuf>)>>,
}

impl Shelf {
    pub fn forget(&self) {
        *self.overview.borrow_mut() = None;
    }

    /// Whether this resource is being downloaded or changed somewhere.
    /// Add-ons are being changed, or wait for their turn.
    pub fn is_changing(&self) -> bool {
        !self.current.borrow().is_empty() || !self.queue.borrow().is_empty()
    }

    pub fn is_working(&self, key: &Key) -> bool {
        let here = |o: &Order| o.iter().any(|(_, c)| c.key() == key);
        here(&self.current.borrow()) || self.queue.borrow().iter().any(here)
    }

    fn is_busy(&self, id: &str) -> bool {
        let here = |o: &Order| o.iter().any(|(i, _)| i == id);
        here(&self.current.borrow()) || self.queue.borrow().iter().any(here)
    }
}

#[derive(Default)]
struct Report {
    done: Vec<(String, Change)>,
    waiting: Vec<(String, Change)>,
    failed: Vec<(String, Change, String)>,
    trouble: Vec<(String, Change, String)>,
}

impl State {
    pub fn overview(&self) -> Rc<Overview> {
        if let Some(o) = &*self.shelf.overview.borrow() {
            return o.clone();
        }
        let o = Rc::new(self.library.overview(&self.shelf.catalogs.borrow()));
        *self.shelf.overview.borrow_mut() = Some(o.clone());
        o
    }

    /// A resource by key, also one that is only on blender.org so far.
    pub fn entry(&self, key: &Key) -> Option<Entry> {
        if let Some(e) = self.overview().entry(key) {
            return Some(e.clone());
        }
        let catalogs = self.shelf.catalogs.borrow();
        let l = listing(&catalogs, key, None)?;
        Some(Entry {
            key: key.clone(),
            package: l.package.clone(),
            resource: None,
            listing: Some(l.clone()),
            places: Vec::new(),
        })
    }

    /// blender.org and the connected repositories.
    pub fn repositories(&self) -> Vec<Repository> {
        let mut list = vec![Repository::official(&self.sources)];
        list.extend(self.library.repositories());
        list
    }

    pub fn repository(&self, module: &str) -> Option<Repository> {
        self.repositories().into_iter().find(|r| r.module == module)
    }

    /// The token of a repository, once it was read from the keyring.
    pub fn token(&self, module: &str) -> Option<String> {
        self.shelf.tokens.borrow().get(module).cloned()
    }

    /// Where a resource comes from, in words.
    pub fn source_name(&self, key: &Key) -> String {
        match key.repo() {
            Key::LOCAL | Key::LEGACY => {
                let links = self.overview().entry(key).and_then(|e| e.resource.as_ref()).map(|r| r.links.clone());
                match links.unwrap_or_default() {
                    Links { product: Some(p), .. } if crate::downloads::is_gumroad(&p) => tr("Gumroad").into(),
                    Links { product: Some(_), .. } => tr("Product Page").into(),
                    Links { github: Some(_), .. } => tr("GitHub").into(),
                    _ => tr("Local").into(),
                }
            }
            module => self.repository(module).map_or_else(|| module.replace('_', " "), |r| r.name),
        }
    }

    /// Reads the lists of all repositories that are needed. Without `force`, recent ones are kept.
    pub fn load_catalogs(self: &Rc<Self>, force: bool) {
        if self.shelf.loading.replace(true) {
            return;
        }
        let state = self.clone();
        glib::spawn_future_local(async move {
            let (versions, repos) = (state.library.catalog_versions(), state.repositories());
            let wanted =
                |(m, v): &(String, Option<Version>)| versions.contains(v) && repos.iter().any(|r| r.module == *m);
            state.shelf.catalogs.borrow_mut().retain(|k, _| wanted(k));
            state.shelf.problems.borrow_mut().clear();
            for repo in &repos {
                if repo.token && state.token(&repo.module).is_none() {
                    match secrets::load(&repo.module).await {
                        Some(t) => drop(state.shelf.tokens.borrow_mut().insert(repo.module.clone(), t)),
                        None => {
                            let why = tr("Its token is missing. Enter it again").to_owned();
                            state.shelf.problems.borrow_mut().insert(repo.module.clone(), why);
                            continue;
                        }
                    }
                }
                let token = state.token(&repo.module);
                for &v in &versions {
                    let k = (repo.module.clone(), v);
                    let (sources, r) = (state.sources.clone(), repo.clone());
                    let saved = gio::spawn_blocking(move || sources.saved_catalog(&r, v)).await.ok().flatten();
                    let fresh = saved.as_ref().is_some_and(|(_, age)| *age < FRESH);
                    if let Some((list, _)) = saved {
                        // Something to look at while the new list is on its way.
                        state.shelf.catalogs.borrow_mut().entry(k.clone()).or_insert(list);
                        state.changed();
                    }
                    if fresh && !force {
                        continue;
                    }
                    let (sources, r, t) = (state.sources.clone(), repo.clone(), token.clone());
                    match gio::spawn_blocking(move || sources.catalog(&r, t.as_deref(), v)).await {
                        Ok(Ok(list)) => drop(state.shelf.catalogs.borrow_mut().insert(k, list)),
                        Ok(Err(e)) => {
                            glib::g_warning!("blendhub", "{}: {e:?}", repo.name);
                            state.shelf.problems.borrow_mut().insert(repo.module.clone(), e.to_string());
                            // The other versions would fail the same way.
                            break;
                        }
                        Err(_) => {}
                    }
                }
            }
            let (library, sources) = (state.library.clone(), state.sources.clone());
            let found = gio::spawn_blocking(move || {
                let mut found = library.check_origins();
                for (key, result) in library.check_github(&sources, force) {
                    match result {
                        Ok(Found::Added(k, s)) => found.push((k, s)),
                        Ok(_) => {}
                        Err(e) => glib::g_warning!("blendhub", "GitHub, {key}: {e}"),
                    }
                }
                found
            })
            .await
            .unwrap_or_default();
            if let Some((_, s)) = found.first() {
                let text = match found.len() {
                    1 => trf("Found {0} {1}", &[&s.package.name, &s.package.version]),
                    n => trn(
                        "Found {0} {1} and {2} more",
                        "Found {0} {1} and {2} more",
                        n as u64 - 1,
                        &[&s.package.name, &s.package.version, &(n - 1)],
                    ),
                };
                state.say(&text);
            }
            state.shelf.loading.set(false);
            state.changed();
        });
    }

    /// Reads another list when an instance uses a new Blender version, or a repository was added.
    pub fn check_catalogs(self: &Rc<Self>) {
        let versions = self.library.catalog_versions();
        let needed: BTreeSet<_> = self
            .repositories()
            .into_iter()
            .flat_map(|r| versions.iter().map(move |v| (r.module.clone(), *v)))
            .collect();
        let have: BTreeSet<_> = self.shelf.catalogs.borrow().keys().cloned().collect();
        if !needed.is_subset(&have) && self.shelf.problems.borrow().is_empty() {
            self.load_catalogs(false);
        }
    }

    /// Makes changes to instances. Those with an open Blender follow when it closes.
    pub fn change(self: &Rc<Self>, order: Order) {
        if order.is_empty() {
            return;
        }
        self.shelf.queue.borrow_mut().push_back(order);
        self.changed();
        if !self.shelf.current.borrow().is_empty() {
            return;
        }
        // The first order is taken before anything else can start a second worker.
        let Some(first) = self.shelf.queue.borrow_mut().pop_front() else { return };
        *self.shelf.current.borrow_mut() = first;
        let state = self.clone();
        // Closing the window must not stop a change halfway.
        let hold = gio::Application::default().map(|a| a.hold());
        glib::spawn_future_local(async move {
            loop {
                let order = state.shelf.current.borrow().clone();
                let report = state.carry_out(order).await;
                let next = state.shelf.queue.borrow_mut().pop_front();
                let more = next.is_some();
                *state.shelf.current.borrow_mut() = next.unwrap_or_default();
                state.changed();
                state.tell(report);
                state.open_ready();
                if !more {
                    break;
                }
            }
            drop(hold);
        });
    }

    /// Applies changes that waited for Blender to close.
    pub fn apply_waiting(self: &Rc<Self>) {
        for i in self.library.list_instances() {
            if !i.waiting.is_empty() && !self.shelf.is_busy(&i.id) && self.build_of(&i).is_some() && !i.is_in_use() {
                self.change(i.waiting.iter().map(|c| (i.id.clone(), c.clone())).collect());
            }
        }
    }

    /// Whether Blender has to wait for changes to an instance. It is opened afterwards.
    pub(crate) fn finish_changes(self: &Rc<Self>, id: &str, file: Option<&Path>) -> bool {
        let waiting = self.library.instance(id).filter(|i| !i.waiting.is_empty() && !i.is_in_use());
        if !self.shelf.is_busy(id) {
            let Some(i) = waiting.filter(|i| self.build_of(i).is_some()) else { return false };
            self.change(i.waiting.iter().map(|c| (i.id.clone(), c.clone())).collect());
        }
        self.shelf.launches.borrow_mut().push((id.to_owned(), file.map(Path::to_owned)));
        true
    }

    fn open_ready(self: &Rc<Self>) {
        let (ready, later) = self.shelf.launches.take().into_iter().partition(|(id, _)| !self.shelf.is_busy(id));
        *self.shelf.launches.borrow_mut() = later;
        let ready: Vec<(String, Option<PathBuf>)> = ready;
        for (id, file) in ready {
            self.launch_now(&id, file.as_deref());
        }
    }

    async fn carry_out(&self, order: Order) -> Report {
        let mut report = Report::default();
        let mut by_instance: BTreeMap<String, Vec<Change>> = BTreeMap::new();
        // The same file is only looked for once, also when that fails.
        let mut files: BTreeMap<(Key, String), std::result::Result<(), String>> = BTreeMap::new();
        for (id, change) in order {
            if let Change::Install { key, version } = &change {
                let wanted = (key.clone(), version.clone());
                if !files.contains_key(&wanted) {
                    let known = listing(&self.shelf.catalogs.borrow(), key, Some(version)).cloned();
                    let known = known.and_then(|l| Some((l, self.repository(key.repo())?, self.token(key.repo()))));
                    let (library, sources, w) = (self.library.clone(), self.sources.clone(), wanted.clone());
                    let got = gio::spawn_blocking(move || fetch(&library, &sources, known, &w.0, &w.1)).await;
                    let got = got.unwrap_or_else(|_| Err(Error::Change(tr("Something went wrong").into())));
                    files.insert(wanted.clone(), got.map(drop).map_err(|e| e.to_string()));
                }
                if let Err(e) = &files[&wanted] {
                    let _ = self.library.unqueue(&id, std::slice::from_ref(&change));
                    report.failed.push((id, change, e.clone()));
                    continue;
                }
            }
            by_instance.entry(id).or_default().push(change);
        }
        for (id, changes) in by_instance {
            let Some(i) = self.library.instance(&id) else { continue };
            let all = |why: &str| changes.iter().map(|c| (id.clone(), c.clone(), why.to_owned())).collect::<Vec<_>>();
            let Some(build) = self.build_of(&i) else {
                report.failed.extend(all(tr("Its Blender build is gone")));
                continue;
            };
            let (library, list) = (self.library.clone(), changes.clone());
            let result = gio::spawn_blocking(move || {
                if i.is_in_use() {
                    return Err(Error::InUse);
                }
                for old in
                    library.installed(&i, build.version).iter().filter(|o| list.iter().any(|c| *c.key() == o.key))
                {
                    // For going back. Worth a try, but no reason to stop.
                    let _ = library.keep_installed(old);
                }
                library.apply(&i, &build, &list)
            });
            match result.await.unwrap_or_else(|_| Err(Error::Change(tr("Something went wrong").into()))) {
                Ok(outcomes) => {
                    let _ = self.library.unqueue(&id, &changes);
                    for o in outcomes {
                        match (o.result, o.trouble) {
                            (Err(e), _) => report.failed.push((id.clone(), o.change, e.to_string())),
                            (_, Some(t)) => report.trouble.push((id.clone(), o.change, t)),
                            _ => report.done.push((id.clone(), o.change)),
                        }
                    }
                }
                Err(Error::InUse) => {
                    let _ = self.library.queue(&id, &changes);
                    report.waiting.extend(changes.into_iter().map(|c| (id.clone(), c)));
                }
                Err(e) => {
                    let _ = self.library.unqueue(&id, &changes);
                    report.failed.extend(all(&e.to_string()));
                }
            }
        }
        report
    }

    fn names(&self, id: &str, change: &Change) -> (String, String) {
        let name = self.entry(change.key()).map_or_else(|| change.key().id().to_owned(), |e| e.package.name);
        (name, self.library.instance(id).map_or_else(|| id.to_owned(), |i| i.name))
    }

    /// Says what happened: briefly when all went well, in full when not.
    fn tell(&self, r: Report) {
        let mut parts = Vec::new();
        if !r.done.is_empty() {
            parts.push(self.sentence(&r.done));
        }
        if !r.waiting.is_empty() {
            let who: BTreeSet<_> = r.waiting.iter().map(|(id, c)| self.names(id, c).1).collect();
            parts.push(if who.len() == 1 {
                trf("{0} follows when Blender closes", &[&who.into_iter().next().unwrap()])
            } else {
                trn(
                    "{0} instance follows when Blender closes",
                    "{0} instances follow when Blender closes",
                    who.len() as u64,
                    &[&who.len()],
                )
            });
        }
        if !parts.is_empty() {
            self.say(&parts.join(". "));
        }
        let mut lines = Vec::new();
        for (id, c, why) in &r.failed {
            let (name, instance) = self.names(id, c);
            lines.push(trf("{0} in {1}: {2}", &[&name, &instance, &why]));
        }
        if !r.failed.is_empty() {
            lines.push(tr("Nothing was changed there.").into());
        }
        for (id, c, why) in &r.trouble {
            let (name, instance) = self.names(id, c);
            let addon = self.entry(c.key()).is_none_or(|e| e.package.kind == Kind::AddOn);
            let hint = if addon {
                tr("Some add-ons only start when Blender has a window, so open it to check.")
            } else {
                tr("Open Blender to check whether it can be turned on there.")
            };
            lines.push(trf("{0} in {1} is installed, but reported: {2}. {3}", &[&name, &instance, &why, &hint]));
        }
        if lines.is_empty() {
            return;
        }
        let heading = match (r.failed.len(), r.trouble.is_empty()) {
            (0, _) => tr("Check in Blender"),
            (1, _) => tr("A Change Was Not Made"),
            _ => tr("Some Changes Were Not Made"),
        };
        let Some(window) = self.window() else {
            return glib::g_warning!("blendhub", "{heading}: {}", lines.join(" "));
        };
        let dialog = adw::AlertDialog::builder()
            .heading(heading)
            .body(lines.join("\n\n"))
            .close_response("ok")
            .default_response("ok")
            .build();
        dialog.add_response("ok", "_OK");
        dialog.present(Some(&window));
    }

    fn sentence(&self, done: &[(String, Change)]) -> String {
        let keys: BTreeSet<_> = done.iter().map(|(_, c)| c.key()).collect();
        if keys.len() > 1 {
            return trn("{0} resource changed", "{0} resources changed", keys.len() as u64, &[&keys.len()]);
        }
        let (id, change) = &done[0];
        let (name, instance) = self.names(id, change);
        let place = if done.len() == 1 {
            instance
        } else {
            trn("{0} instance", "{0} instances", done.len() as u64, &[&done.len()])
        };
        let removed = done.iter().filter(|(_, c)| matches!(c, Change::Remove { .. })).count();
        match change {
            _ if removed > 0 && removed < done.len() => trf("{0} changed in {1}", &[&name, &place]),
            Change::Remove { .. } => trf("{0} removed from {1}", &[&name, &place]),
            Change::Install { version, .. } => trf("{0} {1} is now in {2}", &[&name, &version, &place]),
        }
    }
}

/// Makes sure that a version is in the library: from blender.org, or from an instance that has it.
fn fetch(
    library: &Library,
    sources: &Sources,
    known: Option<(Listing, Repository, Option<String>)>,
    key: &Key,
    version: &str,
) -> Result<()> {
    let have = |r: &Resource| r.version(version).is_some();
    if library.resource(key).as_ref().is_some_and(have) {
        return Ok(());
    }
    if let Some((l, repo, token)) = known {
        let got = library.download_extension(sources, &repo, token.as_deref(), &l, &Cancel::default(), &|_, _| {});
        return got.map(|_: Stored| ());
    }
    let builds = library.list();
    for i in library.list_instances() {
        let Some(b) = builds.iter().find(|b| b.id == i.build) else { continue };
        if let Some(found) =
            library.installed(&i, b.version).iter().find(|x| x.key == *key && x.package.version == version)
        {
            return library.keep_installed(found);
        }
    }
    Err(Error::NotPackage(tr("This version is no longer available").into()))
}
