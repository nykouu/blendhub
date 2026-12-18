//! Connecting a repository such as Superhive, and disconnecting it again.

use crate::{secrets, state::State};
use adw::prelude::*;
use blendhub_core::{Error, Repository, Version};
use blendhub_core::{tr, trf};
use gtk::{gio, glib};
use std::rc::Rc;

const HELP: &str =
    "https://support.superhivemarket.com/article/335-connecting-superhive-as-a-remote-repository-in-blender";

fn allowed(url: &str) -> bool {
    let local = ["http://localhost", "http://127.0.0.1", "http://[::1]"];
    url.starts_with("https://") || local.iter().any(|l| url.starts_with(l))
}

/// Asks for an address and a token. With `existing`, only for a new token. `done` runs once it works.
pub fn dialog(
    state: &Rc<State>,
    near: &impl IsA<gtk::Widget>,
    shop: bool,
    existing: Option<Repository>,
    done: impl Fn(Repository) + 'static,
) {
    let title = match (&existing, shop) {
        (Some(_), _) => tr("Change Token"),
        (None, true) => tr("Connect Superhive"),
        (None, false) => tr("Add Repository"),
    };
    let column = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_top(12)
        .margin_bottom(24)
        .margin_start(24)
        .margin_end(24)
        .build();
    let text = if shop {
        tr(
            "Open the receipt of an extension you bought on superhivemarket.com. Under Install in Blender as Extension, copy the repository address. The Superhive API Token link there makes a token, which is shown only once.",
        )
    } else {
        tr(
            "A repository in the format Blender uses, such as a creator’s own. Its address ends the way it does in Blender’s Add Remote Repository.",
        )
    };
    column.append(&gtk::Label::builder().label(text).wrap(true).xalign(0.0).build());
    if shop {
        let link = gtk::LinkButton::builder()
            .uri(HELP)
            .label(tr("Superhive’s Instructions"))
            .halign(gtk::Align::Start)
            .build();
        column.append(&link);
    }
    let fields = adw::PreferencesGroup::new();
    let name = adw::EntryRow::builder().title(tr("Name")).text(if shop { tr("Superhive") } else { "" }).build();
    let address = adw::EntryRow::builder().title(tr("Repository Address")).build();
    let needs = adw::SwitchRow::builder().title(tr("Requires Access Token")).active(true).build();
    let token = adw::PasswordEntryRow::builder().title(tr("Access Token")).activates_default(true).build();
    if let Some(r) = &existing {
        name.set_text(&r.name);
        address.set_text(&r.url);
        for w in [name.upcast_ref::<gtk::Widget>(), address.upcast_ref()] {
            w.set_sensitive(false);
        }
        needs.set_visible(false);
    }
    if shop {
        needs.set_visible(false);
    }
    needs.bind_property("active", &token, "visible").sync_create().build();
    fields.add(&name);
    fields.add(&address);
    fields.add(&needs);
    fields.add(&token);
    column.append(&fields);
    let note = gtk::Label::builder()
        .label(tr("The token is kept in your system keyring and only sent to this repository’s site."))
        .wrap(true)
        .xalign(0.0)
        .css_classes(["dim-label", "caption"])
        .build();
    column.append(&note);
    let problem = gtk::Label::builder().wrap(true).xalign(0.0).css_classes(["error"]).visible(false).build();
    column.append(&problem);

    let dialog = adw::Dialog::builder().title(title).content_width(480).build();
    let cancel = gtk::Button::builder().label(tr("Cancel")).build();
    let ok = gtk::Button::builder()
        .label(if existing.is_some() { tr("Save") } else { tr("Connect") })
        .css_classes(["suggested-action"])
        .build();
    let spinner = gtk::Spinner::new();
    let header = adw::HeaderBar::builder().show_start_title_buttons(false).show_end_title_buttons(false).build();
    header.pack_start(&cancel);
    header.pack_end(&ok);
    header.pack_end(&spinner);
    let view = adw::ToolbarView::builder().content(&column).build();
    view.add_top_bar(&header);
    dialog.set_child(Some(&view));
    dialog.set_default_widget(Some(&ok));
    let d = dialog.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(d) = d.upgrade() {
            d.close();
        }
    });

    let focus: gtk::Widget = if existing.is_some() { token.clone().upcast() } else { address.clone().upcast() };
    dialog.set_focus(Some(&focus));
    let done = Rc::new(done);
    let (state, weak) = (state.clone(), dialog.downgrade());
    ok.connect_clicked(move |ok| {
        let wanted = Wanted {
            name: name.text().trim().to_owned(),
            url: address.text().trim().to_owned(),
            token: (needs.is_active() || shop).then(|| token.text().trim().to_owned()),
            existing: existing.clone(),
        };
        let parts = (state.clone(), weak.clone(), ok.clone(), spinner.clone(), problem.clone(), done.clone());
        glib::spawn_future_local(async move {
            let (state, weak, ok, spinner, problem, done) = parts;
            ok.set_sensitive(false);
            spinner.set_spinning(true);
            let result = try_connect(&state, wanted, &problem).await;
            spinner.set_spinning(false);
            ok.set_sensitive(true);
            match result {
                Ok(repo) => {
                    if let Some(d) = weak.upgrade() {
                        d.close();
                    }
                    state.changed();
                    state.load_catalogs(true);
                    done(repo);
                }
                Err(text) => {
                    problem.set_label(&text);
                    problem.set_visible(true);
                }
            }
        });
    });

    dialog.present(Some(near));
}

struct Wanted {
    name: String,
    url: String,
    token: Option<String>,
    existing: Option<Repository>,
}

async fn try_connect(state: &Rc<State>, w: Wanted, progress: &gtk::Label) -> Result<Repository, String> {
    let say = |text: &str| {
        progress.set_label(text);
        progress.remove_css_class("error");
        progress.set_visible(true);
    };
    let shown = |text: String| {
        progress.add_css_class("error");
        text
    };
    if w.name.is_empty() {
        return Err(shown(tr("A name is needed").into()));
    }
    if !allowed(&w.url) {
        return Err(shown(tr("The address has to start with https://").into()));
    }
    if w.token.as_ref().is_some_and(String::is_empty) {
        return Err(shown(tr("The token is missing").into()));
    }
    let all = state.repositories();
    if w.existing.is_none()
        && let Some(same) = all.iter().find(|r| Repository::same_url(&r.url, &w.url))
    {
        return Err(shown(trf("This repository is connected already, as {0}", &[&same.name])));
    }
    let mut repo = w.existing.clone().unwrap_or(Repository {
        module: String::new(),
        name: w.name.clone(),
        url: w.url.clone(),
        token: w.token.is_some(),
    });

    say(tr("Checking the address and token…"));
    let version: Option<Version> = state.library.catalog_versions().into_iter().next().flatten();
    let (sources, r, t) = (state.sources.clone(), repo.clone(), w.token.clone());
    let answer = gio::spawn_blocking(move || sources.catalog(&r, t.as_deref(), version)).await;
    match answer.unwrap_or_else(|_| Err(Error::Change(tr("Something went wrong").into()))) {
        Ok(_) => {}
        Err(Error::Server(404)) => return Err(shown(tr("Nothing was found at this address").into())),
        Err(Error::Format(_)) => return Err(shown(tr("This address does not lead to a repository list").into())),
        Err(e) => return Err(shown(e.to_string())),
    }

    if repo.module.is_empty() {
        // An instance may know it already. Then its add-ons keep their preferences.
        say(tr("Looking for it in your instances…"));
        let library = state.library.clone();
        let instances = state.overview().instances.clone();
        let url = w.url.clone();
        let (found, taken) = gio::spawn_blocking(move || {
            let (mut found, mut taken) = (None, Vec::new());
            for (i, b) in &instances {
                for r in library.blender_repositories(i, b).unwrap_or_default() {
                    if found.is_none() && !r.url.is_empty() && Repository::same_url(&r.url, &url) {
                        found = Some(r.module.clone());
                    }
                    taken.push(r.module);
                }
            }
            (found, taken)
        })
        .await
        .unwrap_or_default();
        let mut taken = taken;
        taken.extend(all.iter().map(|r| r.module.clone()));
        repo.module = found.unwrap_or_else(|| Repository::module_for(&w.name, &taken));
    }

    if let Some(t) = &w.token {
        match secrets::store(&repo.module, &repo.name, t).await {
            Ok(secrets::Place::Keyring) => {}
            Ok(secrets::Place::File) => {
                state.say(tr("No keyring is running, so the token is in a file only you can read"));
            }
            Err(e) => return Err(shown(trf("The token could not be saved: {0}", &[&e]))),
        }
        state.shelf.tokens.borrow_mut().insert(repo.module.clone(), t.clone());
    }
    let mut list = state.library.repositories();
    list.retain(|r| r.module != repo.module);
    list.push(repo.clone());
    state.library.save_repositories(&list).map_err(|e| shown(e.to_string()))?;
    state.shelf.problems.borrow_mut().remove(&repo.module);
    progress.set_visible(false);
    Ok(repo)
}

pub async fn disconnect(state: Rc<State>, repo: Repository, near: adw::OverlaySplitView) {
    let dialog = adw::AlertDialog::builder()
        .heading(trf("Disconnect {0}?", &[&repo.name]))
        .body(tr("Its token is removed from this computer. Its add-ons stay in the library and in your instances, but no longer get updates."))
        .close_response("cancel")
        .default_response("cancel")
        .build();
    dialog.add_responses(&[("cancel", tr("_Cancel")), ("remove", tr("_Disconnect"))]);
    dialog.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
    if dialog.choose_future(Some(&near)).await != "remove" {
        return;
    }
    let mut list = state.library.repositories();
    list.retain(|r| r.module != repo.module);
    if let Err(e) = state.library.save_repositories(&list) {
        return state.say(&e.to_string());
    }
    secrets::forget(&repo.module).await;
    state.shelf.tokens.borrow_mut().remove(&repo.module);
    state.shelf.problems.borrow_mut().remove(&repo.module);
    state.shelf.catalogs.borrow_mut().retain(|(m, _), _| *m != repo.module);
    state.say(&trf("{0} disconnected", &[&repo.name]));
    state.changed();
}
