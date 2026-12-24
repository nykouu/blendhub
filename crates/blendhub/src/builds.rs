//! The Builds view: what is installed, what is being downloaded, and what can be.

use crate::{
    state::State,
    widgets::{day, open_folder, short_path, tile},
};
use adw::prelude::*;
use blendhub_core::{
    Cancel, Channel, Error, Fork, InstalledBuild, Progress, RemoteBuild, Sources, install, is_running,
};
use blendhub_core::{tr, trf};
use gtk::{gio, glib};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    process::Command,
    rc::Rc,
};

/// Lists that are fetched together.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum List {
    Releases,
    Daily,
    Experimental,
    Forks,
}

/// The buttons above the available builds.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Channel(Channel),
    Forks,
}

impl Tab {
    const ALL: [Self; 5] = [
        Self::Channel(Channel::Stable),
        Self::Channel(Channel::Lts),
        Self::Channel(Channel::Daily),
        Self::Channel(Channel::Experimental),
        Self::Forks,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Channel(c) => c.name(),
            Self::Forks => tr("Forks"),
        }
    }

    fn list(self) -> List {
        match self {
            Self::Channel(c) => list_of(Fork::Blender, c),
            Self::Forks => List::Forks,
        }
    }

    fn holds(self, b: &RemoteBuild) -> bool {
        match self {
            Self::Channel(c) => b.fork == Fork::Blender && b.channel == c,
            Self::Forks => b.fork != Fork::Blender,
        }
    }
}

fn list_of(fork: Fork, channel: Channel) -> List {
    match (fork, channel) {
        (Fork::Bforartists | Fork::Upbge, _) => List::Forks,
        (_, Channel::Stable | Channel::Lts) => List::Releases,
        (_, Channel::Daily) => List::Daily,
        (_, Channel::Experimental) => List::Experimental,
    }
}

enum Fetched {
    Loading,
    Ready(Vec<RemoteBuild>),
    Failed(String),
}

struct Job {
    build: RemoteBuild,
    cancel: Cancel,
    /// `None` while waiting for another download.
    progress: Option<Progress>,
    row: JobRow,
}

#[derive(Clone)]
struct JobRow {
    row: adw::PreferencesRow,
    status: gtk::Label,
    bar: gtk::ProgressBar,
    cancel: gtk::Button,
}

type ProgressWatcher = Box<dyn Fn(Option<f64>)>;

pub struct BuildsPage {
    state: Rc<State>,
    sources: Sources,
    widget: gtk::ScrolledWindow,
    installed: gtk::ListBox,
    available: gtk::ListBox,
    available_header: gtk::Box,
    message: gtk::Stack,
    failure: adw::StatusPage,
    empty: adw::StatusPage,
    tab: Cell<Tab>,
    lists: RefCell<HashMap<List, Fetched>>,
    /// Running job first, then the waiting ones.
    jobs: RefCell<VecDeque<Job>>,
    needle: RefCell<String>,
    watcher: RefCell<Option<ProgressWatcher>>,
}

fn boxed_list() -> gtk::ListBox {
    gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build()
}

impl BuildsPage {
    pub fn new(state: Rc<State>, sources: Sources) -> Rc<Self> {
        let installed = boxed_list();
        let installed_group = adw::PreferencesGroup::builder().title(tr("Installed")).build();
        installed_group.add(&installed);

        let available = boxed_list();
        let spinner = gtk::Spinner::builder()
            .spinning(true)
            .width_request(32)
            .height_request(32)
            .margin_top(36)
            .margin_bottom(36)
            .build();
        let failure = adw::StatusPage::builder().title(tr("Could Not Load Builds")).css_classes(["compact"]).build();
        let retry =
            gtk::Button::builder().label(tr("Try Again")).halign(gtk::Align::Center).css_classes(["pill"]).build();
        failure.set_child(Some(&retry));
        let empty = adw::StatusPage::builder().css_classes(["compact"]).build();
        let message = gtk::Stack::builder().vhomogeneous(false).build();
        message.add_named(&available, Some("list"));
        message.add_named(&spinner, Some("loading"));
        message.add_named(&failure, Some("failure"));
        message.add_named(&empty, Some("empty"));

        let channels = gtk::Box::builder()
            .css_classes(["linked"])
            .valign(gtk::Align::Center)
            .hexpand(false)
            .hexpand_set(true)
            .build();
        let title =
            gtk::Label::builder().label(tr("Available")).hexpand(true).xalign(0.0).css_classes(["heading"]).build();
        let available_header = gtk::Box::builder().spacing(12).build();
        available_header.append(&title);
        available_header.append(&channels);
        let available_group = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
        available_group.append(&available_header);
        available_group.append(&message);

        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(24)
            .margin_top(24)
            .margin_bottom(24)
            .margin_start(12)
            .margin_end(12)
            .build();
        content.append(&installed_group);
        content.append(&available_group);
        let clamp = adw::Clamp::builder().maximum_size(720).child(&content).build();
        let widget = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&clamp).build();

        let page = Rc::new(Self {
            state,
            sources,
            widget,
            installed,
            available,
            available_header,
            message,
            failure,
            empty,
            tab: Cell::new(Tab::Channel(Channel::Stable)),
            lists: RefCell::default(),
            jobs: RefCell::default(),
            needle: RefCell::default(),
            watcher: RefCell::default(),
        });

        let weak = Rc::downgrade(&page);
        page.state.connect_changed(move || {
            if let Some(p) = weak.upgrade() {
                p.show();
            }
        });

        let mut first: Option<gtk::ToggleButton> = None;
        for tab in Tab::ALL {
            let button = gtk::ToggleButton::builder().label(tab.name()).hexpand(true).build();
            if tab == Tab::Forks {
                button.set_tooltip_text(Some(tr("Bforartists and UPBGE, programs made from Blender")));
            }
            button.set_group(first.as_ref());
            let weak = Rc::downgrade(&page);
            button.connect_toggled(move |b| {
                if let Some(p) = weak.upgrade().filter(|_| b.is_active()) {
                    p.tab.set(tab);
                    p.fetch_if_new(tab.list());
                    p.show_available();
                }
            });
            channels.append(&button);
            if first.is_none() {
                button.set_active(true);
                first = Some(button);
            }
        }
        let weak = Rc::downgrade(&page);
        retry.connect_clicked(move |_| {
            if let Some(p) = weak.upgrade() {
                p.fetch(p.tab.get().list());
            }
        });
        page
    }

    pub fn widget(&self) -> &gtk::ScrolledWindow {
        &self.widget
    }

    /// Holds the title and the channel buttons. Stacked vertically in narrow windows.
    pub fn available_header(&self) -> &gtk::Box {
        &self.available_header
    }

    /// Calls `f` with the share of the running download, or `None` when nothing runs.
    pub fn connect_progress(&self, f: impl Fn(Option<f64>) + 'static) {
        *self.watcher.borrow_mut() = Some(Box::new(f));
    }

    pub fn search(self: &Rc<Self>, text: &str) {
        *self.needle.borrow_mut() = text.trim().to_lowercase();
        self.show();
    }

    /// Reads the library again and asks blender.org for news.
    pub fn refresh(self: &Rc<Self>) {
        let mut wanted = vec![self.tab.get().list()];
        // Installed daily builds need their list to tell whether a newer one exists.
        for b in self.state.library.list().iter().filter(|b| b.external.is_none() && b.channel == Channel::Daily) {
            wanted.push(list_of(b.fork, b.channel));
        }
        wanted.sort_by_key(|l| *l as u8);
        wanted.dedup();
        // Lists read earlier are dropped, so they are read again when their tab is opened.
        self.lists.borrow_mut().retain(|l, f| wanted.contains(l) || matches!(f, Fetched::Loading));
        for list in wanted {
            self.fetch(list);
        }
        self.show();
    }

    fn fetch_if_new(self: &Rc<Self>, list: List) {
        if !self.lists.borrow().contains_key(&list) {
            self.fetch(list);
        }
    }

    fn fetch(self: &Rc<Self>, list: List) {
        if matches!(self.lists.borrow().get(&list), Some(Fetched::Loading)) {
            return;
        }
        self.lists.borrow_mut().insert(list, Fetched::Loading);
        self.show_available();
        let (page, sources) = (self.clone(), self.sources.clone());
        glib::spawn_future_local(async move {
            let found = gio::spawn_blocking(move || match list {
                List::Releases => sources.releases(),
                List::Daily => sources.daily(),
                List::Experimental => sources.experimental(),
                // One fork that cannot be reached should not hide the other.
                List::Forks => {
                    let all: Vec<_> = [Fork::Bforartists, Fork::Upbge].into_iter().map(|f| sources.forks(f)).collect();
                    if all.iter().all(Result::is_err) {
                        all.into_iter().next().unwrap()
                    } else {
                        Ok(all.into_iter().flatten().flatten().collect())
                    }
                }
            })
            .await
            .unwrap_or_else(|_| Err(Error::Format("internal error".into())));
            let found = match found {
                Ok(builds) => Fetched::Ready(builds),
                Err(e) => {
                    glib::g_warning!("blendhub", "build list: {e:?}");
                    Fetched::Failed(e.to_string())
                }
            };
            page.lists.borrow_mut().insert(list, found);
            page.show();
        });
    }

    fn matches(&self, title: &str, version: &str, channel: Channel) -> bool {
        let needle = self.needle.borrow();
        needle.is_empty() || format!("{title} {version} {}", channel.name()).to_lowercase().contains(&*needle)
    }

    fn show(self: &Rc<Self>) {
        self.show_installed();
        self.show_available();
    }

    fn show_installed(self: &Rc<Self>) {
        self.installed.remove_all();
        let jobs = self.jobs.borrow();
        for job in jobs.iter() {
            self.installed.append(&job.row.row);
        }
        for build in self.state.library.list() {
            let updating = jobs.iter().any(|j| j.build.id() == build.id);
            if !updating && self.matches(&build.title(), &build.version.to_string(), build.channel) {
                self.installed.append(&self.installed_row(build));
            }
        }
        if self.installed.first_child().is_none() {
            let nothing =
                if self.needle.borrow().is_empty() { tr("No Blender installed yet") } else { tr("No matches") };
            let label = gtk::Label::builder().label(nothing).css_classes(["dim-label"]).height_request(58).build();
            self.installed
                .append(&adw::PreferencesRow::builder().title(nothing).activatable(false).child(&label).build());
        }
    }

    /// A newer daily build of the same branch, if the list has one.
    fn newer(&self, build: &InstalledBuild) -> Option<RemoteBuild> {
        if build.external.is_some() {
            return None;
        }
        match self.lists.borrow().get(&list_of(build.fork, build.channel)) {
            Some(Fetched::Ready(list)) => list
                .iter()
                .find(|r| r.id() == build.id && (r.hash.is_none() || r.hash != build.hash) && r.date > build.date)
                .cloned(),
            _ => None,
        }
    }

    fn installed_row(self: &Rc<Self>, build: InstalledBuild) -> adw::PreferencesRow {
        let mut facts = vec![build.channel.name().to_owned()];
        if let Some(folder) = &build.external {
            facts = vec![short_path(folder)];
        } else if matches!(build.channel, Channel::Daily | Channel::Experimental) {
            facts.extend((!build.branch.is_empty()).then(|| trf("{0} branch", &[&build.branch])));
            facts.extend(build.date.and_then(day).map(|d| trf("built {0}", &[&d])));
        }
        let newer = self.newer(&build);
        let missing = build.is_missing();
        if missing {
            facts = vec![tr("The files are gone").into()];
        } else if newer.is_some() {
            facts.push(tr("newer build available").into());
        } else if build.fork == Fork::Blender && build.version.is_vintage() {
            facts.push(tr("may not start on current systems").into());
        }
        let number = if build.fork == Fork::Blender { build.version.to_string() } else { build.number() };
        let (row, text, end) = build_row(&number, &build.title());
        let status = subtitle(&facts.join(" • "));
        if missing {
            status.add_css_class("error");
        }
        text.append(&status);

        for i in self.state.library.list_instances().iter().filter(|i| i.build == build.id) {
            end.append(&tile(&i.name, i));
        }
        if let Some(newer) = newer {
            let update = gtk::Button::builder().label(tr("Update")).valign(gtk::Align::Center).build();
            let page = Rc::downgrade(self);
            update.connect_clicked(move |_| {
                if let Some(p) = page.upgrade() {
                    p.enqueue(newer.clone());
                }
            });
            end.append(&update);
        }

        let menu = gio::Menu::new();
        let section = gio::Menu::new();
        if !missing {
            section.append(Some(tr("_New Instance…")), Some("build.instance"));
            section.append(Some(tr("_Launch Without Instance")), Some("build.launch"));
            section.append(Some(tr("_Open Folder")), Some("build.open"));
        }
        menu.append_section(None, &section);
        let section = gio::Menu::new();
        let in_library = build.external.is_none() && !missing;
        section.append(
            Some(if in_library { tr("Move to _Trash…") } else { tr("_Remove from List") }),
            Some("build.remove"),
        );
        menu.append_section(None, &section);
        let more = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .menu_model(&menu)
            .tooltip_text(tr("More Actions"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        end.append(&more);

        let actions = gio::SimpleActionGroup::new();
        let add = |name: &str, run: fn(&Rc<Self>, &InstalledBuild)| {
            let a = gio::SimpleAction::new(name, None);
            let (page, build) = (Rc::downgrade(self), build.clone());
            a.connect_activate(move |_, _| {
                if let Some(p) = page.upgrade() {
                    run(&p, &build);
                }
            });
            actions.add_action(&a);
        };
        add("instance", |p, b| crate::dialogs::new_instance(&p.state, Some(&b.id), &p.widget));
        add("launch", |p, b| p.state.start(Command::new(b.program()), &b.full_name()));
        add("open", |p, b| open_folder(&p.widget, &b.folder));
        add("remove", |p, b| p.remove(b));
        row.insert_action_group("build", Some(&actions));
        row
    }

    fn show_available(self: &Rc<Self>) {
        let lists = self.lists.borrow();
        let tab = self.tab.get();
        let builds = match lists.get(&tab.list()) {
            None | Some(Fetched::Loading) => return self.message.set_visible_child_name("loading"),
            Some(Fetched::Failed(why)) => {
                self.failure.set_description(Some(&glib::markup_escape_text(why)));
                return self.message.set_visible_child_name("failure");
            }
            Some(Fetched::Ready(builds)) => builds,
        };
        self.available.remove_all();
        let installed = self.state.library.list();
        let jobs = self.jobs.borrow();
        for build in builds.iter().filter(|b| tab.holds(b)) {
            if !self.matches(&build.title(), &build.version.to_string(), build.channel) {
                continue;
            }
            let (row, text, end) = build_row(&number_of(build), &build.title());
            let mut facts = Vec::new();
            if build.fork != Fork::Blender {
                facts.push(if build.channel == Channel::Daily {
                    trf("{0} alpha", &[&build.label])
                } else {
                    tr("Release").into()
                });
            }
            facts.extend(
                (!build.branch.is_empty() && build.fork == Fork::Blender).then(|| trf("{0} branch", &[&build.branch])),
            );
            facts.extend(build.date.and_then(day));
            facts.extend(build.size.map(|s| glib::format_size(s).to_string()));
            if build.fork == Fork::Blender && build.version.is_vintage() {
                facts.push(tr("may not start on current systems").into());
            }
            if !facts.is_empty() {
                text.append(&subtitle(&facts.join(" • ")));
            }
            let mine = installed.iter().find(|i| i.external.is_none() && i.id == build.id() && !i.is_missing());
            let (label, enabled) = if let Some(job) = jobs.iter().find(|j| j.build.id() == build.id()) {
                (if job.progress.is_some() { tr("Downloading") } else { tr("Queued") }, false)
            } else {
                match mine {
                    Some(i) if self.newer(i).is_some() => (tr("Update"), true),
                    Some(_) => (tr("Installed"), false),
                    None => (tr("Download"), true),
                }
            };
            let button = gtk::Button::builder().label(label).sensitive(enabled).valign(gtk::Align::Center).build();
            button.reset_relation(gtk::AccessibleRelation::LabelledBy);
            button.update_property(&[gtk::accessible::Property::Label(&format!("{label}, {}", build.title()))]);
            let (page, build) = (Rc::downgrade(self), build.clone());
            button.connect_clicked(move |_| {
                if let Some(p) = page.upgrade() {
                    p.enqueue(build.clone());
                }
            });
            end.append(&button);
            self.available.append(&row);
        }
        if self.available.first_child().is_some() {
            return self.message.set_visible_child_name("list");
        }
        let (title, text) = if self.needle.borrow().is_empty() {
            let text = match tab {
                Tab::Forks => tr("Bforartists and UPBGE offer no builds for this computer at the moment").into(),
                Tab::Channel(c) => {
                    trf("blender.org offers no {0} builds for Linux at the moment", &[&(c.name().to_lowercase())])
                }
            };
            (tr("No Builds Right Now"), text)
        } else {
            (tr("No Matches"), tr("Try another version number or name").into())
        };
        self.empty.set_title(title);
        self.empty.set_description(Some(&text));
        self.message.set_visible_child_name("empty");
    }

    pub fn enqueue(self: &Rc<Self>, build: RemoteBuild) {
        if self.jobs.borrow().iter().any(|j| j.build.id() == build.id()) {
            return;
        }
        let cancel = Cancel::default();
        let row = job_row(&build);
        row.cancel.connect_clicked({
            let (page, cancel, id) = (Rc::downgrade(self), cancel.clone(), build.id());
            move |button| {
                cancel.cancel();
                button.set_sensitive(false);
                // A waiting download ends here, a running one ends itself.
                if let Some(p) = page.upgrade() {
                    p.jobs.borrow_mut().retain(|j| j.build.id() != id || j.progress.is_some());
                    p.show();
                }
            }
        });
        self.jobs.borrow_mut().push_back(Job { build, cancel, progress: None, row });
        self.show();
        self.start_next();
    }

    fn start_next(self: &Rc<Self>) {
        let (build, cancel) = {
            let mut jobs = self.jobs.borrow_mut();
            let Some(job) = jobs.front_mut().filter(|j| j.progress.is_none()) else { return };
            job.progress = Some(Progress::Downloading { done: 0, total: None });
            job.row.update(&Progress::Downloading { done: 0, total: None });
            (job.build.clone(), job.cancel.clone())
        };
        self.announce();
        self.show_available();
        let (send, receive) = async_channel::unbounded();
        let (library, sources, wanted) = (self.state.library.clone(), self.sources.clone(), build.clone());
        let work = gio::spawn_blocking(move || {
            install(&sources, &library, &wanted, &cancel, &|p| {
                let _ = send.send_blocking(p);
            })
        });
        let page = self.clone();
        glib::spawn_future_local(async move {
            while let Ok(progress) = receive.recv().await {
                if let Some(job) = page.jobs.borrow_mut().front_mut() {
                    job.row.update(&progress);
                    job.progress = Some(progress);
                }
                page.announce();
            }
            let result = work.await.unwrap_or_else(|_| Err(Error::Format("internal error".into())));
            page.jobs.borrow_mut().pop_front();
            let name = if build.fork == Fork::Blender { trf("Blender {0}", &[&build.version]) } else { build.title() };
            let promised = page.state.shelf.first_instance.borrow().clone();
            if let (Ok(b), Some((id, start))) = (&result, promised)
                && b.id == id
            {
                page.state.shelf.first_instance.take();
                crate::welcome::first_instance(&page.state, b, start);
            }
            match result {
                Ok(b) if b.verified => page.say(&trf("{0} is ready", &[&name])),
                Ok(_) => page.say(&trf("{0} is ready, but no checksum was published for it", &[&name])),
                Err(Error::Cancelled) => page.say(tr("Download stopped. It continues where it left off next time")),
                Err(e) => {
                    glib::g_warning!("blendhub", "{name}: {e:?}");
                    page.say(&format!("{name}: {e}"));
                }
            }
            page.state.changed();
            page.announce();
            page.start_next();
        });
    }

    fn announce(&self) {
        let share = self.jobs.borrow().front().map(|j| match j.progress {
            Some(Progress::Downloading { done, total: Some(t) }) if t > 0 => done as f64 / t as f64,
            Some(Progress::Verifying(_) | Progress::Unpacking(_)) => 1.0,
            _ => 0.0,
        });
        if let Some(f) = &*self.watcher.borrow() {
            f(share);
        }
    }

    fn say(&self, text: &str) {
        self.state.say(text);
    }

    pub fn choose_existing(self: &Rc<Self>) {
        let dialog = gtk::FileDialog::builder().title(tr("Choose a Blender Folder")).accept_label(tr("Add")).build();
        let page = self.clone();
        let window = self.widget.root().and_downcast::<gtk::Window>();
        glib::spawn_future_local(async move {
            let Ok(folder) = dialog.select_folder_future(window.as_ref()).await else { return };
            let Some(path) = folder.path() else { return page.say(tr("Choose a folder on this computer")) };
            page.add_existing(path).await;
        });
    }

    async fn add_existing(self: &Rc<Self>, path: std::path::PathBuf) {
        let library = self.state.library.clone();
        match gio::spawn_blocking(move || library.add_existing(&path)).await {
            Ok(Ok(b)) => self.say(&trf("{0} is in the list", &[&(b.full_name())])),
            Ok(Err(e)) => self.say(&e.to_string()),
            Err(_) => self.say(tr("Something went wrong")),
        }
        self.state.changed();
    }

    fn remove(self: &Rc<Self>, build: &InstalledBuild) {
        if build.external.is_some() || build.is_missing() {
            if let Err(e) = self.state.library.forget(build) {
                self.say(&e.to_string());
            }
            return self.state.changed();
        }
        let (page, build) = (self.clone(), build.clone());
        glib::spawn_future_local(async move {
            if is_running(&build.folder) {
                return page.say(tr("Close this Blender first"));
            }
            let users: Vec<String> = page
                .state
                .library
                .list_instances()
                .into_iter()
                .filter(|i| i.build == build.id)
                .map(|i| i.name)
                .collect();
            let body = if users.is_empty() {
                tr("Blender settings and files are not affected.").to_owned()
            } else {
                trf(
                    "Used by {0}. Settings stay, but another build has to be chosen before launching.",
                    &[&(users.join(", "))],
                )
            };
            let dialog = adw::AlertDialog::builder()
                .heading(trf("Move {0} to Trash?", &[&(build.full_name())]))
                .body(body)
                .close_response("cancel")
                .default_response("cancel")
                .build();
            dialog.add_responses(&[("cancel", tr("_Cancel")), ("trash", tr("_Move to Trash"))]);
            dialog.set_response_appearance("trash", adw::ResponseAppearance::Destructive);
            if dialog.choose_future(Some(&page.widget)).await != "trash" {
                return;
            }
            match gio::File::for_path(&build.folder).trash_future(glib::Priority::DEFAULT).await {
                Ok(()) => {
                    let _ = page.state.library.forget(&build);
                    page.say(&trf("{0} moved to trash", &[&(build.full_name())]));
                }
                Err(e) => page.say(&trf("Could not move to trash: {0}", &[&e])),
            }
            page.state.changed();
        });
    }
}

/// A row with the version in front. Returns the row, the box for texts and the box for buttons.
fn build_row(version: &str, title: &str) -> (adw::PreferencesRow, gtk::Box, gtk::Box) {
    let number = gtk::Label::builder().label(version).width_chars(6).xalign(0.0).css_classes(["build-version"]).build();
    let text = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(3)
        .hexpand(true)
        .valign(gtk::Align::Center)
        .build();
    text.append(&gtk::Label::builder().label(title).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build());
    let end = gtk::Box::builder().spacing(6).build();
    let line = gtk::Box::builder().spacing(12).css_classes(["build-row"]).build();
    line.append(&number);
    line.append(&text);
    line.append(&end);
    let row = adw::PreferencesRow::builder().title(title).activatable(false).child(&line).build();
    (row, text, end)
}

fn subtitle(text: &str) -> gtk::Label {
    gtk::Label::builder().label(text).xalign(0.0).wrap(true).css_classes(["caption", "dim-label"]).build()
}

/// The number in front of a row: "5.3.1", or a fork's own version.
fn number_of(build: &RemoteBuild) -> String {
    match (build.fork, build.channel) {
        (Fork::Blender, _) => build.version.to_string(),
        _ => build.label.clone(),
    }
}

fn job_row(build: &RemoteBuild) -> JobRow {
    let (row, text, end) = build_row(&number_of(build), &build.title());
    let status = subtitle(tr("Waiting for another download"));
    status.add_css_class("numeric");
    let bar = gtk::ProgressBar::builder().margin_top(3).margin_bottom(3).build();
    let cancel = gtk::Button::builder()
        .icon_name("window-close-symbolic")
        .tooltip_text(tr("Cancel Download"))
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    text.append(&status);
    text.append(&bar);
    end.append(&cancel);
    JobRow { row, status, bar, cancel }
}

impl JobRow {
    fn update(&self, progress: &Progress) {
        let (text, share) = match *progress {
            Progress::Downloading { done: 0, .. } => (tr("Connecting…").into(), 0.0),
            Progress::Downloading { done, total: Some(total) } if total > 0 => (
                trf("Downloading, {0} of {1}", &[&(glib::format_size(done)), &(glib::format_size(total))]),
                done as f64 / total as f64,
            ),
            Progress::Downloading { done, .. } => (trf("Downloading, {0}", &[&(glib::format_size(done))]), 0.0),
            Progress::Verifying(s) => (tr("Checking for damage…").into(), s),
            Progress::Unpacking(s) => (tr("Unpacking…").into(), s),
        };
        self.status.set_label(&text);
        self.bar.set_fraction(share.clamp(0.0, 1.0));
    }
}
