use crate::{
    APP_ID,
    builds::BuildsPage,
    dialogs,
    instances::InstancesPage,
    resources::{self, ResourcesPage},
    state::State,
    widgets::open_folder,
};
use adw::prelude::*;
use blendhub_core::tr;
use gtk::{gio, glib};
use std::rc::Rc;

/// Presents the main window, and creates it when there is none.
pub fn show(app: &adw::Application, state: &Rc<State>) {
    match app.windows().into_iter().find(|w| w.widget_name() == "main") {
        Some(window) => window.present(),
        None => create(app, state),
    }
}

fn create(app: &adw::Application, state: &Rc<State>) {
    let toasts = adw::ToastOverlay::new();
    state.reset_views(Some(toasts.clone()));
    let navigation = adw::NavigationView::new();
    toasts.set_child(Some(&navigation));
    let instances = InstancesPage::new(state.clone(), navigation.clone());
    let builds = BuildsPage::new(state.clone(), state.sources.clone());
    let resources = ResourcesPage::new(state.clone(), navigation.clone());

    let stack = adw::ViewStack::new();
    stack.add_titled_with_icon(instances.widget(), Some("instances"), tr("Instances"), "view-grid-symbolic");
    stack.add_titled_with_icon(resources.widget(), Some("resources"), tr("Resources"), "user-bookmarks-symbolic");
    stack.add_titled_with_icon(builds.widget(), Some("builds"), tr("Builds"), "computer-symbolic");

    let switcher = adw::ViewSwitcher::builder().stack(&stack).policy(adw::ViewSwitcherPolicy::Wide).build();
    let switcher_bar = adw::ViewSwitcherBar::builder().stack(&stack).build();
    let header = adw::HeaderBar::builder().title_widget(&switcher).build();
    let add = gtk::Button::builder().icon_name("list-add-symbolic").action_name("win.add").build();
    header.pack_start(&add);

    let menu = gio::Menu::new();
    let first = gio::Menu::new();
    first.append(Some(tr("_Check for Updates")), Some("win.refresh"));
    first.append(Some(tr("_Open Library Folder")), Some("win.open-library"));
    menu.append_section(None, &first);
    let last = gio::Menu::new();
    last.append(Some(tr("_Preferences")), Some("win.preferences"));
    last.append(Some(tr("_About Blendhub")), Some("win.about"));
    menu.append_section(None, &last);
    let menu_button = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .menu_model(&menu)
        .tooltip_text(tr("Main Menu"))
        .primary(true)
        .build();
    header.pack_end(&menu_button);
    let search = gtk::ToggleButton::builder().icon_name("edit-find-symbolic").tooltip_text(tr("Search")).build();
    header.pack_end(&search);
    let percent = adw::ButtonContent::builder().icon_name("folder-download-symbolic").build();
    let downloading = gtk::Button::builder().child(&percent).visible(false).build();
    header.pack_end(&downloading);

    let entry = gtk::SearchEntry::builder().hexpand(true).build();
    let clamp = adw::Clamp::builder().maximum_size(480).child(&entry).build();
    let search_bar = gtk::SearchBar::builder().child(&clamp).build();
    search_bar.connect_entry(&entry);
    search.bind_property("active", &search_bar, "search-mode-enabled").bidirectional().sync_create().build();

    let view = adw::ToolbarView::builder().content(&stack).build();
    view.add_top_bar(&header);
    view.add_top_bar(&search_bar);
    view.add_bottom_bar(&switcher_bar);
    navigation.add(&adw::NavigationPage::builder().title(tr("Blendhub")).tag("main").child(&view).build());

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .name("main")
        .title(tr("Blendhub"))
        .default_width(1040)
        .default_height(700)
        .width_request(360)
        .height_request(294)
        .content(&toasts)
        .build();

    // The sidebar of resources needs more room than the rest. Only the last
    // breakpoint that fits is used, so the narrow one repeats this.
    let medium = adw::Breakpoint::new(adw::BreakpointCondition::parse("max-width: 760sp").unwrap());
    medium.add_setter(resources.widget(), "collapsed", Some(&true.to_value()));
    window.add_breakpoint(medium);

    // Narrow windows get the switcher at the bottom.
    let narrow = adw::Breakpoint::new(adw::BreakpointCondition::parse("max-width: 620sp").unwrap());
    narrow.add_setter(&header, "title-widget", Some(&None::<gtk::Widget>.to_value()));
    narrow.add_setter(&switcher_bar, "reveal", Some(&true.to_value()));
    narrow.add_setter(builds.available_header(), "orientation", Some(&gtk::Orientation::Vertical.to_value()));
    narrow.add_setter(resources.widget(), "collapsed", Some(&true.to_value()));
    narrow.add_setter(resources.search_line(), "orientation", Some(&gtk::Orientation::Vertical.to_value()));
    window.add_breakpoint(narrow);

    entry.connect_search_changed({
        let (instances, builds, resources) =
            (Rc::downgrade(&instances), Rc::downgrade(&builds), Rc::downgrade(&resources));
        move |e| {
            if let (Some(i), Some(b), Some(r)) = (instances.upgrade(), builds.upgrade(), resources.upgrade()) {
                i.search(&e.text());
                b.search(&e.text());
                r.search(&e.text());
            }
        }
    });

    let action = |name: &str, run: Box<dyn Fn(&adw::ApplicationWindow)>| {
        let a = gio::SimpleAction::new(name, None);
        let w = window.downgrade();
        a.connect_activate(move |_, _| {
            if let Some(w) = w.upgrade() {
                run(&w);
            }
        });
        window.add_action(&a);
    };
    // These actions also keep all views alive as long as the window.
    let (page, cards, s) = (builds.clone(), instances.clone(), state.clone());
    action(
        "refresh",
        Box::new(move |_| {
            page.refresh();
            cards.show();
            s.load_catalogs(true);
        }),
    );
    let s = state.clone();
    action("new-instance", Box::new(move |w| dialogs::new_instance(&s, None, w)));
    let (page, s, views, n) = (builds.clone(), state.clone(), stack.clone(), navigation.clone());
    action(
        "add",
        Box::new(move |w| match views.visible_child_name().as_deref() {
            Some("builds") => page.choose_existing(),
            Some("resources") => resources::add_dialog(&s, &n),
            _ => dialogs::new_instance(&s, None, w),
        }),
    );
    let views = stack.clone();
    action("show-builds", Box::new(move |_| views.set_visible_child_name("builds")));
    let (views, n, page) = (stack.clone(), navigation.clone(), resources.clone());
    action(
        "browse-resources",
        Box::new(move |_| {
            n.pop_to_tag("main");
            views.set_visible_child_name("resources");
            page.browse();
        }),
    );
    let bar = search_bar.clone();
    action("search", Box::new(move |_| bar.set_search_mode(!bar.is_search_mode())));
    let s = state.clone();
    action(
        "open-library",
        Box::new(move |w| {
            if s.library.root().is_dir() {
                open_folder(w, s.library.root());
            } else {
                s.say(tr("The library is created with the first download"));
            }
        }),
    );
    let s = state.clone();
    action("preferences", Box::new(move |w| dialogs::preferences(&s, w)));
    action("about", Box::new(about));

    downloading.set_action_name(Some("win.show-builds"));
    builds.connect_progress(move |share| {
        downloading.set_visible(share.is_some());
        if let Some(share) = share {
            percent.set_label(&format!("{:.0}%", share * 100.0));
            downloading.set_tooltip_text(Some(tr("Downloading Blender")));
        }
    });

    // The add and search buttons follow the view.
    let follow = move |stack: &adw::ViewStack| {
        let (tip, hint) = match stack.visible_child_name().as_deref() {
            Some("builds") => (tr("Add Existing Build…"), tr("Search builds")),
            Some("resources") => (tr("Add Resource…"), tr("Search resources")),
            _ => (tr("New Instance…"), tr("Search instances and files")),
        };
        add.set_tooltip_text(Some(tip));
        entry.set_placeholder_text(Some(hint));
    };
    follow(&stack);
    stack.connect_visible_child_notify(follow);

    let s = state.clone();
    window.connect_close_request(move |_| {
        s.reset_views(None);
        glib::Propagation::Proceed
    });
    let weak = Rc::downgrade(state);
    state.connect_changed(move || {
        if let Some(s) = weak.upgrade() {
            s.check_catalogs();
        }
    });
    window.present();
    if crate::welcome::wanted(state) {
        crate::welcome::show(state, &builds, &window);
    } else if !state.config.borrow().welcomed {
        state.set_config(|c| c.welcomed = true);
    }
    builds.refresh();
    state.load_catalogs(false);
    if state.config.borrow().watch_downloads {
        crate::downloads::watch(state, None);
    }
    state.apply_waiting();
}

fn about(window: &adw::ApplicationWindow) {
    adw::AboutDialog::builder()
        .application_name(tr("Blendhub"))
        .application_icon(APP_ID)
        .developer_name("nykouu")
        .version(env!("CARGO_PKG_VERSION"))
        .license_type(gtk::License::Gpl30)
        .comments(tr("Download, launch and manage Blender.\n\nNot affiliated with the Blender Foundation."))
        .build()
        .present(Some(window));
}
