//! The Instances view: a card for each instance, and recent files below.

use crate::{
    desktop, details, dialogs, open_with,
    state::State,
    widgets::{add_action, color_class, day, short_path, tile},
};
use adw::prelude::*;
use blendhub_core::{InstalledBuild, Instance, running_instances};
use blendhub_core::{tr, trf};
use gtk::{gio, glib};
use std::{cell::RefCell, path::PathBuf, rc::Rc};

const RECENT: usize = 5;

/// Everything the view shows. It is only built again when this differs.
#[derive(PartialEq)]
struct Shown {
    instances: Vec<Instance>,
    builds: Vec<InstalledBuild>,
    running: Vec<String>,
    recent: Vec<(PathBuf, Instance)>,
    needle: String,
}

pub struct InstancesPage {
    state: Rc<State>,
    navigation: adw::NavigationView,
    widget: gtk::Stack,
    cards: gtk::FlowBox,
    files: gtk::ListBox,
    files_group: adw::PreferencesGroup,
    empty: adw::StatusPage,
    empty_button: gtk::Button,
    needle: RefCell<String>,
    shown: RefCell<Option<Shown>>,
}

impl InstancesPage {
    pub fn new(state: Rc<State>, navigation: adw::NavigationView) -> Rc<Self> {
        let cards = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .homogeneous(true)
            .css_classes(["cards"])
            .min_children_per_line(1)
            .max_children_per_line(4)
            .column_spacing(18)
            .row_spacing(18)
            .build();
        let files =
            gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
        let files_group = adw::PreferencesGroup::builder().title(tr("Recent Files")).build();
        files_group.add(&files);
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(30)
            .margin_top(24)
            .margin_bottom(24)
            .margin_start(18)
            .margin_end(18)
            .build();
        content.append(&cards);
        content.append(&files_group);
        let clamp = adw::Clamp::builder().maximum_size(1000).child(&content).build();
        let scroller = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&clamp).build();

        let empty = adw::StatusPage::new();
        let empty_button =
            gtk::Button::builder().halign(gtk::Align::Center).css_classes(["pill", "suggested-action"]).build();
        empty.set_child(Some(&empty_button));
        let widget = gtk::Stack::new();
        widget.add_named(&scroller, Some("content"));
        widget.add_named(&empty, Some("empty"));

        let page = Rc::new(Self {
            state,
            navigation,
            widget,
            cards,
            files,
            files_group,
            empty,
            empty_button,
            needle: RefCell::default(),
            shown: RefCell::default(),
        });
        let weak = Rc::downgrade(&page);
        page.state.connect_changed(move || {
            if let Some(p) = weak.upgrade() {
                p.show();
            }
        });
        // Notices a Blender that was opened or closed, and files used in it.
        let weak = Rc::downgrade(&page);
        glib::timeout_add_seconds_local(3, move || {
            let Some(p) = weak.upgrade() else { return glib::ControlFlow::Break };
            if p.widget.is_mapped() && p.widget.root().and_downcast::<gtk::Window>().is_some_and(|w| w.is_active()) {
                p.show();
                p.state.apply_waiting();
            }
            glib::ControlFlow::Continue
        });
        page.show();
        page
    }

    pub fn widget(&self) -> &gtk::Stack {
        &self.widget
    }

    pub fn search(self: &Rc<Self>, text: &str) {
        *self.needle.borrow_mut() = text.trim().to_lowercase();
        self.show();
    }

    pub fn show(self: &Rc<Self>) {
        let now = Shown {
            instances: self.state.library.list_instances(),
            builds: self.state.library.list(),
            running: running_instances(),
            recent: self.state.library.recent_files(),
            needle: self.needle.borrow().clone(),
        };
        if self.shown.borrow().as_ref() == Some(&now) {
            return;
        }
        if now.instances.is_empty() {
            let ready = now.builds.iter().any(|b| !b.is_missing());
            self.empty.set_icon_name(Some("view-grid-symbolic"));
            self.empty.set_title(if ready { tr("No Instances Yet") } else { tr("Welcome to Blendhub") });
            self.empty.set_description(Some(if ready {
                tr("An instance is a Blender with its own settings and add-ons")
            } else {
                tr("Download Blender, or add one that is already on this computer")
            }));
            self.empty_button.set_label(if ready { tr("New Instance…") } else { tr("Go to Builds") });
            self.empty_button.set_action_name(Some(if ready { "win.new-instance" } else { "win.show-builds" }));
            self.widget.set_visible_child_name("empty");
        } else {
            self.cards.remove_all();
            // A fixed order by name would be calmer, but the last used one belongs in front.
            for (n, i) in now.instances.iter().filter(|i| i.name.to_lowercase().contains(&now.needle)).enumerate() {
                let build = now.builds.iter().find(|b| b.id == i.build && !b.is_missing());
                self.cards.append(&self.card(i, build, now.running.contains(&i.id), n == 0));
            }
            let mut child = self.cards.first_child();
            while let Some(c) = child {
                c.set_focusable(false);
                child = c.next_sibling();
            }
            self.files.remove_all();
            let matching = now.recent.iter().filter(|(f, _)| {
                f.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase().contains(&now.needle))
            });
            for (file, instance) in matching.take(RECENT) {
                let build = now.builds.iter().find(|b| b.id == instance.build);
                self.files.append(&self.file_row(file, instance, build));
            }
            self.files_group.set_visible(self.files.first_child().is_some());
            self.widget.set_visible_child_name("content");
        }
        *self.shown.borrow_mut() = Some(now);
    }

    fn card(self: &Rc<Self>, i: &Instance, build: Option<&InstalledBuild>, running: bool, first: bool) -> gtk::Box {
        let line = gtk::Box::builder().build();
        line.append(
            &gtk::Label::builder().label(build.map_or(String::new(), |b| b.badge())).xalign(0.0).hexpand(true).build(),
        );
        line.append(&gtk::Label::new(running.then_some(tr("Running"))));
        let number = gtk::Label::builder()
            .label(build.map_or("?".into(), |b| b.number()))
            .xalign(0.0)
            .css_classes(["instance-number", "numeric"])
            .build();
        let inside = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
        inside.append(&line);
        inside.append(&number);
        let top = gtk::Button::builder()
            .child(&inside)
            .tooltip_text(tr("Details"))
            .css_classes(["flat", "instance-top", &color_class(i.color)])
            .build();
        if let Some(class) = crate::style::banner_class(i) {
            top.add_css_class(&class);
        }
        let what = build.map_or_else(|| tr("Build missing").to_owned(), |b| b.title());
        top.update_property(&[gtk::accessible::Property::Label(&trf("{0}, {1}, details", &[&i.name, &what]))]);

        let name = gtk::Label::builder()
            .label(&i.name)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(16)
            .tooltip_text(&i.name)
            .css_classes(["title-4"])
            .build();
        let about = match (build, i.last_used.and_then(day)) {
            (None, _) => tr("Its build is gone").to_owned(),
            (_, None) => tr("Not used yet").to_owned(),
            (_, Some(d)) if Some(&d) == day(glib::DateTime::now_utc().map_or(0, |n| n.to_unix())).as_ref() => {
                tr("Used today").to_owned()
            }
            (_, Some(d)) => trf("Used {0}", &[&d]),
        };
        let about = gtk::Label::builder().label(&about).xalign(0.0).css_classes(["dim-label"]).build();
        let launch = gtk::Button::builder().label(tr("Launch")).sensitive(build.is_some()).build();
        launch.reset_relation(gtk::AccessibleRelation::LabelledBy);
        launch.update_property(&[gtk::accessible::Property::Label(&trf("Launch {0}", &[&i.name]))]);
        if first {
            launch.add_css_class("suggested-action");
        }
        let space = gtk::Box::builder().hexpand(true).build();
        let more = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .menu_model(&instance_menu(true))
            .tooltip_text(tr("More Actions"))
            .css_classes(["flat"])
            .build();
        more.update_property(&[gtk::accessible::Property::Label(&trf("More actions for {0}", &[&i.name]))]);
        let buttons = gtk::Box::builder().margin_top(9).build();
        buttons.append(&launch);
        buttons.append(&space);
        buttons.append(&more);
        let bottom = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(3)
            .margin_top(12)
            .margin_bottom(12)
            .margin_start(18)
            .margin_end(12)
            .build();
        bottom.append(&name);
        bottom.append(&about);
        bottom.append(&buttons);

        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .width_request(200)
            .overflow(gtk::Overflow::Hidden)
            .css_classes(["card"])
            .build();
        card.append(&top);
        card.append(&bottom);

        launch.connect_clicked({
            let (state, id) = (self.state.clone(), i.id.clone());
            move |_| state.launch(&id, None)
        });
        top.connect_clicked({
            let (page, id) = (Rc::downgrade(self), i.id.clone());
            move |_| {
                if let Some(p) = page.upgrade() {
                    details::open(&p.state, &p.navigation, &id);
                }
            }
        });
        card.insert_action_group("instance", Some(&instance_actions(&self.state, &self.navigation, i)));
        card
    }

    fn file_row(
        self: &Rc<Self>,
        file: &std::path::Path,
        i: &Instance,
        build: Option<&InstalledBuild>,
    ) -> adw::ActionRow {
        let folder = file.parent().map(short_path).unwrap_or_default();
        let changed = file
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .and_then(|t| day(t.as_secs() as i64));
        let row = adw::ActionRow::builder()
            .title(file.file_name().unwrap_or_default().to_string_lossy())
            .subtitle(match changed {
                Some(d) => format!("{folder} • {d}"),
                None => folder,
            })
            .use_markup(false)
            .build();
        row.add_suffix(&tile(&build.map_or("?".into(), |b| b.number()), i));
        row.add_suffix(
            &gtk::Label::builder().label(&i.name).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(14).build(),
        );
        let open = gtk::Button::builder().label(tr("Open")).valign(gtk::Align::Center).build();
        let (state, file, id) = (self.state.clone(), file.to_owned(), i.id.clone());
        open.connect_clicked(move |b| {
            // The row names the instance. The chooser still comes when files should be asked about.
            if desktop::opens_blend_files()
                && state.config.borrow().ask
                && !state.config.borrow().choices.contains_key(&file)
            {
                open_with::dialog(&state, &file, Some(&id), b);
            } else {
                state.launch(&id, Some(&file));
            }
        });
        row.add_suffix(&open);
        row
    }
}

/// Actions on an instance, for its card and its page.
pub fn instance_menu(with_details: bool) -> gio::Menu {
    let menu = gio::Menu::new();
    let section = gio::Menu::new();
    if with_details {
        section.append(Some(tr("_Details")), Some("instance.details"));
        section.append(Some(tr("_Launch Options…")), Some("instance.options"));
    }
    section.append(Some(tr("D_uplicate")), Some("instance.duplicate"));
    section.append(Some(tr("Show in _App List")), Some("instance.entry"));
    menu.append_section(None, &section);
    let section = gio::Menu::new();
    section.append(Some(tr("Move to _Trash…")), Some("instance.trash"));
    menu.append_section(None, &section);
    menu
}

pub fn instance_actions(state: &Rc<State>, navigation: &adw::NavigationView, i: &Instance) -> gio::SimpleActionGroup {
    let group = gio::SimpleActionGroup::new();
    let (s, n, id) = (state.clone(), navigation.downgrade(), i.id.clone());
    add_action(&group, "details", move || {
        if let Some(n) = n.upgrade() {
            details::open(&s, &n, &id);
        }
    });
    let (s, n, id) = (state.clone(), navigation.downgrade(), i.id.clone());
    add_action(&group, "options", move || {
        if let (Some(n), Some(i)) = (n.upgrade(), s.library.instance(&id)) {
            dialogs::launch_options(&s, &i, &n);
        }
    });
    let (s, id) = (state.clone(), i.id.clone());
    add_action(&group, "duplicate", move || duplicate(&s, &id));
    let (s, n, id) = (state.clone(), navigation.downgrade(), i.id.clone());
    add_action(&group, "trash", move || {
        if let (Some(n), Some(i)) = (n.upgrade(), s.library.instance(&id)) {
            glib::spawn_future_local(trash(s.clone(), i, n));
        }
    });
    let entry = gio::SimpleAction::new_stateful("entry", None, &desktop::has_entry(i).to_variant());
    let (s, id) = (state.clone(), i.id.clone());
    entry.connect_activate(move |action, _| {
        let Some(i) = s.library.instance(&id) else { return };
        if desktop::has_entry(&i) {
            desktop::remove_entry(&i);
            s.say(&trf("{0} removed from the app list", &[&i.name]));
        } else if let Err(e) = desktop::add_entry(&i) {
            s.say(&trf("Could not add it: {0}", &[&e]));
        } else {
            s.say(&trf("{0} added to the app list", &[&i.name]));
        }
        action.set_state(&desktop::has_entry(&i).to_variant());
    });
    group.add_action(&entry);
    group
}

fn duplicate(state: &Rc<State>, id: &str) {
    let Some(i) = state.library.instance(id) else { return };
    let Some(build) = state.build_of(&i) else { return state.say(tr("Choose another build for it first")) };
    let (state, library) = (state.clone(), state.library.clone());
    glib::spawn_future_local(async move {
        // Settings can hold large asset libraries, so copying may take a while.
        match gio::spawn_blocking(move || library.duplicate_instance(&i, build.version)).await {
            Ok(Ok(copy)) => state.say(&trf("{0} created", &[&copy.name])),
            Ok(Err(e)) => state.say(&e.to_string()),
            Err(_) => state.say(tr("Something went wrong")),
        }
        state.changed();
    });
}

async fn trash(state: Rc<State>, i: Instance, near: adw::NavigationView) {
    if i.is_running() {
        return state.say(tr("Close this Blender first"));
    }
    let body = match i.settings {
        blendhub_core::Settings::Private => {
            tr("Its settings and add-ons go to the trash. The Blender build and .blend files stay.")
        }
        blendhub_core::Settings::Shared => tr("Blender settings, builds and .blend files stay."),
    };
    let dialog = adw::AlertDialog::builder()
        .heading(trf("Move “{0}” to Trash?", &[&i.name]))
        .body(body)
        .close_response("cancel")
        .default_response("cancel")
        .build();
    dialog.add_responses(&[("cancel", tr("_Cancel")), ("trash", tr("_Move to Trash"))]);
    dialog.set_response_appearance("trash", adw::ResponseAppearance::Destructive);
    if dialog.choose_future(Some(&near)).await != "trash" {
        return;
    }
    match gio::File::for_path(&i.folder).trash_future(glib::Priority::DEFAULT).await {
        Ok(()) => {
            desktop::remove_entry(&i);
            state.set_config(|c| c.choices.retain(|_, id| *id != i.id));
            state.say(&trf("{0} moved to trash", &[&i.name]));
        }
        Err(e) => state.say(&trf("Could not move to trash: {0}", &[&e])),
    }
    state.changed();
}
