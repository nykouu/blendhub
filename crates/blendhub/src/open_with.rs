//! The chooser for opening a file.

use crate::{state::State, widgets::tile};
use adw::prelude::*;
use blendhub_core::{Fit, rank, saved_with};
use blendhub_core::{tr, trf};
use std::{cell::RefCell, path::Path, rc::Rc};

/// Shows the chooser over a window of the app.
pub fn dialog(state: &Rc<State>, file: &Path, preferred: Option<&str>, near: &impl IsA<gtk::Widget>) {
    let dialog = adw::Dialog::builder().title(tr("Open With")).content_width(500).build();
    let weak = dialog.downgrade();
    let view = content(state, file, preferred, move || {
        if let Some(d) = weak.upgrade() {
            d.close();
        }
    });
    dialog.set_default_widget(Some(&view.1));
    dialog.set_child(Some(&view.0));
    dialog.present(Some(near));
}

/// Shows the chooser as a window of its own, for a file opened from outside.
pub fn window(state: &Rc<State>, file: &Path, app: &adw::Application) {
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title(tr("Open With"))
        .default_width(500)
        .resizable(false)
        .build();
    let weak = window.downgrade();
    let view = content(state, file, None, move || {
        if let Some(w) = weak.upgrade() {
            w.close();
        }
    });
    let keys = gtk::EventControllerKey::new();
    let weak = window.downgrade();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gtk::gdk::Key::Escape
            && let Some(w) = weak.upgrade()
        {
            w.close();
            return gtk::glib::Propagation::Stop;
        }
        gtk::glib::Propagation::Proceed
    });
    window.add_controller(keys);
    window.set_content(Some(&view.0));
    window.set_default_widget(Some(&view.1));
    window.present();
}

fn content(
    state: &Rc<State>,
    file: &Path,
    preferred: Option<&str>,
    close: impl Fn() + 'static,
) -> (adw::ToolbarView, gtk::Button) {
    let version = saved_with(file);
    let instances = rank(state.library.list_instances(), &state.library.list(), version);
    let close = Rc::new(close);

    let cancel = gtk::Button::builder().label(tr("Cancel")).build();
    let open = gtk::Button::builder().label(tr("Open")).css_classes(["suggested-action"]).build();
    let header = adw::HeaderBar::builder().show_start_title_buttons(false).show_end_title_buttons(false).build();
    header.pack_start(&cancel);
    header.pack_end(&open);
    let c = close.clone();
    cancel.connect_clicked(move |_| c());

    let column = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_top(6)
        .margin_bottom(24)
        .margin_start(24)
        .margin_end(24)
        .build();
    let names = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(3).build();
    names.append(
        &gtk::Label::builder()
            .label(file.file_name().unwrap_or_default().to_string_lossy())
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .justify(gtk::Justification::Center)
            .css_classes(["title-4"])
            .build(),
    );
    let about = match version {
        Some(v) => trf("Saved with Blender {0}", &[&(v.series())]),
        None => tr("The Blender version of this file could not be read").into(),
    };
    names.append(&gtk::Label::builder().label(&about).wrap(true).css_classes(["dim-label"]).build());
    column.append(&names);

    let warning = gtk::Label::builder()
        .label(tr("This Blender is older than the file. Newer data may be lost when saving."))
        .wrap(true)
        .justify(gtk::Justification::Center)
        .css_classes(["warning"])
        .visible(false)
        .build();
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .valign(gtk::Align::Start)
        .margin_top(2)
        .margin_bottom(4)
        .margin_start(2)
        .margin_end(2)
        .build();
    let selected = Rc::new(RefCell::new(String::new()));
    let start = preferred.filter(|p| instances.iter().any(|(i, _, _)| i.id == *p)).map(str::to_owned);
    let start = start.or_else(|| instances.first().map(|(i, _, _)| i.id.clone())).unwrap_or_default();
    let mut first: Option<gtk::CheckButton> = None;
    for (n, (i, blender, fit)) in instances.iter().enumerate() {
        let check = gtk::CheckButton::builder().valign(gtk::Align::Center).build();
        check.set_group(first.as_ref());
        let about = match fit {
            Some(Fit::Same) => trf("Blender {0}, same version as the file", &[&blender]),
            Some(Fit::Newer(_)) => trf("Blender {0}, newer than the file", &[&blender]),
            Some(Fit::Older(_)) => trf("Blender {0}, older than the file", &[&blender]),
            None => trf("Blender {0}", &[&blender]),
        };
        let row = adw::ActionRow::builder()
            .title(&i.name)
            .subtitle(about)
            .use_markup(false)
            .activatable_widget(&check)
            .build();
        row.add_prefix(&check);
        if n == 0 && matches!(fit, Some(Fit::Same | Fit::Newer(_))) {
            row.add_suffix(
                &gtk::Label::builder().label(tr("Best Match")).css_classes(["caption-heading", "accent"]).build(),
            );
        }
        row.add_suffix(&tile(&blender.series(), i));
        let (selected, warning, id, older) =
            (selected.clone(), warning.clone(), i.id.clone(), matches!(fit, Some(Fit::Older(_))));
        check.connect_toggled(move |c| {
            if c.is_active() {
                *selected.borrow_mut() = id.clone();
                warning.set_visible(older);
            }
        });
        check.set_active(i.id == start);
        list.append(&row);
        first.get_or_insert(check);
    }
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(420)
        .child(&list)
        .build();
    column.append(&scroller);
    column.append(&warning);
    let keep = gtk::CheckButton::with_label(tr("Always open this file with this instance"));
    column.append(&keep);

    let (state, file) = (state.clone(), file.to_owned());
    open.connect_clicked(move |_| {
        let id = selected.borrow().clone();
        if keep.is_active() {
            state.set_config(|c| drop(c.choices.insert(file.clone(), id.clone())));
        }
        close();
        state.launch(&id, Some(&file));
    });
    let view = adw::ToolbarView::builder().content(&column).build();
    view.add_top_bar(&header);
    (view, open)
}
