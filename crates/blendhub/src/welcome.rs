//! The first start: what Blendhub is, a first Blender, and how files open.

use crate::{APP_ID, builds::BuildsPage, desktop, state::State};
use adw::prelude::*;
use blendhub_core::{Channel, Fork, RemoteBuild, Start, normal_settings_for};
use blendhub_core::{tr, trf};
use gtk::{gio, glib};
use std::{cell::RefCell, path::PathBuf, rc::Rc};

/// What the first Blender comes from.
#[derive(Clone)]
enum First {
    Download(RemoteBuild),
    Folder,
    Nothing,
}

/// Shown once, when the library is still empty.
pub fn wanted(state: &State) -> bool {
    !state.config.borrow().welcomed && state.library.list().is_empty() && state.library.list_instances().is_empty()
}

fn page(icon: Option<&str>, title: &str, text: &str) -> (gtk::Box, gtk::Box) {
    let column = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_start(24)
        .margin_end(24)
        .margin_top(12)
        .margin_bottom(12)
        .valign(gtk::Align::Center)
        .hexpand(true)
        .build();
    if let Some(icon) = icon {
        column.append(&gtk::Image::builder().icon_name(icon).pixel_size(128).css_classes(["icon-dropshadow"]).build());
    }
    let heading = gtk::Label::builder()
        .label(title)
        .wrap(true)
        .justify(gtk::Justification::Center)
        .css_classes(["title-1"])
        .build();
    heading.set_accessible_role(gtk::AccessibleRole::Heading);
    column.append(&heading);
    if !text.is_empty() {
        column.append(&gtk::Label::builder().label(text).wrap(true).justify(gtk::Justification::Center).build());
    }
    let more = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(18).build();
    column.append(&more);
    (column, more)
}

pub fn show(state: &Rc<State>, builds: &Rc<BuildsPage>, near: &impl IsA<gtk::Widget>) {
    let dialog = adw::Dialog::builder().title(tr("Welcome")).content_width(560).content_height(600).build();
    let carousel = adw::Carousel::builder().allow_scroll_wheel(false).allow_mouse_drag(false).vexpand(true).build();

    let (one, _) = page(
        Some(APP_ID),
        tr("Welcome to Blendhub"),
        tr(
            "Keep several versions of Blender side by side. Each instance has its own settings and add-ons, so a change in one never breaks another.",
        ),
    );
    carousel.append(&one);

    let (two, choices) =
        page(None, tr("Choose a First Blender"), tr("Others can be added any time on the Builds page."));
    let group = adw::PreferencesGroup::new();
    let loading = adw::ActionRow::builder().title(tr("Looking for the newest releases…")).build();
    loading.add_prefix(&gtk::Spinner::builder().spinning(true).build());
    group.add(&loading);
    let first: Rc<RefCell<First>> = Rc::new(RefCell::new(First::Nothing));
    let checks: Rc<RefCell<Option<gtk::CheckButton>>> = Rc::default();
    let add_choice = {
        let (group, first, checks) = (group.clone(), first.clone(), checks.clone());
        move |title: &str, about: &str, value: First, active: bool| {
            let check = gtk::CheckButton::builder().valign(gtk::Align::Center).build();
            check.set_group(checks.borrow().as_ref());
            checks.borrow_mut().get_or_insert(check.clone());
            let row = adw::ActionRow::builder()
                .title(title)
                .subtitle(about)
                .use_markup(false)
                .activatable_widget(&check)
                .build();
            row.add_prefix(&check);
            group.add(&row);
            let first = first.clone();
            check.connect_toggled(move |c| {
                if c.is_active() {
                    *first.borrow_mut() = value.clone();
                }
            });
            if active {
                check.set_active(true);
            }
        }
    };
    choices.append(&group);
    let settings = normal_settings_for(Fork::Blender, blendhub_core::Version::new(99, 0, 0));
    let instance = adw::SwitchRow::builder()
        .title(tr("Create an Instance When It Is Ready"))
        .subtitle(match &settings {
            Some((v, _)) => trf("With a copy of your settings from Blender {0}", &[&(v.series())]),
            None => tr("With fresh settings").into(),
        })
        .active(true)
        .build();
    let more = adw::PreferencesGroup::new();
    more.add(&instance);
    choices.append(&more);
    carousel.append(&two);

    // Releases come from the same list as on the Builds page.
    {
        let (sources, add_choice, group, loading) =
            (state.sources.clone(), add_choice.clone(), group.clone(), loading.clone());
        glib::spawn_future_local(async move {
            let found =
                gio::spawn_blocking(move || sources.releases()).await.ok().and_then(Result::ok).unwrap_or_default();
            group.remove(&loading);
            let stable = found.iter().find(|b| b.channel == Channel::Stable);
            let lts = found.iter().find(|b| b.channel == Channel::Lts);
            let with_size = |text: &str, b: &RemoteBuild| match b.size {
                Some(n) => format!("{text}, {}", glib::format_size(n)),
                None => text.to_owned(),
            };
            if let Some(b) = stable {
                add_choice(
                    &trf("Blender {0}", &[&b.version]),
                    &with_size(tr("Newest release"), b),
                    First::Download(b.clone()),
                    true,
                );
            }
            if let Some(b) = lts {
                add_choice(
                    &trf("Blender {0} LTS", &[&b.version]),
                    &with_size(tr("Long-term support, for steady work"), b),
                    First::Download(b.clone()),
                    stable.is_none(),
                );
            }
            if found.is_empty() {
                add_choice(
                    tr("Download Later"),
                    tr("blender.org could not be reached. Try again on the Builds page"),
                    First::Nothing,
                    true,
                );
            }
            add_choice(
                tr("One Already on This Computer…"),
                tr("Choose its folder; it stays where it is"),
                First::Folder,
                false,
            );
            if !found.is_empty() {
                add_choice(tr("Not Now"), "", First::Nothing, false);
            }
        });
    }

    let (three, opening) = page(None, tr("Opening Blender"), tr("Both can be changed later in Preferences."));
    let files = adw::PreferencesGroup::new();
    let takes = adw::SwitchRow::builder()
        .title(tr("Open .blend Files with Blendhub"))
        .subtitle(tr("Asks which instance to use, and remembers the answer if you like"))
        .active(desktop::opens_blend_files())
        .build();
    let close = adw::SwitchRow::builder()
        .title(tr("Close Blendhub After Launching"))
        .active(state.config.borrow().close_after_launch)
        .build();
    files.add(&takes);
    files.add(&close);
    opening.append(&files);
    carousel.append(&three);

    let back = gtk::Button::builder().label(tr("_Back")).use_underline(true).css_classes(["pill"]).build();
    let next =
        gtk::Button::builder().label(tr("_Next")).use_underline(true).css_classes(["pill", "suggested-action"]).build();
    let dots = adw::CarouselIndicatorDots::builder().carousel(&carousel).hexpand(true).build();
    let bottom =
        gtk::Box::builder().spacing(12).margin_start(18).margin_end(18).margin_top(12).margin_bottom(18).build();
    bottom.append(&back);
    bottom.append(&dots);
    bottom.append(&next);
    let header = adw::HeaderBar::builder().show_title(false).build();
    let view = adw::ToolbarView::builder().content(&carousel).build();
    view.add_top_bar(&header);
    view.add_bottom_bar(&bottom);
    dialog.set_child(Some(&view));

    let position = {
        let (carousel, back, next) = (carousel.clone(), back.clone(), next.clone());
        move || {
            let at = carousel.position().round() as u32;
            // Hidden but keeping its place, so the dots stay in the middle.
            back.set_opacity(if at > 0 { 1.0 } else { 0.0 });
            back.set_sensitive(at > 0);
            next.set_label(if at + 1 == carousel.n_pages() { tr("_Start Using Blendhub") } else { tr("_Next") });
        }
    };
    position();
    let p = position.clone();
    carousel.connect_position_notify(move |_| p());
    let c = carousel.clone();
    back.connect_clicked(move |_| {
        let at = c.position().round() as u32;
        if at > 0 {
            c.scroll_to(&c.nth_page(at - 1), true);
        }
    });

    let s = state.clone();
    dialog.connect_closed(move |_| s.set_config(|c| c.welcomed = true));

    let (s, b, d) = (state.clone(), builds.clone(), dialog.downgrade());
    next.connect_clicked(move |button| {
        let at = carousel.position().round() as u32;
        if at + 1 < carousel.n_pages() {
            return carousel.scroll_to(&carousel.nth_page(at + 1), true);
        }
        s.set_config(|c| c.close_after_launch = close.is_active());
        if takes.is_active() && !desktop::opens_blend_files() {
            match desktop::take_blend_files() {
                Ok(before) => s.set_config(|c| c.previous_app = before),
                Err(e) => s.say(&trf("Blend files could not be taken over: {0}", &[&e])),
            }
        }
        let start = if settings.is_some() { Start::CopyNormal } else { Start::Fresh };
        let make = instance.is_active();
        match first.borrow().clone() {
            First::Download(build) => {
                if make {
                    *s.shelf.first_instance.borrow_mut() = Some((build.id(), start));
                }
                b.enqueue(build);
            }
            First::Folder => {
                let (s, window) = (s.clone(), button.root().and_downcast::<gtk::Window>());
                glib::spawn_future_local(async move {
                    let chooser =
                        gtk::FileDialog::builder().title(tr("Choose a Blender Folder")).accept_label(tr("Add")).build();
                    let Ok(folder) = chooser.select_folder_future(window.as_ref()).await else { return };
                    let Some(path) = folder.path() else { return };
                    add_existing(&s, path, make.then_some(start)).await;
                });
            }
            First::Nothing => {}
        }
        if let Some(d) = d.upgrade() {
            d.close();
        }
    });
    dialog.present(Some(near));
}

async fn add_existing(state: &Rc<State>, path: PathBuf, start: Option<Start>) {
    let library = state.library.clone();
    match gio::spawn_blocking(move || library.add_existing(&path)).await {
        Ok(Ok(b)) => {
            state.say(&trf("{0} is in the list", &[&(b.full_name())]));
            if let Some(start) = start {
                first_instance(state, &b, start);
            }
        }
        Ok(Err(e)) => state.say(&e.to_string()),
        Err(_) => {}
    }
    state.changed();
}

/// Makes the instance that the Welcome screen promised.
pub fn first_instance(state: &State, build: &blendhub_core::InstalledBuild, start: Start) {
    let start = if start == Start::CopyNormal && normal_settings_for(build.fork, build.version).is_none() {
        Start::Fresh
    } else {
        start
    };
    match state.library.create_instance(tr("Main"), blendhub_core::Color::default(), build, start) {
        Ok(i) => state.say(&trf("{0} is ready in the instance “{1}”", &[&build.full_name(), &i.name])),
        Err(e) => state.say(&trf("The instance could not be made: {0}", &[&e])),
    }
}
