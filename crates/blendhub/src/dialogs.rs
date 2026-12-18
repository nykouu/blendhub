//! New Instance, Launch Options and Preferences.

use crate::{
    desktop,
    state::State,
    widgets::{color_buttons, heading, open_folder, short_path},
};
use adw::prelude::*;
use blendhub_core::{Channel, Color, Graphics, InstalledBuild, Instance, Options, Start, normal_settings_for};
use blendhub_core::{tr, trf, trn};
use gtk::{gio, glib};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

/// A dialog with Cancel and one other button in its header.
fn form(title: &str, accept: &str, content: &impl IsA<gtk::Widget>) -> (adw::Dialog, gtk::Button) {
    let dialog = adw::Dialog::builder().title(title).content_width(500).build();
    let cancel = gtk::Button::builder().label(tr("Cancel")).build();
    let ok = gtk::Button::builder().label(accept).css_classes(["suggested-action"]).build();
    let header = adw::HeaderBar::builder().show_start_title_buttons(false).show_end_title_buttons(false).build();
    header.pack_start(&cancel);
    header.pack_end(&ok);
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .child(content)
        .build();
    let view = adw::ToolbarView::builder().content(&scroller).build();
    view.add_top_bar(&header);
    dialog.set_child(Some(&view));
    dialog.set_default_widget(Some(&ok));
    let d = dialog.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(d) = d.upgrade() {
            d.close();
        }
    });
    (dialog, ok)
}

fn column() -> gtk::Box {
    gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(24)
        .margin_top(12)
        .margin_bottom(24)
        .margin_start(24)
        .margin_end(24)
        .build()
}

/// A row that selects one of several choices.
fn choice(
    group: &adw::PreferencesGroup,
    first: &mut Option<gtk::CheckButton>,
    title: &str,
    about: &str,
) -> gtk::CheckButton {
    let check = gtk::CheckButton::builder().valign(gtk::Align::Center).build();
    check.set_group(first.as_ref());
    let row =
        adw::ActionRow::builder().title(title).subtitle(about).use_markup(false).activatable_widget(&check).build();
    row.add_prefix(&check);
    group.add(&row);
    if first.is_none() {
        check.set_active(true);
        *first = Some(check.clone());
    }
    check
}

pub fn new_instance(state: &Rc<State>, wanted: Option<&str>, near: &impl IsA<gtk::Widget>) {
    let builds: Vec<InstalledBuild> = state.library.list().into_iter().filter(|b| !b.is_missing()).collect();
    if builds.is_empty() {
        return state.say(tr("Download Blender first, or add one that is on this computer"));
    }
    let used: Vec<Color> = state.library.list_instances().iter().map(|i| i.color).collect();
    let color = Rc::new(Cell::new(Color::ALL.into_iter().find(|c| !used.contains(c)).unwrap_or_default()));
    let column = column();
    let looks = adw::PreferencesGroup::new();
    let name = adw::EntryRow::builder().title(tr("Name")).activates_default(true).build();
    looks.add(&name);
    let color_row = adw::ActionRow::builder().title(tr("Color")).build();
    let picked = color.clone();
    color_row.add_suffix(&color_buttons(color.get(), move |c| picked.set(c)));
    looks.add(&color_row);
    column.append(&looks);

    let finished = builds.iter().find(|b| matches!(b.channel, Channel::Stable | Channel::Lts));
    let usual = wanted.or(finished.map(|b| b.id.as_str()));
    let group = adw::PreferencesGroup::builder().title(tr("Build")).build();
    let mut first = None;
    let chosen = Rc::new(RefCell::new(builds[0].clone()));
    let existing = Rc::new(RefCell::new(Vec::<(gtk::CheckButton, adw::ActionRow)>::new()));

    let settings = adw::PreferencesGroup::builder().title(tr("Settings")).build();
    let mut first_start = None;
    let fresh =
        choice(&settings, &mut first_start, tr("Start Fresh"), tr("Default settings, private to this instance"));
    let copy = choice(&settings, &mut first_start, tr("Copy Existing Blender Settings"), "");
    let share = choice(
        &settings,
        &mut first_start,
        tr("Use Existing Blender Settings"),
        tr("Shared with Blender outside Blendhub"),
    );
    for c in [&copy, &share] {
        let row = c.ancestor(adw::ActionRow::static_type()).and_downcast::<adw::ActionRow>().unwrap();
        existing.borrow_mut().push((c.clone(), row));
    }
    // Which settings exist depends on the build, so this follows the choice of build.
    let follow = {
        let (chosen, existing, fresh) = (chosen.clone(), existing.clone(), fresh.clone());
        move || {
            let (fork, version) = (chosen.borrow().fork, chosen.borrow().version);
            let found = normal_settings_for(fork, version);
            let rows = existing.borrow();
            let (check, row) = &rows[0];
            row.set_sensitive(found.is_some());
            row.set_subtitle(&match &found {
                Some((v, _)) => trf("From {0} {1}, then separate", &[&(fork.name()), &(v.series())]),
                None => tr("No settings found on this computer").into(),
            });
            if found.is_none() && check.is_active() {
                fresh.set_active(true);
            }
        }
    };
    follow();
    let follow = Rc::new(follow);
    for build in &builds {
        let about = build.external.as_deref().map_or_else(|| build.channel.name().to_owned(), short_path);
        let check = choice(&group, &mut first, &build.full_name(), &about);
        let (chosen, build_of_row, follow) = (chosen.clone(), build.clone(), follow.clone());
        check.connect_toggled(move |c| {
            if c.is_active() {
                *chosen.borrow_mut() = build_of_row.clone();
                follow();
            }
        });
        if usual == Some(&build.id) {
            check.set_active(true);
        }
    }
    column.append(&group);
    column.append(&settings);

    let (dialog, create) = form(tr("New Instance"), tr("Create"), &column);
    create.set_sensitive(false);
    let button = create.clone();
    name.connect_changed(move |n| button.set_sensitive(!n.text().trim().is_empty()));
    let (state, weak, title) = (state.clone(), dialog.downgrade(), name.clone());
    create.connect_clicked(move |button| {
        let start = if copy.is_active() {
            Start::CopyNormal
        } else if share.is_active() {
            Start::UseNormal
        } else {
            Start::Fresh
        };
        button.set_sensitive(false);
        let (library, name, color, build) =
            (state.library.clone(), title.text().to_string(), color.get(), chosen.borrow().clone());
        let (state, weak, button) = (state.clone(), weak.clone(), button.clone());
        glib::spawn_future_local(async move {
            match gio::spawn_blocking(move || library.create_instance(&name, color, &build, start)).await {
                Ok(Ok(i)) => {
                    state.say(&trf("{0} created", &[&i.name]));
                    if let Some(d) = weak.upgrade() {
                        d.close();
                    }
                }
                Ok(Err(e)) => {
                    button.set_sensitive(true);
                    state.say(&e.to_string());
                }
                Err(_) => state.say(tr("Something went wrong")),
            }
            state.changed();
        });
    });
    dialog.set_focus(Some(&name));
    dialog.present(Some(near));
}

pub fn describe_options(o: &Options) -> String {
    let mut parts = Vec::new();
    match o.graphics {
        Graphics::Automatic => {}
        Graphics::Vulkan => parts.push(tr("Vulkan").to_owned()),
        Graphics::OpenGl => parts.push(tr("OpenGL").to_owned()),
    }
    parts.extend((!o.arguments.trim().is_empty()).then(|| o.arguments.trim().to_owned()));
    parts.extend(match o.environment.len() {
        0 => None,
        n => Some(trn("{0} variable", "{0} variables", n as u64, &[&n])),
    });
    parts.extend(o.terminal.then(|| tr("in a terminal").to_owned()));
    if parts.is_empty() { tr("Standard").into() } else { parts.join(" • ") }
}

struct Variable {
    row: gtk::Box,
    name: gtk::Entry,
    value: gtk::Entry,
}

pub fn launch_options(state: &Rc<State>, instance: &Instance, near: &impl IsA<gtk::Widget>) {
    let o = &instance.options;
    let column = column();
    let main = adw::PreferencesGroup::new();
    let arguments = adw::EntryRow::builder().title(tr("Arguments")).text(&o.arguments).build();
    main.add(&arguments);
    let graphics = adw::ComboRow::builder()
        .title(tr("Graphics"))
        .model(&gtk::StringList::new(&[tr("Automatic"), "Vulkan", "OpenGL"]))
        .selected(match o.graphics {
            Graphics::Automatic => 0,
            Graphics::Vulkan => 1,
            Graphics::OpenGl => 2,
        })
        .build();
    main.add(&graphics);
    let terminal = adw::SwitchRow::builder()
        .title(tr("Open in a Terminal"))
        .subtitle(tr("Shows messages from Blender and its add-ons"))
        .active(o.terminal)
        .build();
    main.add(&terminal);
    column.append(&main);

    let variables: Rc<RefCell<Vec<Variable>>> = Rc::default();
    let list = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
    let add = gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text(tr("Add Variable"))
        .css_classes(["flat"])
        .build();
    let title = gtk::Box::builder().build();
    title.append(&heading(tr("Environment Variables")));
    title.append(&add);
    let environment = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
    environment.append(&title);
    environment.append(&list);
    column.append(&environment);

    let preview = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .selectable(true)
        .css_classes(["monospace"])
        .build();
    let command = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
    command.append(&heading(tr("Command")));
    command.append(&preview);
    column.append(&command);

    let (dialog, ok) = form(tr("Launch Options"), tr("Save"), &column);
    let read: Rc<dyn Fn() -> Options> = Rc::new({
        let (arguments, graphics, terminal, variables) =
            (arguments.clone(), graphics.clone(), terminal.clone(), variables.clone());
        move || Options {
            arguments: arguments.text().trim().to_owned(),
            graphics: [Graphics::Automatic, Graphics::Vulkan, Graphics::OpenGl][graphics.selected().min(2) as usize],
            terminal: terminal.is_active(),
            environment: variables
                .borrow()
                .iter()
                .map(|v| (v.name.text().trim().to_owned(), v.value.text().to_string()))
                .filter(|(n, _)| !n.is_empty())
                .collect(),
        }
    });
    let update: Rc<dyn Fn()> = Rc::new({
        let (read, arguments, ok) = (read.clone(), arguments.clone(), ok.clone());
        move || {
            let o = read();
            let fine = o.split_arguments().is_some() && o.environment.iter().all(|(n, _)| !n.contains(['=', ' ']));
            ok.set_sensitive(fine);
            if o.split_arguments().is_some() {
                arguments.remove_css_class("error");
            } else {
                arguments.add_css_class("error");
            }
            let mut words: Vec<String> = o
                .environment
                .iter()
                .map(|(n, v)| {
                    let plain = v.chars().all(|c| c.is_ascii_alphanumeric() || "_-./:,=+@%".contains(c));
                    if plain { format!("{n}={v}") } else { format!("{n}={}", glib::shell_quote(v).to_string_lossy()) }
                })
                .collect();
            words.push("blender".into());
            match o.graphics {
                Graphics::Automatic => {}
                Graphics::Vulkan => words.push("--gpu-backend vulkan".into()),
                Graphics::OpenGl => words.push("--gpu-backend opengl".into()),
            }
            words.extend((!o.arguments.is_empty()).then_some(o.arguments));
            preview.set_label(&words.join(" "));
        }
    });
    let add_variable = Rc::new({
        let (variables, list, update) = (variables.clone(), list.clone(), update.clone());
        move |name: &str, value: &str| {
            let name = gtk::Entry::builder()
                .text(name)
                .placeholder_text(tr("Name"))
                .hexpand(true)
                .css_classes(["monospace"])
                .build();
            let value = gtk::Entry::builder()
                .text(value)
                .placeholder_text(tr("Value"))
                .hexpand(true)
                .css_classes(["monospace"])
                .build();
            let remove = gtk::Button::builder()
                .icon_name("user-trash-symbolic")
                .tooltip_text(tr("Remove"))
                .css_classes(["flat"])
                .build();
            let row = gtk::Box::builder().spacing(6).build();
            row.append(&name);
            row.append(&value);
            row.append(&remove);
            list.append(&row);
            for e in [&name, &value] {
                let update = update.clone();
                e.connect_changed(move |_| update());
            }
            let (all, list, this, update) =
                (Rc::downgrade(&variables), list.downgrade(), row.downgrade(), update.clone());
            remove.connect_clicked(move |_| {
                if let (Some(all), Some(list), Some(row)) = (all.upgrade(), list.upgrade(), this.upgrade()) {
                    list.remove(&row);
                    all.borrow_mut().retain(|v| v.row != row);
                    update();
                }
            });
            let focus = name.clone();
            variables.borrow_mut().push(Variable { row, name, value });
            focus
        }
    });
    for (name, value) in &o.environment {
        add_variable(name, value);
    }
    let adder = add_variable.clone();
    add.connect_clicked(move |_| {
        adder("", "").grab_focus();
    });
    let u = update.clone();
    arguments.connect_changed(move |_| u());
    let u = update.clone();
    graphics.connect_selected_notify(move |_| u());
    update();

    let (state, id, weak) = (state.clone(), instance.id.clone(), dialog.downgrade());
    ok.connect_clicked(move |_| {
        if let Some(mut i) = state.library.instance(&id) {
            i.options = read();
            match state.library.save_instance(&i) {
                Ok(()) => state.say(tr("Launch options saved")),
                Err(e) => state.say(&trf("Could not save: {0}", &[&e])),
            }
        }
        if let Some(d) = weak.upgrade() {
            d.close();
        }
        state.changed();
    });
    dialog.set_focus(Some(&arguments));
    dialog.present(Some(near));
}

pub fn preferences(state: &Rc<State>, near: &impl IsA<gtk::Widget>) {
    let files = adw::PreferencesGroup::builder().title(tr("Blender Files")).build();
    let takes = adw::SwitchRow::builder()
        .title(tr("Open .blend Files with Blendhub"))
        .subtitle(tr("Makes Blendhub the default app for .blend files"))
        .active(desktop::opens_blend_files())
        .build();
    let ask =
        adw::SwitchRow::builder().title(tr("Ask Which Instance to Use")).active(state.config.borrow().ask).build();
    let describe = |ask: &adw::SwitchRow| {
        ask.set_subtitle(if ask.is_active() {
            tr("Shows a chooser each time a file is opened")
        } else {
            tr("Files open in the closest matching version")
        });
    };
    describe(&ask);
    takes.bind_property("active", &ask, "sensitive").sync_create().build();
    let s = state.clone();
    takes.connect_active_notify(move |row| {
        if row.is_active() == desktop::opens_blend_files() {
            return;
        }
        let result = if row.is_active() {
            desktop::take_blend_files()
                .map(|before| s.set_config(|c| c.previous_app = before))
                .map_err(|e| e.to_string())
        } else {
            let before = s.config.borrow().previous_app.clone();
            desktop::return_blend_files(before.as_deref()).map_err(|e| e.to_string())
        };
        if let Err(e) = result {
            s.say(&trf("This could not be changed: {0}", &[&e]));
            row.set_active(desktop::opens_blend_files());
        }
    });
    let s = state.clone();
    ask.connect_active_notify(move |row| {
        describe(row);
        s.set_config(|c| c.ask = row.is_active());
    });
    files.add(&takes);
    files.add(&ask);

    let choices = state.config.borrow().choices.len();
    if choices > 0 {
        let row = adw::ActionRow::builder()
            .title(tr("Remembered Files"))
            .subtitle(trn(
                "{0} file always opens with the same instance",
                "{0} files always open with the same instance",
                choices as u64,
                &[&choices],
            ))
            .build();
        let forget = gtk::Button::builder().label(tr("Forget")).valign(gtk::Align::Center).build();
        let (s, this) = (state.clone(), row.downgrade());
        forget.connect_clicked(move |_| {
            s.set_config(|c| c.choices.clear());
            if let Some(row) = this.upgrade() {
                row.set_visible(false);
            }
        });
        row.add_suffix(&forget);
        files.add(&row);
    }

    let launching = adw::PreferencesGroup::builder().title(tr("Launching")).build();
    let close = adw::SwitchRow::builder()
        .title(tr("Close Blendhub After Launching"))
        .subtitle(tr("Blendhub quits once Blender is open. Add-on changes that wait for Blender to close are made the next time Blendhub opens"))
        .active(state.config.borrow().close_after_launch)
        .build();
    let s = state.clone();
    close.connect_active_notify(move |row| s.set_config(|c| c.close_after_launch = row.is_active()));
    launching.add(&close);

    let updates = adw::PreferencesGroup::builder().title(tr("Updates")).build();
    let watch = adw::SwitchRow::builder()
        .title(tr("Watch the Downloads Folder"))
        .subtitle(tr("Adds new versions of resources in the library when they arrive, such as ones from Gumroad. Without this, the folder is watched for an hour after Get Update"))
        .active(state.config.borrow().watch_downloads)
        .sensitive(crate::downloads::folder().is_some())
        .build();
    let s = state.clone();
    watch.connect_active_notify(move |row| {
        s.set_config(|c| c.watch_downloads = row.is_active());
        if row.is_active() {
            crate::downloads::watch(&s, None);
        } else {
            crate::downloads::stop(&s);
        }
    });
    updates.add(&watch);

    let storage = adw::PreferencesGroup::builder().title(tr("Storage")).build();
    let folder = state.library.root().to_owned();
    let library =
        adw::ActionRow::builder().title(tr("Library Folder")).subtitle(short_path(&folder)).use_markup(false).build();
    if folder.is_dir() {
        let show = gtk::Button::builder()
            .icon_name("folder-open-symbolic")
            .tooltip_text(tr("Open Folder"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        show.connect_clicked(move |b| open_folder(b, &folder));
        library.add_suffix(&show);
    }
    storage.add(&library);

    let page = adw::PreferencesPage::new();
    page.add(&launching);
    page.add(&files);
    page.add(&updates);
    page.add(&storage);
    let dialog = adw::PreferencesDialog::builder().title(tr("Preferences")).build();
    dialog.add(&page);
    dialog.present(Some(near));
}
