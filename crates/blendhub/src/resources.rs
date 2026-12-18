//! The Resources view: the library, updates, and what repositories offer.

use crate::{
    connect, downloads, resource,
    state::State,
    widgets::{kind_icon, tile},
};
use adw::prelude::*;
use blendhub_core::{Cancel, Entry, GitHub, Key, Kind, Listing, Repository, browse};
use blendhub_core::{tr, trf, trn};
use gtk::{gdk, gio, glib};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
};

/// Rows shown at first when browsing. Building all of them at once would take noticeably long.
const PART: usize = 60;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Filter {
    All,
    Updates,
    Repo(Repository),
    Local,
    /// Repositories that instances use, but that are not connected here.
    Other,
    Browse,
    /// A button for connecting a repository, Superhive when true.
    Connect(bool),
}

impl Filter {
    fn title(&self) -> String {
        match self {
            Self::All => tr("All Resources"),
            Self::Updates => tr("Updates"),
            Self::Repo(r) => &r.name,
            Self::Local => tr("Local"),
            Self::Other => tr("Other Repositories"),
            Self::Browse => tr("Blender Extensions"),
            Self::Connect(true) => tr("Connect Superhive…"),
            Self::Connect(false) => tr("Add Repository…"),
        }
        .to_owned()
    }

    fn icon(&self) -> &'static str {
        match self {
            Self::All => "view-list-symbolic",
            Self::Updates => "software-update-available-symbolic",
            Self::Repo(r) if r.is_official() => "web-browser-symbolic",
            Self::Repo(_) | Self::Other => "network-server-symbolic",
            Self::Local => "folder-symbolic",
            Self::Browse => "edit-find-symbolic",
            Self::Connect(_) => "list-add-symbolic",
        }
    }

    /// `known` names all repositories that have their own entry.
    fn holds(&self, e: &Entry, known: &[String]) -> bool {
        let repo = e.key.repo();
        let local = matches!(repo, Key::LOCAL | Key::LEGACY);
        match self {
            Self::All => true,
            Self::Updates => e.has_update() || e.waiting().is_some(),
            Self::Repo(r) => repo == r.module,
            Self::Local => local,
            Self::Other => !local && !known.iter().any(|k| k == repo),
            Self::Browse | Self::Connect(_) => false,
        }
    }
}

pub fn is_superhive(url: &str) -> bool {
    url.to_lowercase().contains("superhive")
}

pub struct ResourcesPage {
    state: Rc<State>,
    navigation: adw::NavigationView,
    split: adw::OverlaySplitView,
    sidebar: gtk::ListBox,
    filters: Rc<RefCell<Vec<Filter>>>,
    counts: RefCell<Vec<gtk::Label>>,
    stack: gtk::Stack,
    groups: gtk::Box,
    empty: adw::StatusPage,
    empty_button: gtk::Button,
    found: gtk::ListBox,
    more: gtk::Button,
    note: gtk::Label,
    query: gtk::SearchEntry,
    search_line: gtk::Box,
    filter: RefCell<Filter>,
    kind: Cell<Kind>,
    limit: Cell<usize>,
    needle: RefCell<String>,
}

impl ResourcesPage {
    pub fn new(state: Rc<State>, navigation: adw::NavigationView) -> Rc<Self> {
        let sidebar = gtk::ListBox::builder().css_classes(["navigation-sidebar"]).build();
        let filters: Rc<RefCell<Vec<Filter>>> = Rc::default();
        let headers = filters.clone();
        sidebar.set_header_func(move |row, before| {
            let list = headers.borrow();
            let (here, before) = (list.get(row.index() as usize), before.and_then(|b| list.get(b.index() as usize)));
            let text = match (here, before) {
                (Some(Filter::Repo(_)), Some(b)) if !matches!(b, Filter::Repo(_)) => tr("Sources"),
                (Some(Filter::Browse), _) => tr("Find More"),
                _ => return row.set_header(None::<&gtk::Widget>),
            };
            let label = gtk::Label::builder().label(text).xalign(0.0).css_classes(["heading", "dim-label"]).build();
            label.set_margin_top(18);
            label.set_margin_bottom(6);
            label.set_margin_start(12);
            row.set_header(Some(&label));
        });
        let side = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&sidebar).build();

        let groups = column();
        let empty = adw::StatusPage::builder().vexpand(true).build();
        let empty_button = gtk::Button::builder().halign(gtk::Align::Center).css_classes(["pill"]).build();
        empty.set_child(Some(&empty_button));

        let query =
            gtk::SearchEntry::builder().placeholder_text(tr("Search extensions.blender.org")).hexpand(true).build();
        let kinds = gtk::Box::builder().css_classes(["linked"]).build();
        let top = gtk::Box::builder().spacing(12).build();
        top.append(&query);
        top.append(&kinds);
        let found = list();
        let note = gtk::Label::builder().wrap(true).css_classes(["dim-label"]).build();
        let more = gtk::Button::builder().label(tr("Show More")).halign(gtk::Align::Center).build();
        let offers = column();
        offers.append(&top);
        offers.append(&found);
        offers.append(&note);
        offers.append(&more);

        let stack = gtk::Stack::new();
        stack.add_named(&scrolled(&groups), Some("library"));
        stack.add_named(&empty, Some("empty"));
        stack.add_named(&scrolled(&offers), Some("browse"));

        // In a narrow window the sidebar hides behind this button.
        let choose = gtk::Button::builder().halign(gtk::Align::Start).css_classes(["flat"]).build();
        choose.set_margin_top(6);
        choose.set_margin_start(6);
        let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        content.append(&choose);
        content.append(&stack);
        let split = adw::OverlaySplitView::builder()
            .sidebar(&side)
            .content(&content)
            .min_sidebar_width(200.0)
            .max_sidebar_width(230.0)
            .build();
        split.bind_property("collapsed", &choose, "visible").sync_create().build();
        choose.connect_clicked({
            let split = split.downgrade();
            move |_| {
                if let Some(s) = split.upgrade() {
                    s.set_show_sidebar(true);
                }
            }
        });

        let page = Rc::new(Self {
            state,
            navigation,
            split,
            sidebar,
            filters,
            counts: RefCell::default(),
            stack,
            groups,
            empty,
            empty_button,
            found,
            more,
            note,
            query,
            search_line: top,
            filter: RefCell::new(Filter::All),
            kind: Cell::new(Kind::AddOn),
            limit: Cell::new(PART),
            needle: RefCell::default(),
        });

        let mut first: Option<gtk::ToggleButton> = None;
        for (kind, name) in
            [(Kind::AddOn, tr("Add-ons")), (Kind::Theme, tr("Themes")), (Kind::AssetLibrary, tr("Assets"))]
        {
            let b = gtk::ToggleButton::builder().label(name).active(first.is_none()).build();
            b.set_group(first.as_ref());
            let weak = Rc::downgrade(&page);
            b.connect_toggled(move |b| {
                if let Some(p) = weak.upgrade().filter(|_| b.is_active()) {
                    p.kind.set(kind);
                    p.limit.set(PART);
                    p.show_offers();
                }
            });
            kinds.append(&b);
            first.get_or_insert(b);
        }
        let weak = Rc::downgrade(&page);
        page.query.connect_search_changed(move |_| {
            if let Some(p) = weak.upgrade() {
                p.limit.set(PART);
                p.show_offers();
            }
        });
        let weak = Rc::downgrade(&page);
        page.more.connect_clicked(move |_| {
            if let Some(p) = weak.upgrade() {
                p.limit.set(p.limit.get() + 4 * PART);
                p.show_offers();
            }
        });
        let weak = Rc::downgrade(&page);
        page.empty_button.connect_clicked(move |_| {
            if let Some(p) = weak.upgrade() {
                p.select(Filter::Browse);
            }
        });
        let (weak, label) = (Rc::downgrade(&page), choose);
        page.sidebar.connect_row_selected(move |_, row| {
            let (Some(p), Some(row)) = (weak.upgrade(), row) else { return };
            let Some(f) = p.filters.borrow().get(row.index() as usize).cloned() else { return };
            label.set_child(Some(&adw::ButtonContent::builder().icon_name(f.icon()).label(f.title()).build()));
            *p.filter.borrow_mut() = f;
            if p.split.is_collapsed() {
                p.split.set_show_sidebar(false);
            }
            p.show();
        });
        let weak = Rc::downgrade(&page);
        page.sidebar.connect_row_activated(move |_, row| {
            let Some(p) = weak.upgrade() else { return };
            let Some(Filter::Connect(shop)) = p.filters.borrow().get(row.index() as usize).cloned() else { return };
            p.connect(shop, None);
        });
        page.split.add_controller(drop_target(&page.state, &page.navigation, || {}));
        page.fill_sidebar();
        page.select(Filter::All);

        let weak = Rc::downgrade(&page);
        page.state.connect_changed(move || {
            if let Some(p) = weak.upgrade().filter(|p| p.split.is_mapped()) {
                p.show();
            }
        });
        // Nothing is built for a view that nobody looks at.
        let weak = Rc::downgrade(&page);
        page.split.connect_map(move |_| {
            if let Some(p) = weak.upgrade() {
                p.show();
            }
        });
        page
    }

    /// The widget that collapses in a narrow window.
    pub fn widget(&self) -> &adw::OverlaySplitView {
        &self.split
    }

    /// Stands upright in a narrow window.
    pub fn search_line(&self) -> &gtk::Box {
        &self.search_line
    }

    pub fn search(&self, text: &str) {
        *self.needle.borrow_mut() = text.trim().to_lowercase();
        if *self.filter.borrow() == Filter::Browse {
            self.query.set_text(text);
        } else if self.split.is_mapped() {
            self.show_library();
        }
    }

    pub fn browse(&self) {
        self.select(Filter::Browse);
    }

    fn select(&self, f: Filter) {
        let at = self.filters.borrow().iter().position(|x| *x == f).unwrap_or(0);
        self.sidebar.select_row(self.sidebar.row_at_index(at as i32).as_ref());
    }

    fn wanted_filters(&self) -> Vec<Filter> {
        let repos = self.state.repositories();
        let shop = repos.iter().any(|r| is_superhive(&r.url) || is_superhive(&r.name));
        let mut list = vec![Filter::All, Filter::Updates];
        list.extend(repos.into_iter().map(Filter::Repo));
        list.extend([Filter::Local, Filter::Other, Filter::Browse]);
        if !shop {
            list.push(Filter::Connect(true));
        }
        list.push(Filter::Connect(false));
        list
    }

    /// Builds the sidebar again when repositories were connected or removed.
    fn fill_sidebar(&self) {
        let wanted = self.wanted_filters();
        if *self.filters.borrow() == wanted {
            return;
        }
        *self.filters.borrow_mut() = wanted.clone();
        self.sidebar.remove_all();
        let mut counts = Vec::new();
        for f in &wanted {
            let line = gtk::Box::builder().spacing(12).margin_top(9).margin_bottom(9).build();
            line.append(&gtk::Image::from_icon_name(f.icon()));
            let title = gtk::Label::builder().label(f.title()).xalign(0.0).hexpand(true);
            line.append(&title.ellipsize(gtk::pango::EllipsizeMode::End).build());
            let count = gtk::Label::builder().css_classes(["dim-label", "numeric"]).build();
            line.append(&count);
            counts.push(count);
            let row = gtk::ListBoxRow::builder().child(&line).build();
            if let Filter::Connect(_) = f {
                row.set_selectable(false);
                line.add_css_class("dim-label");
            }
            self.sidebar.append(&row);
        }
        *self.counts.borrow_mut() = counts;
        let current = self.filter.borrow().clone();
        let current = match current {
            // A repository can have been renamed.
            Filter::Repo(r) => wanted.iter().find(|f| matches!(f, Filter::Repo(w) if w.module == r.module)).cloned(),
            f => Some(f),
        };
        self.select(current.filter(|f| wanted.contains(f)).unwrap_or(Filter::All));
    }

    fn known(&self) -> Vec<String> {
        self.state.repositories().into_iter().map(|r| r.module).collect()
    }

    fn show(&self) {
        self.fill_sidebar();
        let (overview, known) = (self.state.overview(), self.known());
        for (f, label) in self.filters.borrow().iter().zip(self.counts.borrow().iter()) {
            let n = overview.entries.iter().filter(|e| f.holds(e, &known)).count();
            label.set_label(&if n == 0 { String::new() } else { n.to_string() });
            if *f == Filter::Other {
                let row = label.ancestor(gtk::ListBoxRow::static_type()).unwrap();
                row.set_visible(n > 0);
            }
        }
        if *self.filter.borrow() == Filter::Browse { self.show_offers() } else { self.show_library() }
    }

    /// Opens the dialog for connecting a repository, or for a new token.
    fn connect(&self, shop: bool, existing: Option<Repository>) {
        let weak = self.sidebar.downgrade();
        let filters = Rc::downgrade(&self.filters);
        connect::dialog(&self.state, &self.split, shop, existing, move |repo| {
            let (Some(sidebar), Some(filters)) = (weak.upgrade(), filters.upgrade()) else { return };
            let at = filters.borrow().iter().position(|f| matches!(f, Filter::Repo(r) if r.module == repo.module));
            if let Some(at) = at {
                sidebar.select_row(sidebar.row_at_index(at as i32).as_ref());
            }
        });
    }

    fn show_library(&self) {
        let overview = self.state.overview();
        let (filter, needle, known) = (self.filter.borrow().clone(), self.needle.borrow().clone(), self.known());
        let hit = |e: &&Entry| e.package.name.to_lowercase().contains(&needle);
        let entries: Vec<&Entry> = overview.entries.iter().filter(|e| filter.holds(e, &known)).filter(hit).collect();
        let problems = self.state.shelf.problems.borrow().clone();
        let connected = match &filter {
            Filter::Repo(r) if !r.is_official() => Some(r.clone()),
            _ => None,
        };
        if entries.is_empty() && connected.is_none() {
            let (icon, title, text, button) = match filter {
                _ if !needle.is_empty() => ("edit-find-symbolic", tr("No Matches"), "", ""),
                Filter::Updates if !problems.is_empty() => {
                    ("network-offline-symbolic", tr("Could Not Check for Updates"), tr("Press F5 to try again"), "")
                }
                Filter::Updates if self.state.shelf.loading.get() => {
                    ("view-refresh-symbolic", tr("Checking for Updates…"), "", "")
                }
                Filter::Updates => ("object-select-symbolic", tr("Everything Is Up to Date"), "", ""),
                Filter::Local => (
                    "folder-symbolic",
                    tr("Nothing Local Yet"),
                    tr("Drop an add-on, theme or asset library here, or use the + button"),
                    "",
                ),
                _ => (
                    "application-x-addon-symbolic",
                    tr("No Resources Yet"),
                    tr("Drop an add-on, theme or asset library here, or look through Blender’s own collection"),
                    tr("Browse Blender Extensions"),
                ),
            };
            self.empty.set_icon_name(Some(icon));
            self.empty.set_title(title);
            self.empty.set_description(Some(text));
            self.empty_button.set_label(button);
            self.empty_button.set_visible(!button.is_empty());
            return self.stack.set_visible_child_name("empty");
        }
        while let Some(c) = self.groups.first_child() {
            self.groups.remove(&c);
        }
        if let Some(r) = &connected {
            self.groups.append(&self.repo_status(r, problems.get(&r.module)));
        }
        let (updates, rest): (Vec<&Entry>, Vec<&Entry>) =
            entries.into_iter().partition(|e| e.has_update() || e.waiting().is_some());
        if !updates.is_empty() {
            let all = gtk::Button::builder().label(tr("Update All")).css_classes(["suggested-action"]).build();
            let order: Vec<_> = updates.iter().flat_map(|e| e.updates()).collect();
            all.set_visible(!order.is_empty());
            all.set_sensitive(!updates.iter().all(|e| self.state.shelf.is_working(&e.key)));
            let state = self.state.clone();
            all.connect_clicked(move |_| state.change(order.clone()));
            self.group(tr("Updates"), &updates, Some(&all));
        }
        if !rest.is_empty() {
            let title = if updates.is_empty() { filter.title() } else { tr("Up to Date").into() };
            let title = if connected.is_some() && updates.is_empty() { tr("In the Library").into() } else { title };
            self.group(&title, &rest, None);
        }
        if let Some(r) = &connected {
            self.available(r);
        } else {
            for (module, p) in &problems {
                let shown = match &filter {
                    Filter::Repo(r) => r.module == *module,
                    _ => true,
                };
                if !shown {
                    continue;
                }
                let name = self.state.repository(module).map_or_else(|| module.clone(), |r| r.name);
                let text = trf("{0}: {1}. Updates from there may be missing. Press F5 to try again", &[&name, &p]);
                self.groups.append(&gtk::Label::builder().label(text).wrap(true).css_classes(["dim-label"]).build());
            }
        }
        self.stack.set_visible_child_name("library");
    }

    /// The state of a connected repository, with its actions.
    fn repo_status(&self, r: &Repository, problem: Option<&String>) -> gtk::ListBox {
        let address = r.url.split(['?', '#']).next().unwrap_or_default().to_owned();
        let state = match problem {
            Some(p) => p.clone(),
            None if self.state.shelf.loading.get() => tr("Checking…").into(),
            None => tr("Connected").into(),
        };
        let row = adw::ActionRow::builder().title(state).subtitle(address).use_markup(false).build();
        row.add_prefix(&gtk::Image::from_icon_name(if problem.is_some() {
            "dialog-warning-symbolic"
        } else {
            "network-server-symbolic"
        }));
        if problem.is_some() {
            row.add_css_class("error");
        }
        let token = gtk::Button::builder().label(tr("Change Token…")).valign(gtk::Align::Center).build();
        if problem.is_some() && r.token {
            token.add_css_class("suggested-action");
        }
        token.set_visible(r.token);
        let (page_split, state, repo) = (self.split.clone(), self.state.clone(), r.clone());
        let (sidebar, filters) = (self.sidebar.downgrade(), Rc::downgrade(&self.filters));
        token.connect_clicked(move |_| {
            let (sidebar, filters) = (sidebar.clone(), filters.clone());
            connect::dialog(&state, &page_split, is_superhive(&repo.url), Some(repo.clone()), move |r| {
                let (Some(sidebar), Some(filters)) = (sidebar.upgrade(), filters.upgrade()) else { return };
                let at = filters.borrow().iter().position(|f| matches!(f, Filter::Repo(x) if x.module == r.module));
                sidebar.select_row(at.and_then(|at| sidebar.row_at_index(at as i32)).as_ref());
            });
        });
        let remove =
            gtk::Button::builder().label(tr("Disconnect…")).valign(gtk::Align::Center).css_classes(["flat"]).build();
        let (state, repo, split) = (self.state.clone(), r.clone(), self.split.clone());
        remove.connect_clicked(move |_| {
            drop(glib::spawn_future_local(connect::disconnect(state.clone(), repo.clone(), split.clone())))
        });
        row.add_suffix(&token);
        row.add_suffix(&remove);
        let list = list();
        list.append(&row);
        list
    }

    /// What a connected repository offers that is not in the library yet.
    fn available(&self, r: &Repository) {
        let catalogs = self.state.shelf.catalogs.borrow();
        let overview = self.state.overview();
        let needle = self.needle.borrow().clone();
        let fresh: Vec<&Listing> = browse(&catalogs, &r.module)
            .into_iter()
            .filter(|l| Key::new(&r.module, &l.package.id).is_some_and(|k| overview.entry(&k).is_none()))
            .filter(|l| l.package.name.to_lowercase().contains(&needle))
            .collect();
        let group = adw::PreferencesGroup::builder().title(tr("Not in the Library Yet")).build();
        if is_superhive(&r.url) {
            group.set_description(Some(tr("Purchases that are Blender extensions. Older add-ons are added as files")));
        }
        let rows = list();
        for l in &fresh {
            rows.append(&self.offer_row(l, &overview));
        }
        group.add(&rows);
        group.set_visible(!fresh.is_empty());
        self.groups.append(&group);
        let nothing = catalogs.iter().all(|((m, _), list)| *m != r.module || list.is_empty());
        if nothing && overview.entries.iter().all(|e| e.key.repo() != r.module) {
            let text = if self.state.shelf.problems.borrow().contains_key(&r.module) {
                ""
            } else if self.state.shelf.loading.get() {
                tr("Loading…")
            } else {
                tr("Nothing here yet")
            };
            self.groups.append(&gtk::Label::builder().label(text).wrap(true).css_classes(["dim-label"]).build());
        }
    }

    fn offer_row(&self, l: &Listing, overview: &blendhub_core::Overview) -> adw::ActionRow {
        let p = &l.package;
        let key = Key::new(&l.repo, &p.id).unwrap_or_else(|| Key::new(Key::OFFICIAL, "unknown").unwrap());
        let row = adw::ActionRow::builder()
            .title(&p.name)
            .subtitle(&p.tagline)
            .use_markup(false)
            .subtitle_lines(2)
            .activatable(true)
            .build();
        row.add_prefix(&gtk::Image::from_icon_name(kind_icon(p.kind)));
        if self.state.shelf.is_working(&key) {
            row.add_suffix(&gtk::Spinner::builder().spinning(true).build());
        } else if overview.entry(&key).is_some() {
            row.add_suffix(&gtk::Label::builder().label(tr("In Library")).css_classes(["dim-label"]).build());
        } else {
            let get = gtk::Button::builder().label(tr("Install…")).valign(gtk::Align::Center).build();
            get.set_sensitive(l.blocked.is_none());
            let (state, key) = (self.state.clone(), key.clone());
            get.connect_clicked(move |b| resource::choose(&state, &key, None, b));
            row.add_suffix(&get);
        }
        let (state, navigation) = (self.state.clone(), self.navigation.clone());
        row.connect_activated(move |_| resource::open(&state, &navigation, &key));
        row
    }

    fn group(&self, title: &str, entries: &[&Entry], suffix: Option<&gtk::Button>) {
        let group = adw::PreferencesGroup::builder().title(title).build();
        group.set_header_suffix(suffix);
        let rows = list();
        for e in entries {
            rows.append(&self.row(e));
        }
        group.add(&rows);
        self.groups.append(&group);
    }

    fn row(&self, e: &Entry) -> adw::ActionRow {
        let versions = e.versions();
        let mut version = if versions.len() > 1 {
            trf("{0} to {1}", &[&(versions[0]), &(versions[versions.len() - 1])])
        } else {
            versions[0].to_owned()
        };
        if let Some(new) = e.places.iter().filter_map(|p| p.wanted(&e.key)).next_back() {
            version += &format!(" → {new}");
        } else if let Some(new) = e.waiting() {
            version += &trf(" → {0} to download", &[&new]);
        } else if e.places.iter().any(|p| p.update.is_some() && p.is_pinned(&e.key)) {
            version += tr(" pinned");
        }
        let row = adw::ActionRow::builder()
            .title(&e.package.name)
            .subtitle(format!("{version} • {}", self.state.source_name(&e.key)))
            .use_markup(false)
            .activatable(true)
            .build();
        let icon = gtk::Image::from_icon_name(kind_icon(e.package.kind));
        icon.set_tooltip_text(Some(e.package.kind.name()));
        row.add_prefix(&icon);
        let tiles = gtk::Box::builder().spacing(3).valign(gtk::Align::Center).build();
        for p in &e.places {
            let t = tile(&p.blender.series(), &p.instance);
            if p.version.is_none() {
                t.set_opacity(0.5);
                t.set_tooltip_text(Some(&trf("{0}, when Blender closes", &[&p.instance.name])));
            }
            tiles.append(&t);
        }
        row.add_suffix(&tiles);
        if self.state.shelf.is_working(&e.key) {
            row.add_suffix(&gtk::Spinner::builder().spinning(true).tooltip_text(tr("Working…")).build());
        } else if e.has_update() {
            let update = gtk::Button::builder().label(tr("Update")).valign(gtk::Align::Center).build();
            update.reset_relation(gtk::AccessibleRelation::LabelledBy);
            update.update_property(&[gtk::accessible::Property::Label(&format!(
                "{}, {}",
                tr("Update"),
                e.package.name
            ))]);
            let (state, order) = (self.state.clone(), e.updates());
            update.connect_clicked(move |_| state.change(order.clone()));
            row.add_suffix(&update);
        } else if e.waiting().is_some() {
            let get = gtk::Button::builder().label(tr("Get Update")).valign(gtk::Align::Center).build();
            get.reset_relation(gtk::AccessibleRelation::LabelledBy);
            get.update_property(&[gtk::accessible::Property::Label(&format!(
                "{}, {}",
                tr("Get Update"),
                e.package.name
            ))]);
            let (state, key) = (self.state.clone(), e.key.clone());
            get.connect_clicked(move |b| downloads::get_update(&state, &key, b));
            row.add_suffix(&get);
        }
        let (state, navigation, key) = (self.state.clone(), self.navigation.clone(), e.key.clone());
        row.connect_activated(move |_| resource::open(&state, &navigation, &key));
        row
    }

    fn show_offers(&self) {
        let needle = self.query.text().trim().to_lowercase();
        let catalogs = self.state.shelf.catalogs.borrow();
        let hit = |l: &&Listing| {
            let p = &l.package;
            p.kind == self.kind.get()
                && (needle.is_empty()
                    || p.name.to_lowercase().contains(&needle)
                    || p.tagline.to_lowercase().contains(&needle)
                    || p.tags.iter().any(|t| t.to_lowercase() == needle))
        };
        let mut list: Vec<&Listing> = browse(&catalogs, Key::OFFICIAL).into_iter().filter(hit).collect();
        // A match in the name counts more than one in the description.
        list.sort_by_key(|l| !l.package.name.to_lowercase().contains(&needle));
        self.found.remove_all();
        let overview = self.state.overview();
        for l in list.iter().take(self.limit.get()) {
            self.found.append(&self.offer_row(l, &overview));
        }
        self.found.set_visible(!list.is_empty());
        self.more.set_visible(list.len() > self.limit.get());
        let nothing = catalogs.iter().all(|((m, _), list)| m != Key::OFFICIAL || list.is_empty());
        let note = match self.state.shelf.problems.borrow().get(Key::OFFICIAL) {
            Some(p) if nothing => trf("{0}. Press F5 to try again", &[&p]),
            _ if nothing && self.state.shelf.loading.get() => tr("Loading…").into(),
            _ if list.is_empty() => tr("No matches").into(),
            Some(p) => trf("{0}. This is the last list that was received", &[&p]),
            None if list.len() > self.limit.get() => trf("{0} of {1}", &[&(self.limit.get()), &(list.len())]),
            None => String::new(),
        };
        self.note.set_visible(!note.is_empty());
        self.note.set_label(&note);
        self.stack.set_visible_child_name("browse");
    }
}

fn column() -> gtk::Box {
    gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(24)
        .margin_top(24)
        .margin_bottom(24)
        .margin_start(18)
        .margin_end(18)
        .build()
}

fn list() -> gtk::ListBox {
    gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build()
}

fn scrolled(child: &gtk::Box) -> gtk::ScrolledWindow {
    let clamp = adw::Clamp::builder().maximum_size(760).child(child).build();
    gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&clamp).build()
}

/// Adds files and folders to the library, and offers to install them when it was one.
pub fn add_files(state: &Rc<State>, navigation: &adw::NavigationView, paths: Vec<PathBuf>) {
    let (state, navigation, library) = (state.clone(), navigation.clone(), state.library.clone());
    glib::spawn_future_local(async move {
        let count = paths.len();
        let results =
            gio::spawn_blocking(move || paths.into_iter().map(|p| (library.add_local(&p), p)).collect::<Vec<_>>());
        let (mut added, mut failed) = (Vec::new(), Vec::new());
        for (result, path) in results.await.unwrap_or_default() {
            match result {
                Ok((key, stored)) => added.push((key, stored.package)),
                Err(e) => {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    failed.push(format!("{name}: {e}"));
                }
            }
        }
        state.changed();
        match failed.as_slice() {
            [] if count == 1 => {
                state.say(&trf("{0} {1} is in the library", &[&(added[0].1.name), &(added[0].1.version)]))
            }
            [] => state.say(&trn(
                "{0} resource is in the library",
                "{0} resources are in the library",
                count as u64,
                &[&count],
            )),
            [one] => state.say(one),
            _ => state.say(&trf("{0} of {1} could not be added. {2}", &[&(failed.len()), &count, &(failed[0])])),
        }
        if let (1, [(key, _)]) = (count, added.as_slice()) {
            resource::open(&state, &navigation, key);
            if !state.overview().instances.is_empty() {
                resource::choose(&state, key, None, &navigation);
            }
        }
    });
}

/// Accepts files and folders. `dropped` runs when some arrived.
fn drop_target(state: &Rc<State>, navigation: &adw::NavigationView, dropped: impl Fn() + 'static) -> gtk::DropTarget {
    let target = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
    let (state, navigation) = (state.clone(), navigation.downgrade());
    target.connect_drop(move |_, value, _, _| {
        let (Some(n), Ok(files)) = (navigation.upgrade(), value.get::<gdk::FileList>()) else { return false };
        let paths: Vec<_> = files.files().iter().filter_map(|f| f.path()).collect();
        let any = !paths.is_empty();
        if any {
            dropped();
            add_files(&state, &n, paths);
        }
        any
    });
    target
}

pub fn add_dialog(state: &Rc<State>, navigation: &adw::NavigationView) {
    let dialog = adw::Dialog::builder().title(tr("Add Resource")).content_width(460).build();
    let file = gtk::Button::builder().label(tr("Choose File…")).css_classes(["pill", "suggested-action"]).build();
    let folder = gtk::Button::builder().label(tr("Choose Folder…")).css_classes(["pill"]).build();
    let buttons = gtk::Box::builder().spacing(12).halign(gtk::Align::Center).build();
    buttons.append(&file);
    buttons.append(&folder);
    let github =
        adw::EntryRow::builder().title(tr("Or a GitHub Project, Such as owner/name")).show_apply_button(true).build();
    let online = adw::PreferencesGroup::builder().margin_top(24).build();
    online.add(&github);
    let inner = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
    inner.append(&buttons);
    inner.append(&online);
    let status = adw::StatusPage::builder()
        .icon_name("application-x-addon-symbolic")
        .title(tr("Drop an Add-on, Theme or Asset Library Here"))
        .description(tr("A zip, a Python file or a folder"))
        .child(&inner)
        .css_classes(["compact"])
        .build();
    let view = adw::ToolbarView::builder().content(&status).build();
    view.add_top_bar(&adw::HeaderBar::new());
    let d = dialog.downgrade();
    let target = drop_target(state, navigation, move || {
        if let Some(d) = d.upgrade() {
            d.close();
        }
    });
    view.add_controller(target);
    dialog.set_child(Some(&view));

    let pick = |button: &gtk::Button, folders: bool| {
        let (state, navigation, dialog) = (state.clone(), navigation.clone(), dialog.downgrade());
        button.connect_clicked(move |b| {
            let (state, navigation, dialog) = (state.clone(), navigation.clone(), dialog.clone());
            let window = b.root().and_downcast::<gtk::Window>();
            glib::spawn_future_local(async move {
                let chooser = gtk::FileDialog::builder().title(tr("Add Resource")).build();
                let paths: Vec<PathBuf> = if folders {
                    chooser
                        .select_folder_future(window.as_ref())
                        .await
                        .ok()
                        .and_then(|f| f.path())
                        .into_iter()
                        .collect()
                } else {
                    let filter = gtk::FileFilter::new();
                    filter.set_name(Some(tr("Add-ons, Themes and Asset Libraries")));
                    filter.add_suffix("zip");
                    filter.add_suffix("py");
                    chooser.set_default_filter(Some(&filter));
                    let files = chooser.open_multiple_future(window.as_ref()).await.ok();
                    let files = files.into_iter().flat_map(|l| l.iter::<gio::File>().flatten().collect::<Vec<_>>());
                    files.filter_map(|f| f.path()).collect()
                };
                if !paths.is_empty() {
                    if let Some(d) = dialog.upgrade() {
                        d.close();
                    }
                    add_files(&state, &navigation, paths);
                }
            });
        });
    };
    pick(&file, false);
    pick(&folder, true);
    let (s, n, d) = (state.clone(), navigation.clone(), dialog.downgrade());
    github.connect_apply(move |row| {
        let Some(project) = GitHub::parse(&row.text()) else {
            row.add_css_class("error");
            return s.say(tr("Enter a project as owner/name, or its address on github.com"));
        };
        row.remove_css_class("error");
        row.set_sensitive(false);
        let (s, n, d, row) = (s.clone(), n.clone(), d.clone(), row.clone());
        glib::spawn_future_local(async move {
            let (library, sources) = (s.library.clone(), s.sources.clone());
            let result = gio::spawn_blocking(move || library.add_github(&sources, &project, &Cancel::default())).await;
            row.set_sensitive(true);
            match result {
                Ok(Ok((key, stored))) => {
                    if let Some(d) = d.upgrade() {
                        d.close();
                    }
                    s.changed();
                    s.say(&trf("{0} {1} is in the library", &[&stored.package.name, &stored.package.version]));
                    resource::open(&s, &n, &key);
                    if !s.overview().instances.is_empty() {
                        resource::choose(&s, &key, None, &n);
                    }
                }
                Ok(Err(e)) => s.say(&trf("It could not be added: {0}", &[&e])),
                Err(_) => {}
            }
        });
    });
    dialog.present(Some(navigation));
}
