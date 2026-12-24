//! Small pieces used by several views.

use adw::prelude::*;
use blendhub_core::{Color, Instance, Kind, Rgb, tr};
use gtk::{gio, glib};
use std::{cell::Cell, path::Path, rc::Rc};

pub use crate::style::color_class;

/// A small colored label, such as the version of an instance.
pub fn tile(text: &str, instance: &Instance) -> gtk::Label {
    let label = gtk::Label::builder()
        .label(text)
        .tooltip_text(&instance.name)
        .valign(gtk::Align::Center)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(16)
        .css_classes(["tile", "numeric", &color_class(instance.color)])
        .build();
    // The tooltip names the instance, which a screen reader would otherwise not say.
    label.update_property(&[gtk::accessible::Property::Label(&format!("{}, {text}", instance.name))]);
    label
}

/// A "Color" row with a button for each color of the set and one for a color of the user's own.
/// `changed` runs when another color is picked.
pub fn color_row(selected: Color, changed: impl Fn(Color) + 'static) -> adw::PreferencesRow {
    let title = gtk::Label::builder().label(tr("Color")).xalign(0.0).build();
    let colors = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .column_spacing(6)
        .row_spacing(6)
        .min_children_per_line(4)
        .max_children_per_line(13)
        .homogeneous(true)
        .css_classes(["colors"])
        .build();
    let inside = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(9)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    inside.append(&title);
    inside.append(&colors);
    let row = adw::PreferencesRow::builder().title(tr("Color")).activatable(false).child(&inside).build();
    colors.update_relation(&[gtk::accessible::Relation::LabelledBy(&[title.upcast_ref()])]);

    let changed = Rc::new(changed);
    // The color shown as chosen, and whether a change comes from this code rather than the user.
    let current = Rc::new(Cell::new(selected));
    let quiet = Rc::new(Cell::new(true));
    let mut buttons = Vec::new();
    let mut first: Option<gtk::ToggleButton> = None;
    for color in Color::ALL.map(Some).into_iter().chain([None]) {
        let button = gtk::ToggleButton::builder()
            .accessible_role(gtk::AccessibleRole::Radio)
            .halign(gtk::Align::Center)
            .css_classes(["color-button", "circular"])
            .build();
        let check = gtk::Image::from_icon_name("object-select-symbolic");
        button.set_child(Some(&check));
        button
            .bind_property("active", &check, "opacity")
            .transform_to(|_, on: bool| Some(if on { 1.0 } else { 0.0 }))
            .sync_create()
            .build();
        button.set_group(first.as_ref());
        first.get_or_insert(button.clone());
        match color {
            Some(color) => {
                button.set_tooltip_text(Some(color.name()));
                button.add_css_class(&color_class(color));
                button.set_active(color == selected);
            }
            None => {
                button.set_tooltip_text(Some(tr("Custom Color…")));
                button.add_css_class("custom-color");
                if let Color::Custom(_) = selected {
                    button.add_css_class("has-color");
                    button.add_css_class(&color_class(selected));
                    button.set_active(true);
                }
            }
        }
        colors.append(&button);
        buttons.push((color, button));
    }
    for (color, button) in &buttons {
        let (changed, current, quiet) = (changed.clone(), current.clone(), quiet.clone());
        match *color {
            Some(color) => {
                button.connect_toggled(move |b| {
                    if b.is_active() && !quiet.get() {
                        current.set(color);
                        changed(color);
                    }
                });
            }
            // The custom button asks for a color each time it is pressed, also when it is already chosen.
            None => {
                let colors = colors.downgrade();
                button.connect_clicked(move |b| {
                    if quiet.get() {
                        return;
                    }
                    let start = current.get().rgb();
                    let initial = gtk::gdk::RGBA::new(
                        f32::from(start.0[0]) / 255.0,
                        f32::from(start.0[1]) / 255.0,
                        f32::from(start.0[2]) / 255.0,
                        1.0,
                    );
                    let dialog =
                        gtk::ColorDialog::builder().title(tr("Custom Color")).with_alpha(false).modal(true).build();
                    let window = b.root().and_downcast::<gtk::Window>();
                    let (b, changed, current, quiet, colors) =
                        (b.clone(), changed.clone(), current.clone(), quiet.clone(), colors.clone());
                    glib::spawn_future_local(async move {
                        let picked = dialog.choose_rgba_future(window.as_ref(), Some(&initial)).await;
                        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
                        match picked {
                            Ok(c) => {
                                let color = Color::Custom(Rgb([byte(c.red()), byte(c.green()), byte(c.blue())]));
                                for class in b.css_classes() {
                                    if class.starts_with("instance-") {
                                        b.remove_css_class(&class);
                                    }
                                }
                                b.add_css_class("has-color");
                                b.add_css_class(&color_class(color));
                                quiet.set(true);
                                b.set_active(true);
                                quiet.set(false);
                                current.set(color);
                                changed(color);
                            }
                            // Canceled: back to what was chosen before.
                            Err(_) => {
                                let Some(colors) = colors.upgrade() else { return };
                                let wanted = match current.get() {
                                    Color::Custom(_) => "custom-color".to_owned(),
                                    set => color_class(set),
                                };
                                let mut child = colors.first_child();
                                let found = std::iter::from_fn(|| {
                                    let this = child.take()?;
                                    child = this.next_sibling();
                                    Some(this)
                                })
                                .filter_map(|c| c.first_child().and_downcast::<gtk::ToggleButton>())
                                .find(|button| button.has_css_class(&wanted));
                                if let Some(button) = found {
                                    quiet.set(true);
                                    button.set_active(true);
                                    quiet.set(false);
                                }
                            }
                        }
                    });
                });
            }
        }
    }
    quiet.set(false);
    row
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
