//! Small pieces used by several views.

use adw::prelude::*;
use blendhub_core::{Color, Instance, Kind};
use gtk::{gio, glib};
use std::{cell::Cell, path::Path, rc::Rc};

pub fn color_class(color: Color) -> &'static str {
    match color {
        Color::Blue => "instance-blue",
        Color::Purple => "instance-purple",
        Color::Orange => "instance-orange",
        Color::Red => "instance-red",
        Color::Brown => "instance-brown",
        Color::Gray => "instance-gray",
    }
}

/// A small colored label, such as the version of an instance.
pub fn tile(text: &str, instance: &Instance) -> gtk::Label {
    let label = gtk::Label::builder()
        .label(text)
        .tooltip_text(&instance.name)
        .valign(gtk::Align::Center)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(16)
        .css_classes(["tile", "numeric", color_class(instance.color)])
        .build();
    // The tooltip names the instance, which a screen reader would otherwise not say.
    label.update_property(&[gtk::accessible::Property::Label(&format!("{}, {text}", instance.name))]);
    label
}

/// A row of color buttons. `changed` runs when another color is picked.
pub fn color_buttons(selected: Color, changed: impl Fn(Color) + 'static) -> gtk::Box {
    let line = gtk::Box::builder().spacing(6).valign(gtk::Align::Center).build();
    let changed = Rc::new(changed);
    let ready = Rc::new(Cell::new(false));
    let mut first: Option<gtk::ToggleButton> = None;
    for color in Color::ALL {
        let button = gtk::ToggleButton::builder()
            .accessible_role(gtk::AccessibleRole::Radio)
            .tooltip_text(color.name())
            .css_classes(["color-button", "circular", color_class(color)])
            .build();
        let check = gtk::Image::from_icon_name("object-select-symbolic");
        button.set_child(Some(&check));
        button
            .bind_property("active", &check, "opacity")
            .transform_to(|_, on: bool| Some(if on { 1.0 } else { 0.0 }))
            .sync_create()
            .build();
        button.set_group(first.as_ref());
        button.set_active(color == selected);
        let (changed, ready) = (changed.clone(), ready.clone());
        button.connect_toggled(move |b| {
            if b.is_active() && ready.get() {
                changed(color);
            }
        });
        line.append(&button);
        first.get_or_insert(button);
    }
    ready.set(true);
    line
}

pub fn heading(text: &str) -> gtk::Label {
    gtk::Label::builder().label(text).xalign(0.0).hexpand(true).css_classes(["heading"]).build()
}

pub fn open_folder(near: &impl IsA<gtk::Widget>, folder: &Path) {
    let window = near.root().and_downcast::<gtk::Window>();
    gtk::FileLauncher::new(Some(&gio::File::for_path(folder))).launch(window.as_ref(), gio::Cancellable::NONE, |r| {
        if let Err(e) = r {
            glib::g_warning!("blendhub", "could not open folder: {e}");
        }
    });
}

/// "~/Projects/kitchen" for folders in the home folder.
pub fn short_path(path: &Path) -> String {
    match path.strip_prefix(glib::home_dir()) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

/// "8 December 2026" in the user's language.
pub fn day(unix: i64) -> Option<String> {
    glib::DateTime::from_unix_utc(unix).ok()?.format("%-e %B %Y").ok().map(|s| s.trim().to_owned())
}

/// Adds an action without parameters to a group.
pub fn add_action(group: &gio::SimpleActionGroup, name: &str, run: impl Fn() + 'static) -> gio::SimpleAction {
    let action = gio::SimpleAction::new(name, None);
    action.connect_activate(move |_, _| run());
    group.add_action(&action);
    action
}

pub fn kind_icon(kind: Kind) -> &'static str {
    match kind {
        Kind::AddOn => "application-x-addon-symbolic",
        Kind::Theme => "night-light-symbolic",
        Kind::AssetLibrary => "image-x-generic-symbolic",
    }
}

/// Replaces a scrolled page without jumping to its top.
pub fn replace_content(holder: &adw::Bin, new: &gtk::ScrolledWindow) {
    let before = holder.child().and_downcast::<gtk::ScrolledWindow>().map_or(0.0, |s| s.vadjustment().value());
    holder.set_child(Some(new));
    if before > 0.0 {
        // The height is only known after the next layout.
        let adjustment = new.vadjustment();
        let handler = Rc::new(Cell::new(None));
        let once = handler.clone();
        handler.set(Some(adjustment.connect_changed(move |a| {
            if a.upper() > a.page_size()
                && let Some(id) = once.take()
            {
                a.disconnect(id);
                a.set_value(before);
            }
        })));
    }
}
