//! The page of one resource, and the dialog that chooses instances for it.

use crate::{
    state::State,
    widgets::{add_action, day, kind_icon, open_folder, replace_content, tile},
};
use adw::prelude::*;
use blendhub_core::{
    Change, Entry, Found, GitHub, Instance, Key, Links, Package, Place, Version, best, compare_versions,
};
use blendhub_core::{tr, trf};
use gtk::{gio, glib};
use std::{cell::RefCell, rc::Rc};

pub fn open(state: &Rc<State>, navigation: &adw::NavigationView, key: &Key) {
    let Some(entry) = state.entry(key) else { return };
    let holder = adw::Bin::new();
    let menu = gio::Menu::new();
    menu.append(Some(tr("Open _Folder")), Some("resource.folder"));
    menu.append(Some(tr("Move to _Trash…")), Some("resource.trash"));
    let more = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .menu_model(&menu)
        .tooltip_text(tr("More Actions"))
        .build();
    let header = adw::HeaderBar::new();
    header.pack_end(&more);
    let view = adw::ToolbarView::builder().content(&holder).build();
    view.add_top_bar(&header);
    let page = adw::NavigationPage::builder().title(&entry.package.name).child(&view).build();

    let group = gio::SimpleActionGroup::new();
    let (s, k, p) = (state.clone(), key.clone(), page.downgrade());
    add_action(&group, "folder", move || {
        if let Some(p) = p.upgrade() {
            open_folder(&p, &s.library.resource_folder(&k));
        }
    });
    let (s, k, n) = (state.clone(), key.clone(), navigation.downgrade());
    add_action(&group, "trash", move || {
        if let Some(n) = n.upgrade() {
            glib::spawn_future_local(trash(s.clone(), k.clone(), n));
        }
    });
    page.insert_action_group("resource", Some(&group));

    let shown: RefCell<Option<(Entry, bool)>> = RefCell::default();
    let (weak_page, weak_state, weak_navigation) = (page.downgrade(), Rc::downgrade(state), navigation.downgrade());
    let key = key.clone();
    let show = move || {
        let (Some(page), Some(state), Some(navigation)) =
            (weak_page.upgrade(), weak_state.upgrade(), weak_navigation.upgrade())
        else {
            return;
        };
        let Some(entry) = state.entry(&key) else {
            if navigation.visible_page().as_ref() == Some(&page) {
                navigation.pop();
            }
            return;
        };
        more.set_visible(entry.resource.is_some());
        let now = (entry, state.shelf.is_working(&key));
        if shown.borrow().as_ref() != Some(&now) {
            replace_content(&holder, &content(&state, &now.0, now.1));
            *shown.borrow_mut() = Some(now);
        }
    };
    show();
    state.connect_changed(show);
    navigation.push(&page);
}

fn permission(name: &str) -> String {
    match name {
        "files" => tr("Files"),
        "network" => tr("Internet"),
        "clipboard" => tr("Clipboard"),
        "camera" => tr("Camera"),
        "microphone" => tr("Microphone"),
        "scripts" => tr("Scripts"),
        other => other,
    }
    .into()
}

fn works_with(p: &Package) -> String {
    let short = |v: Version| if v.patch == 0 { v.series() } else { v.to_string() };
    match (p.blender_min, p.blender_max) {
        (Some(a), Some(b)) => trf("Blender {0}, before {1}", &[&(short(a)), &(short(b))]),
        (Some(a), None) => trf("Blender {0} and newer", &[&(short(a))]),
        (None, Some(b)) => trf("Blender before {0}", &[&(short(b))]),
        (None, None) => tr("Not specified").into(),
    }
}

fn fact(title: &str, value: &str) -> adw::ActionRow {
    adw::ActionRow::builder()
        .title(title)
        .subtitle(value)
        .use_markup(false)
        .subtitle_selectable(true)
        .css_classes(["property"])
        .build()
}

fn content(state: &Rc<State>, e: &Entry, working: bool) -> gtk::ScrolledWindow {
    let p = &e.package;
    let icon = gtk::Image::builder().icon_name(kind_icon(p.kind)).pixel_size(64).valign(gtk::Align::Start).build();
    let names = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).hexpand(true).build();
    names.append(&gtk::Label::builder().label(&p.name).xalign(0.0).wrap(true).css_classes(["title-1"]).build());
    let mut about = vec![p.kind.name().to_owned(), state.source_name(&e.key)];
    about.extend((!p.maintainer.is_empty()).then(|| trf("by {0}", &[&p.maintainer])));
    let about = gtk::Label::builder().label(about.join(" • ")).xalign(0.0).wrap(true).css_classes(["dim-label"]);
    names.append(&about.build());
    if !p.tagline.is_empty() {
        names.append(&gtk::Label::builder().label(&p.tagline).xalign(0.0).wrap(true).build());
    }
    let head = gtk::Box::builder().spacing(18).build();
    head.append(&icon);
    head.append(&names);

    let buttons = gtk::Box::builder().spacing(12).build();
    let blocked = e.listing.as_ref().and_then(|l| l.blocked.clone());
    if working {
        buttons.append(&gtk::Spinner::builder().spinning(true).build());
        buttons.append(&gtk::Label::new(Some(tr("Working…"))));
    } else {
        if e.has_update() {
            let update = gtk::Button::builder().label(tr("Update")).css_classes(["pill", "suggested-action"]).build();
            let (s, order) = (state.clone(), e.updates());
            update.connect_clicked(move |_| s.change(order.clone()));
            buttons.append(&update);
        }
        if let (false, Some(new)) = (e.has_update(), e.waiting()) {
            let get = gtk::Button::builder()
                .label(tr("Get Update"))
                .tooltip_text(trf("Opens the page with version {0}", &[&new]))
                .css_classes(["pill", "suggested-action"])
                .build();
            let (s, k) = (state.clone(), e.key.clone());
            get.connect_clicked(move |b| crate::downloads::get_update(&s, &k, b));
            buttons.append(&get);
        }
        let choose = gtk::Button::builder().label(tr("Choose Instances…")).css_classes(["pill"]).build();
        if e.places.is_empty() && (e.has_update() || e.waiting().is_none()) {
            choose.add_css_class("suggested-action");
        }
        choose.set_sensitive(blocked.is_none() || !e.places.is_empty());
        let (s, k) = (state.clone(), e.key.clone());
        choose.connect_clicked(move |b| choose_for(&s, &k, b));
        buttons.append(&choose);
    }

    let all = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(24)
        .margin_top(24)
        .margin_bottom(24)
        .margin_start(12)
        .margin_end(12)
        .build();
    all.append(&head);
    if let Some(why) = blocked {
        let text = if why.is_empty() { tr("No reason was given").to_owned() } else { why };
        let text = trf("{0} advises against using this: {1}", &[&(state.source_name(&e.key)), &text]);
        all.append(&gtk::Label::builder().label(text).xalign(0.0).wrap(true).css_classes(["error"]).build());
    }
    all.append(&buttons);
    if !e.places.is_empty() {
        let group = adw::PreferencesGroup::builder()
            .title(tr("Installed In"))
            .description(tr("Pinned instances keep their version when others update"))
            .build();
        for place in &e.places {
            group.add(&place_row(state, &e.key, place, &place.instance.name, working, true));
        }
        all.append(&group);
    }
    all.append(&versions(state, e, working));
    if let Some(r) = e.resource.as_ref().filter(|_| matches!(e.key.repo(), Key::LOCAL | Key::LEGACY)) {
        all.append(&links(state, &e.key, &r.links, e.waiting()));
    }

    let facts = adw::PreferencesGroup::builder().title(tr("About")).build();
    let asks: Vec<String> = p
        .permissions
        .iter()
        .map(|(n, why)| if why.is_empty() { permission(n) } else { format!("{}: {why}", permission(n)) })
        .collect();
    let asks = match (asks.is_empty(), p.legacy) {
        (false, _) => asks.join("\n"),
        (true, true) => tr("Older add-ons do not say. Like all add-ons, it can use everything you can").into(),
        (true, false) => tr("Nothing").into(),
    };
    facts.add(&fact(tr("Asks For"), &asks));
    facts.add(&fact(tr("Works With"), &works_with(p)));
    if !p.license.is_empty() {
        facts.add(&fact(tr("License"), &p.license.join(", ")));
    }
    if let Some(o) = e.resource.as_ref().and_then(|r| r.origin.as_ref()) {
        facts.add(&fact(tr("New Versions Are Looked for In"), &crate::widgets::short_path(o)));
    }
    if p.website.starts_with("https://") || p.website.starts_with("http://") {
        let row = fact(tr("Website"), &p.website);
        row.set_activatable(true);
        row.add_suffix(&gtk::Image::from_icon_name("adw-external-link-symbolic"));
        let url = p.website.clone();
        row.connect_activated(move |row| {
            let window = row.root().and_downcast::<gtk::Window>();
            gtk::UriLauncher::new(&url).launch(window.as_ref(), gio::Cancellable::NONE, |_| {});
        });
        facts.add(&row);
    }
    all.append(&facts);
    let clamp = adw::Clamp::builder().maximum_size(600).child(&all).build();
    gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&clamp).build()
}

/// A resource in an instance, with its version, a pin and an update.
pub fn place_row(
    state: &Rc<State>,
    key: &Key,
    place: &Place,
    title: &str,
    working: bool,
    with_tile: bool,
) -> adw::ActionRow {
    let pinned = place.is_pinned(key);
    let text = match (&place.waiting, &place.version, &place.update) {
        (Some(Change::Install { version, .. }), Some(now), _) => trf("{0}, {1} when Blender closes", &[&now, &version]),
        (Some(Change::Install { version, .. }), None, _) => trf("{0} when Blender closes", &[&version]),
        (Some(Change::Remove { .. }), ..) => tr("Removed when Blender closes").into(),
        (None, Some(now), Some(new)) if pinned => trf("{0}, stays there. {1} is available", &[&now, &new]),
        (None, Some(now), Some(new)) => format!("{now} → {new}"),
        (None, now, _) => now.clone().unwrap_or_default(),
    };
    let row = adw::ActionRow::builder().title(title).subtitle(text).use_markup(false).build();
    if with_tile {
        row.add_prefix(&tile(&place.blender.series(), &place.instance));
    }
    if working {
        row.add_suffix(&gtk::Spinner::builder().spinning(true).build());
        return row;
    }
    if let Some(change) = &place.waiting {
        let cancel =
            gtk::Button::builder().label(tr("Cancel")).valign(gtk::Align::Center).css_classes(["flat"]).build();
        let (s, id, change) = (state.clone(), place.instance.id.clone(), change.clone());
        cancel.connect_clicked(move |_| {
            if let Err(e) = s.library.unqueue(&id, std::slice::from_ref(&change)) {
                s.say(&e.to_string());
            }
            s.changed();
        });
        row.add_suffix(&cancel);
        return row;
    }
    let pin = gtk::ToggleButton::builder()
        .icon_name("view-pin-symbolic")
        .tooltip_text(if pinned { tr("Pinned to This Version") } else { tr("Pin to This Version") })
        .active(pinned)
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    let (s, k, id) = (state.clone(), key.clone(), place.instance.id.clone());
    pin.connect_toggled(move |b| {
        if let Err(e) = s.library.pin(&id, &k, b.is_active()) {
            s.say(&e.to_string());
        }
        s.changed();
    });
    row.add_suffix(&pin);
    if let Some(version) = place.wanted(key) {
        let update = gtk::Button::builder().label(tr("Update")).valign(gtk::Align::Center).build();
        let change = Change::Install { key: key.clone(), version: version.to_owned() };
        let (s, id) = (state.clone(), place.instance.id.clone());
        update.connect_clicked(move |_| s.change(vec![(id.clone(), change.clone())]));
        row.add_suffix(&update);
    }
    row
}

fn versions(state: &Rc<State>, e: &Entry, working: bool) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(tr("Versions"))
        .description(tr("Every version that was used stays in the library, for going back"))
        .build();
    let blocked = e.places.is_empty() && e.listing.as_ref().is_some_and(|l| l.blocked.is_some());
    let stored = e.resource.iter().flat_map(|r| &r.versions);
    let mut rows: Vec<(String, String)> = stored
        .map(|s| {
            let since = day(s.added).map_or(tr("In the library").into(), |d| trf("In the library since {0}", &[&d]));
            (s.package.version.clone(), since)
        })
        .collect();
    if let Some(l) = &e.listing
        && !rows.iter().any(|(v, _)| *v == l.package.version)
    {
        rows.push((
            l.package.version.clone(),
            trf("In {0}, {1}", &[&(state.source_name(&e.key)), &(glib::format_size(l.size))]),
        ));
    }
    for p in &e.places {
        if let Some(v) = &p.version
            && !rows.iter().any(|(r, _)| r == v)
        {
            rows.push((v.clone(), tr("In an instance").into()));
        }
    }
    rows.sort_by(|a, b| compare_versions(&b.0, &a.0));
    for (version, text) in rows {
        let row = adw::ActionRow::builder().title(&version).subtitle(&text).use_markup(false).build();
        let everywhere = !e.places.is_empty() && e.places.iter().all(|p| p.version.as_ref() == Some(&version));
        if everywhere {
            row.add_suffix(&gtk::Label::builder().label(tr("In Use")).css_classes(["dim-label"]).build());
        } else {
            let newer = e.places.iter().filter_map(|p| p.version.as_deref());
            let newer = newer.into_iter().any(|v| compare_versions(v, &version).is_gt());
            let label = if newer { tr("Roll Back…") } else { tr("Install…") };
            let button =
                gtk::Button::builder().label(label).valign(gtk::Align::Center).sensitive(!working && !blocked).build();
            let (s, k) = (state.clone(), e.key.clone());
            button.connect_clicked(move |b| choose(&s, &k, Some(&version), b));
            row.add_suffix(&button);
        }
        group.add(&row);
    }
    group
}

async fn trash(state: Rc<State>, key: Key, near: adw::NavigationView) {
    let Some(e) = state.entry(&key) else { return };
    let body = if e.places.is_empty() {
        tr("All its versions leave the library.")
    } else {
        tr(
            "All its versions leave the library, so going back to an older one is no longer possible. Instances keep what they have.",
        )
    };
    let dialog = adw::AlertDialog::builder()
        .heading(trf("Move “{0}” to Trash?", &[&e.package.name]))
        .body(body)
        .close_response("cancel")
        .default_response("cancel")
        .build();
    dialog.add_responses(&[("cancel", tr("_Cancel")), ("trash", tr("_Move to Trash"))]);
    dialog.set_response_appearance("trash", adw::ResponseAppearance::Destructive);
    if dialog.choose_future(Some(&near)).await != "trash" {
        return;
    }
    let folder = gio::File::for_path(state.library.resource_folder(&key));
    match folder.trash_future(glib::Priority::DEFAULT).await {
        Ok(()) => state.say(&trf("{0} moved to trash", &[&e.package.name])),
        Err(e) => state.say(&trf("Could not move to trash: {0}", &[&e])),
    }
    state.changed();
}

fn choose_for(state: &Rc<State>, key: &Key, near: &gtk::Button) {
    choose(state, key, None, near);
}

/// An instance, its tick, the version it would get, and the one it has.
type Choice = (Instance, gtk::CheckButton, Option<String>, Option<String>);

/// Asks for instances. Without a version, ticks stand for where the resource is, and each instance gets the
/// newest version that works there. With one, the ticked instances get exactly that.
pub fn choose(state: &Rc<State>, key: &Key, version: Option<&str>, near: &impl IsA<gtk::Widget>) {
    let Some(e) = state.entry(key) else { return };
    let overview = state.overview();
    let exact: Option<Package> = version.and_then(|v| {
        let stored = e.resource.as_ref().and_then(|r| r.version(v)).map(|s| s.package.clone());
        stored.or_else(|| e.listing.as_ref().filter(|l| l.package.version == v).map(|l| l.package.clone()))
    });
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .valign(gtk::Align::Start)
        .build();
    let rows: Rc<RefCell<Vec<Choice>>> = Rc::default();
    for (i, b) in &overview.instances {
        let place = e.places.iter().find(|p| p.instance.id == i.id);
        let here = place.and_then(|p| p.version.clone());
        let catalogs = state.shelf.catalogs.borrow();
        let (target, why) = if let Some(v) = version {
            match exact.as_ref().and_then(|p| p.unfit(b.version)) {
                Some(why) => (None, Some(why)),
                None => (Some(v.to_owned()), None),
            }
        } else {
            match best(key, e.resource.as_ref(), &catalogs, b.version) {
                Some(p) => (Some(p.version.clone()), None),
                // It is only in another instance so far, and can be taken from there.
                None if e.package.unfit(b.version).is_none() && e.listing.is_none() => {
                    (Some(e.package.version.clone()), None)
                }
                None => (None, Some(e.package.unfit(b.version).unwrap_or_else(|| tr("Not available for it").into()))),
            }
        };
        let (ticked, text) = match (&here, version) {
            (Some(h), Some(v)) if h == v => (true, tr("Has this version").into()),
            (Some(h), Some(_)) => (true, trf("Has {0}", &[&h])),
            (Some(h), None) => (true, h.clone()),
            (None, Some(_)) => (false, String::new()),
            (None, None) => (false, target.clone().unwrap_or_default()),
        };
        // What is installed can always be removed, even where no version fits any more.
        let possible = target.is_some() || (here.is_some() && version.is_none());
        let check = gtk::CheckButton::builder().valign(gtk::Align::Center).active(ticked && possible).build();
        let row = adw::ActionRow::builder()
            .title(&i.name)
            .subtitle(why.filter(|_| here.is_none() || version.is_some()).unwrap_or(text))
            .use_markup(false)
            .activatable_widget(&check)
            .sensitive(possible)
            .build();
        row.add_prefix(&check);
        row.add_suffix(&tile(&b.version.series(), i));
        list.append(&row);
        rows.borrow_mut().push((i.clone(), check, target, here));
    }
    let none = overview.instances.is_empty();
    let column = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_top(12)
        .margin_bottom(24)
        .margin_start(24)
        .margin_end(24)
        .build();
    if none {
        let text = tr("Create an instance first. It can go into the library already");
        column.append(&gtk::Label::builder().label(text).wrap(true).build());
    } else {
        column.append(&list);
    }
    let back = version.is_some_and(|v| {
        rows.borrow().iter().any(|(_, _, _, h)| h.as_ref().is_some_and(|h| compare_versions(h, v).is_gt()))
    });
    let hint = match version {
        Some(_) if back => tr("Instances that go back are pinned, so that they stay on this version"),
        None if rows.borrow().iter().any(|r| r.3.is_some()) => {
            tr("Removing it from an instance also removes its preferences there")
        }
        _ => "",
    };
    if !hint.is_empty() {
        let hint = gtk::Label::builder().label(hint).wrap(true).justify(gtk::Justification::Center);
        column.append(&hint.css_classes(["dim-label"]).build());
    }

    let dialog = adw::Dialog::builder().title(tr("Choose Instances")).content_width(440).build();
    let cancel = gtk::Button::builder().label(tr("Cancel")).build();
    let ok = gtk::Button::builder().css_classes(["suggested-action"]).build();
    let subtitle = version.map_or_else(|| e.package.name.clone(), |v| format!("{} {v}", e.package.name));
    let header = adw::HeaderBar::builder()
        .show_start_title_buttons(false)
        .show_end_title_buttons(false)
        .title_widget(&adw::WindowTitle::new(tr("Choose Instances"), &subtitle))
        .build();
    header.pack_start(&cancel);
    header.pack_end(&ok);
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .child(&column)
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

    let key = key.clone();
    let order = Rc::new({
        let (rows, key, exact) = (rows.clone(), key.clone(), version.is_some());
        move || -> Vec<(Instance, Change, bool)> {
            let rows = rows.borrow();
            let change = |(i, check, target, here): &Choice| {
                let install = |v: &String| Change::Install { key: key.clone(), version: v.clone() };
                let (change, back) = match (check.is_active(), here, target) {
                    (true, None, Some(t)) => (install(t), false),
                    (true, Some(h), Some(t)) if exact && h != t => (install(t), compare_versions(h, t).is_gt()),
                    (false, Some(_), _) if !exact => (Change::Remove { key: key.clone() }, false),
                    _ => return None,
                };
                Some((i.clone(), change, back))
            };
            rows.iter().filter_map(change).collect()
        }
    });
    // Something that is only in a repository can also be kept without installing it.
    let keep = e.resource.is_none() && e.places.is_empty() && e.listing.is_some();
    let update = {
        let (ok, order) = (ok.clone(), order.clone());
        move || {
            let nothing = order().is_empty();
            ok.set_label(if keep && nothing { tr("Add to Library") } else { tr("Apply") });
            ok.set_sensitive(keep || !nothing);
        }
    };
    update();
    let update = Rc::new(update);
    for (_, check, _, _) in rows.borrow().iter() {
        let update = update.clone();
        check.connect_toggled(move |_| update());
    }
    let focus = ok.clone();
    let (state, d, listing) = (state.clone(), dialog.downgrade(), e.listing.clone());
    ok.connect_clicked(move |_| {
        let list = order();
        if let Some(d) = d.upgrade() {
            d.close();
        }
        if list.is_empty() {
            if let Some(l) = listing.clone() {
                glib::spawn_future_local(only_download(state.clone(), l));
            }
            return;
        }
        for (i, _, back) in &list {
            if *back && let Err(e) = state.library.pin(&i.id, &key, true) {
                state.say(&e.to_string());
            }
        }
        state.change(list.into_iter().map(|(i, c, _)| (i.id, c)).collect());
    });
    dialog.set_focus(Some(&focus));
    dialog.present(Some(near));
}

async fn only_download(state: Rc<State>, l: blendhub_core::Listing) {
    let (library, sources, name) = (state.library.clone(), state.sources.clone(), l.package.name.clone());
    let (repo, token) = (state.repository(&l.repo), state.token(&l.repo));
    state.say(&trf("Downloading {0}…", &[&name]));
    let result = gio::spawn_blocking(move || {
        let repo =
            repo.ok_or_else(|| blendhub_core::Error::Change(tr("The repository is no longer connected").into()))?;
        let cancel = blendhub_core::Cancel::default();
        library.download_extension(&sources, &repo, token.as_deref(), &l, &cancel, &|_, _| {})
    });
    match result.await {
        Ok(Ok(_)) => state.say(&trf("{0} is in the library", &[&name])),
        Ok(Err(e)) => state.say(&format!("{name}: {e}")),
        Err(_) => state.say(tr("Something went wrong")),
    }
    state.changed();
}

fn link_row(title: &str, subtitle: &str, url: String) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(title).subtitle(subtitle).use_markup(false).activatable(true).build();
    row.add_suffix(&gtk::Image::from_icon_name("adw-external-link-symbolic"));
    row.connect_activated(move |row| {
        let window = row.root().and_downcast::<gtk::Window>();
        gtk::UriLauncher::new(&url).launch(window.as_ref(), gio::Cancellable::NONE, |_| {});
    });
    row
}

/// Where new versions come from, besides the place the resource was added from.
fn links(state: &Rc<State>, key: &Key, l: &Links, waiting: Option<&str>) -> adw::PreferencesGroup {
    let description = match (l.is_empty(), waiting) {
        (true, _) => {
            tr("Add a GitHub project or a shop page, such as one on Gumroad, to hear about new versions").into()
        }
        (false, Some(v)) => trf(
            "Version {0} is out. Get Update opens its page, and Blendhub adds the file when it arrives in the Downloads folder",
            &[&v],
        ),
        (false, None) if l.product.is_some() => {
            tr("Get new versions from the shop page. Blendhub adds them when they arrive in the Downloads folder")
                .into()
        }
        (false, None) => tr("New releases are added to the library by themselves").into(),
    };
    let group = adw::PreferencesGroup::builder().title(tr("New Versions From")).description(description).build();
    let edit = gtk::Button::builder()
        .label(if l.is_empty() { tr("Add…") } else { tr("Edit…") })
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    let (s, k, current) = (state.clone(), key.clone(), l.clone());
    edit.connect_clicked(move |b| edit_links(&s, &k, &current, b));
    group.set_header_suffix(Some(&edit));
    if let Some(p) = &l.product {
        let title = if crate::downloads::is_gumroad(p) { tr("Gumroad") } else { tr("Product Page") };
        group.add(&link_row(title, p, p.clone()));
    }
    if let Some(g) = &l.github {
        group.add(&link_row(tr("GitHub"), &g.to_string(), g.releases_url()));
    }
    group
}

fn edit_links(state: &Rc<State>, key: &Key, current: &Links, near: &gtk::Button) {
    let dialog = adw::Dialog::builder().title(tr("New Versions From")).content_width(460).build();
    let product = adw::EntryRow::builder()
        .title(tr("Product Page, Such as on Gumroad"))
        .text(current.product.clone().unwrap_or_default())
        .input_purpose(gtk::InputPurpose::Url)
        .build();
    let github = adw::EntryRow::builder()
        .title(tr("GitHub Project, Such as owner/name"))
        .text(current.github.as_ref().map(|g| g.to_string()).unwrap_or_default())
        .build();
    let group = adw::PreferencesGroup::builder()
        .description(tr(
            "A project that only publishes its versions works too: Blendhub then says when a new one is out",
        ))
        .build();
    group.add(&product);
    group.add(&github);
    let page = adw::PreferencesPage::new();
    page.add(&group);
    let cancel = gtk::Button::with_label(tr("Cancel"));
    let save = gtk::Button::builder().label(tr("Save")).css_classes(["suggested-action"]).build();
    let header = adw::HeaderBar::builder().show_start_title_buttons(false).show_end_title_buttons(false).build();
    header.pack_start(&cancel);
    header.pack_end(&save);
    let view = adw::ToolbarView::builder().content(&page).build();
    view.add_top_bar(&header);
    dialog.set_child(Some(&view));
    let d = dialog.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(d) = d.upgrade() {
            d.close();
        }
    });
    let (s, k, d, old) = (state.clone(), key.clone(), dialog.downgrade(), current.github.clone());
    save.connect_clicked(move |_| {
        let text = product.text().trim().to_owned();
        let page = (!text.is_empty()).then_some(text);
        let page_fine = page.as_ref().is_none_or(|p| p.starts_with("https://") && blendhub_core::host(p).is_some());
        product.set_css_classes(if page_fine { &[] } else { &["error"] });
        let text = github.text().trim().to_owned();
        let project = (!text.is_empty()).then(|| GitHub::parse(&text));
        github.set_css_classes(if matches!(project, Some(None)) { &["error"] } else { &[] });
        if !page_fine || matches!(project, Some(None)) {
            return;
        }
        let links = Links { product: page, github: project.flatten() };
        let ask = links.github.is_some() && links.github != old;
        if let Err(e) = s.library.set_links(&k, links) {
            return s.say(&e.to_string());
        }
        if let Some(d) = d.upgrade() {
            d.close();
        }
        s.changed();
        if ask {
            let (s, k) = (s.clone(), k.clone());
            glib::spawn_future_local(async move {
                let (library, sources, key) = (s.library.clone(), s.sources.clone(), k.clone());
                let found = gio::spawn_blocking(move || library.check_github_for(&sources, &key)).await.ok().flatten();
                s.changed();
                match found {
                    Some(Ok(Found::Added(_, st))) => {
                        s.say(&trf("{0} {1} is in the library", &[&st.package.name, &st.package.version]))
                    }
                    Some(Ok(Found::Announced(_, v))) => s.say(&trf("Version {0} is out", &[&v])),
                    Some(Ok(Found::Nothing)) => s.say(tr("This is the newest version")),
                    Some(Err(e)) => s.say(&trf("GitHub could not be asked: {0}", &[&e])),
                    None => {}
                }
            });
        }
    });
    dialog.present(Some(near));
}
