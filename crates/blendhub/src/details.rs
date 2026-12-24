//! The page of one instance.

use crate::{
    desktop, dialogs,
    instances::{instance_actions, instance_menu},
    resource,
    state::State,
    style::banner_class,
    widgets::{color_buttons, color_class, kind_icon, open_folder, replace_content},
};
use adw::prelude::*;
use blendhub_core::{Entry, Fork, InstalledBuild, Instance, Settings};
use blendhub_core::{tr, trf};
use gtk::{gio, glib};
use std::{cell::RefCell, rc::Rc};

/// What the page shows. The resources come with whether they are being changed.
type Shown = (Instance, Vec<InstalledBuild>, Vec<(Entry, bool)>);

pub fn open(state: &Rc<State>, navigation: &adw::NavigationView, id: &str) {
    let Some(instance) = state.library.instance(id) else { return };
    let holder = adw::Bin::new();
    let more = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .menu_model(&instance_menu(false))
        .tooltip_text(tr("More Actions"))
        .build();
    let header = adw::HeaderBar::new();
    header.pack_end(&more);
    let view = adw::ToolbarView::builder().content(&holder).build();
    view.add_top_bar(&header);
    let page = adw::NavigationPage::builder().title(&instance.name).child(&view).build();
    page.insert_action_group("instance", Some(&instance_actions(state, navigation, &instance)));

    let shown: RefCell<Option<Shown>> = RefCell::default();
    let status = gtk::Label::builder().xalign(0.0).css_classes(["dim-label"]).build();
    let (weak_page, weak_state, weak_navigation) = (page.downgrade(), Rc::downgrade(state), navigation.downgrade());
    let id = id.to_owned();
    let show = move || {
        let (Some(page), Some(state), Some(navigation)) =
            (weak_page.upgrade(), weak_state.upgrade(), weak_navigation.upgrade())
        else {
            return;
        };
        let Some(mut instance) = state.library.instance(&id) else {
            // It went to the trash, so its page closes.
            if navigation.visible_page().as_ref() == Some(&page) {
                navigation.pop();
            }
            return;
        };
        // Alone, so that Blender closing does not disturb a name that is being typed.
        status.set_label(if instance.is_running() { tr("Running now") } else { tr("Not running") });
        instance.last_used = None;
        let overview = state.overview();
        let mut resources = Vec::new();
        for e in overview.entries.iter().filter(|e| e.places.iter().any(|p| p.instance.id == id)) {
            let mut e = e.clone();
            e.places.iter_mut().for_each(|p| p.instance.last_used = None);
            let working = state.shelf.is_working(&e.key);
            resources.push((e, working));
        }
        let now = (instance, state.library.list(), resources);
        if shown.borrow().as_ref() == Some(&now) {
            return;
        }
        page.set_title(&now.0.name);
        replace_content(&holder, &content(&state, &navigation, &now.0, &now.1, &now.2, &status));
        *shown.borrow_mut() = Some(now);
    };
    show();
    state.connect_changed(show);
    navigation.push(&page);
}

/// The row for choosing a picture to show behind the instance's version.
fn banner_row(state: &Rc<State>, i: &Instance) -> adw::ActionRow {
    let has = i.banner_file().is_some();
    let row = adw::ActionRow::builder()
        .title(tr("Banner"))
        .subtitle(if has { tr("Your picture") } else { tr("The color alone") })
        .build();
    let choose = gtk::Button::builder()
        .label(if has { tr("Change…") } else { tr("Choose…") })
        .valign(gtk::Align::Center)
        .build();
    choose.update_property(&[gtk::accessible::Property::Label(tr("Choose a Banner Picture"))]);
    let (s, id) = (state.clone(), i.id.clone());
    choose.connect_clicked(move |button| {
        let filter = gtk::FileFilter::new();
        filter.set_name(Some(tr("Pictures")));
        filter.add_mime_type("image/*");
        let dialog = gtk::FileDialog::builder().title(tr("Choose a Banner Picture")).default_filter(&filter).build();
        let window = button.root().and_downcast::<gtk::Window>();
        let (s, id) = (s.clone(), id.clone());
        glib::spawn_future_local(async move {
            let Ok(file) = dialog.open_future(window.as_ref()).await else { return };
            let Some(path) = file.path() else { return s.say(tr("Choose a picture on this computer")) };
            let library = s.library.clone();
            let done = gio::spawn_blocking(move || {
                // Only pictures GTK can show are taken.
                gtk::gdk::Texture::from_filename(&path)
                    .map_err(|_| tr("That file is not a picture Blendhub can show").to_owned())?;
                library.set_banner(&id, Some(&path)).map_err(|e| e.to_string())
            })
            .await;
            set_banner_done(&s, done);
        });
    });
    row.add_suffix(&choose);
    if has {
        let remove = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text(tr("Remove Banner"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let (s, id) = (state.clone(), i.id.clone());
        remove.connect_clicked(move |_| {
            let library = s.library.clone();
            set_banner_done(&s, Ok(library.set_banner(&id, None).map_err(|e| e.to_string())));
        });
        row.add_suffix(&remove);
    }
    row
}

fn set_banner_done(state: &Rc<State>, done: Result<Result<Instance, String>, Box<dyn std::any::Any + Send>>) {
    match done {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => state.say(&trf("Could not save: {0}", &[&e])),
        Err(_) => state.say(tr("Something went wrong")),
    }
    state.changed();
}

fn save(state: &Rc<State>, id: &str, change: impl FnOnce(&mut Instance)) {
    // Read again, so that a change made meanwhile is not lost.
    let Some(mut i) = state.library.instance(id) else { return };
    change(&mut i);
    match state.library.save_instance(&i) {
        Ok(()) if desktop::has_entry(&i) => drop(desktop::add_entry(&i)),
        Ok(()) => {}
        Err(e) => state.say(&trf("Could not save: {0}", &[&e])),
    }
    state.changed();
}

fn content(
    state: &Rc<State>,
    navigation: &adw::NavigationView,
    i: &Instance,
    builds: &[InstalledBuild],
    resources: &[(Entry, bool)],
    status: &gtk::Label,
) -> gtk::ScrolledWindow {
    let build = builds.iter().find(|b| b.id == i.build && !b.is_missing());
    let banner = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .css_classes(["instance-banner", color_class(i.color)])
        .build();
    if let Some(class) = banner_class(i) {
        banner.add_css_class(&class);
    }
    banner.append(
        &gtk::Label::builder().label(build.map_or(tr("Build missing").into(), |b| b.badge())).xalign(0.0).build(),
    );
    banner.append(
        &gtk::Label::builder()
            .label(build.map_or("?".into(), |b| b.number()))
            .xalign(0.0)
            .css_classes(["instance-number", "numeric"])
            .build(),
    );

    let names = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(3)
        .hexpand(true)
        .valign(gtk::Align::Center)
        .build();
    names.append(&gtk::Label::builder().label(&i.name).xalign(0.0).wrap(true).css_classes(["title-2"]).build());
    if let Some(before) = status.parent().and_downcast::<gtk::Box>() {
        before.remove(status);
    }
    names.append(status);
    let launch = gtk::Button::builder()
        .label(tr("Launch"))
        .valign(gtk::Align::Center)
        .sensitive(build.is_some())
        .css_classes(["pill", "suggested-action"])
        .build();
    let (s, id) = (state.clone(), i.id.clone());
    launch.connect_clicked(move |_| s.launch(&id, None));
    let line = gtk::Box::builder().spacing(12).build();
    line.append(&names);
    line.append(&launch);

    let looks = adw::PreferencesGroup::new();
    let name = adw::EntryRow::builder().title(tr("Name")).text(&i.name).show_apply_button(true).build();
    let (s, id) = (state.clone(), i.id.clone());
    name.connect_apply(move |row| {
        let text = row.text().trim().to_owned();
        if text.is_empty() {
            s.say(tr("A name is needed"));
        } else {
            save(&s, &id, |i| i.name = text);
        }
    });
    looks.add(&name);
    let color = adw::ActionRow::builder().title(tr("Color")).build();
    let (s, id) = (state.clone(), i.id.clone());
    color.add_suffix(&color_buttons(i.color, move |c| save(&s, &id, |i| i.color = c)));
    looks.add(&color);
    looks.add(&banner_row(state, i));

    let blender = adw::PreferencesGroup::builder().title(tr("Blender")).build();
    blender.add(&build_row(state, i, builds));
    let settings = adw::ActionRow::builder()
        .title(tr("Settings"))
        .subtitle(match i.settings {
            Settings::Private => tr("Private to this instance"),
            Settings::Shared => tr("Shared with Blender outside Blendhub"),
        })
        .build();
    if let Some(folder) = build.map(|b| i.settings_folder(b.version)).filter(|f| f.is_dir()) {
        let show = gtk::Button::builder()
            .icon_name("folder-open-symbolic")
            .tooltip_text(tr("Open Settings Folder"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        show.connect_clicked(move |b| open_folder(b, &folder));
        settings.add_suffix(&show);
    }
    blender.add(&settings);
    let options = adw::ActionRow::builder()
        .title(tr("Launch Options"))
        .subtitle(dialogs::describe_options(&i.options))
        .use_markup(false)
        .activatable(true)
        .build();
    options.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    let (s, id) = (state.clone(), i.id.clone());
    options.connect_activated(move |row| {
        if let Some(i) = s.library.instance(&id) {
            dialogs::launch_options(&s, &i, row);
        }
    });
    blender.add(&options);

    let all = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(24)
        .margin_top(24)
        .margin_bottom(24)
        .margin_start(12)
        .margin_end(12)
        .build();
    all.append(&banner);
    all.append(&line);
    all.append(&looks);
    all.append(&blender);
    if build.is_some() {
        all.append(&resource_list(state, navigation, i, resources));
    }
    let clamp = adw::Clamp::builder().maximum_size(600).child(&all).build();
    gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&clamp).build()
}

fn resource_list(
    state: &Rc<State>,
    navigation: &adw::NavigationView,
    i: &Instance,
    resources: &[(Entry, bool)],
) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title(tr("Resources")).build();
    let add =
        gtk::Button::builder().label(tr("Add…")).valign(gtk::Align::Center).action_name("win.browse-resources").build();
    group.set_header_suffix(Some(&add));
    group.set_description(Some(if resources.is_empty() {
        tr("Add-ons, themes and asset libraries of this instance show up here")
    } else {
        tr("Pinned resources keep their version when others update")
    }));
    for (e, working) in resources {
        let Some(place) = e.places.iter().find(|p| p.instance.id == i.id) else { continue };
        let row = resource::place_row(state, &e.key, place, &e.package.name, *working, false);
        row.add_prefix(&gtk::Image::from_icon_name(kind_icon(e.package.kind)));
        row.set_activatable(true);
        let (s, n, k) = (state.clone(), navigation.downgrade(), e.key.clone());
        row.connect_activated(move |_| {
            if let Some(n) = n.upgrade() {
                resource::open(&s, &n, &k);
            }
        });
        group.add(&row);
    }
    group
}

fn build_row(state: &Rc<State>, i: &Instance, builds: &[InstalledBuild]) -> adw::ComboRow {
    let usable: Vec<InstalledBuild> = builds.iter().filter(|b| !b.is_missing()).cloned().collect();
    let names: Vec<String> = usable
        .iter()
        .map(|b| if b.fork == Fork::Blender { format!("{} {}", b.version, b.channel.name()) } else { b.title() })
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let row = adw::ComboRow::builder().title(tr("Build")).model(&gtk::StringList::new(&names)).build();
    let current = usable.iter().position(|b| b.id == i.build);
    row.set_selected(current.map_or(gtk::INVALID_LIST_POSITION, |n| n as u32));
    let (state, i) = (state.clone(), i.clone());
    row.connect_selected_notify(move |row| {
        let Some(new) = usable.get(row.selected() as usize).filter(|b| b.id != i.build).cloned() else { return };
        let old = current.map(|n| usable[n].clone());
        glib::spawn_future_local(change_build(state.clone(), i.clone(), old, new, row.clone(), current));
    });
    row
}

/// Moving to another series lets Blender convert the settings, so a copy is offered first.
async fn change_build(
    state: Rc<State>,
    i: Instance,
    old: Option<InstalledBuild>,
    new: InstalledBuild,
    row: adw::ComboRow,
    before: Option<usize>,
) {
    let back = || row.set_selected(before.map_or(gtk::INVALID_LIST_POSITION, |n| n as u32));
    if i.is_running() {
        back();
        return state.say(tr("Close this Blender first"));
    }
    let converts = i.settings == Settings::Private
        && old.as_ref().is_some_and(|o| o.version.series() != new.version.series() || o.fork != new.fork);
    if let (true, Some(old)) = (converts, &old) {
        let dialog = adw::AlertDialog::builder()
            .heading(trf("Use {0} for “{1}”?", &[&(new.title()), &i.name]))
            .body(trf("Its settings and add-ons move along, but some add-ons may not work in the other version. A copy keeps the one with {0} as it is.", &[&(old.title())]))
            .close_response("cancel")
            .default_response("copy")
            .build();
        dialog.add_responses(&[
            ("cancel", tr("_Cancel")),
            ("change", tr("Change _Without Copy")),
            ("copy", tr("Make a Copy and _Change")),
        ]);
        dialog.set_response_appearance("copy", adw::ResponseAppearance::Suggested);
        match dialog.choose_future(Some(&row)).await.as_str() {
            "change" => {}
            "copy" => {
                let (library, original, version) = (state.library.clone(), i.clone(), old.version);
                let copied = gtk::gio::spawn_blocking(move || {
                    let mut copy = library.duplicate_instance(&original, version)?;
                    copy.name = format!("{} {}", original.name, version.series());
                    library.save_instance(&copy)
                });
                if let Ok(Err(e)) = copied.await {
                    back();
                    return state.say(&trf("No copy could be made: {0}", &[&e]));
                }
            }
            _ => return back(),
        }
    }
    save(&state, &i.id, |i| {
        i.build = new.id.clone();
        i.fork = new.fork;
    });
    state.say(&trf("{0} now uses Blender {1}", &[&i.name, &new.version]));
}
