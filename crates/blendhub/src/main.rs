mod builds;
mod changes;
mod connect;
mod desktop;
mod details;
mod dialogs;
mod downloads;
mod instances;
mod open_with;
mod resource;
mod resources;
mod secrets;
mod state;
mod style;
mod welcome;
mod widgets;
mod window;

use adw::prelude::*;
use blendhub_core::{tr, trf};
use gtk::{gio, glib};
use state::{Plan, State};
use std::{cell::OnceCell, path::Path, rc::Rc};

pub const APP_ID: &str = "io.github.nykouu.Blendhub";

/// Where translations are: beside the program when it is installed or unpacked, else the system's.
fn locale_folder() -> std::path::PathBuf {
    if let Some(dir) = std::env::var_os("BLENDHUB_LOCALEDIR") {
        return dir.into();
    }
    let exe = std::env::current_exe().ok().and_then(|e| e.canonicalize().ok());
    let near = exe.as_deref().and_then(Path::parent).map(|bin| [bin.join("../share/locale"), bin.join("../locale")]);
    near.into_iter().flatten().find(|d| d.is_dir()).unwrap_or_else(|| "/usr/share/locale".into())
}

fn main() -> glib::ExitCode {
    // SAFETY: nothing else runs yet, so no other thread reads the locale while it changes.
    unsafe { gettextrs::setlocale(gettextrs::LocaleCategory::LcAll, "") };
    let _ = gettextrs::bindtextdomain(blendhub_core::DOMAIN, locale_folder());
    let _ = gettextrs::bind_textdomain_codeset(blendhub_core::DOMAIN, "UTF-8");
    let _ = gettextrs::textdomain(blendhub_core::DOMAIN);
    glib::set_application_name("Blendhub");
    let app =
        adw::Application::builder().application_id(APP_ID).flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE).build();
    app.set_option_context_parameter_string(Some(tr("[FILE…]")));
    app.add_main_option(
        "launch",
        glib::Char::from(0),
        glib::OptionFlags::NONE,
        glib::OptionArg::String,
        tr("Open an instance without showing Blendhub"),
        Some("ID"),
    );
    app.add_main_option(
        "version",
        glib::Char::from(0),
        glib::OptionFlags::NONE,
        glib::OptionArg::None,
        tr("Show the version and quit"),
        None,
    );
    // Answered before anything else starts, so it works without a display.
    app.connect_handle_local_options(|_, options| {
        if options.contains("version") {
            println!("Blendhub {}", env!("CARGO_PKG_VERSION"));
            return std::ops::ControlFlow::Break(glib::ExitCode::SUCCESS);
        }
        std::ops::ControlFlow::Continue(())
    });
    let state: Rc<OnceCell<Rc<State>>> = Rc::default();
    let cell = state.clone();
    app.connect_startup(move |app| {
        style::load();
        desktop::load_icon();
        let state = cell.get_or_init(State::new);
        desktop::refresh_entries(&state.library.list_instances());
        for (action, keys) in [
            ("win.refresh", &["F5", "<Control>r"][..]),
            ("win.search", &["<Control>f"]),
            ("win.add", &["<Control>n"]),
            ("win.preferences", &["<Control>comma"]),
            ("window.close", &["<Control>w"]),
            ("app.quit", &["<Control>q"]),
        ] {
            app.set_accels_for_action(action, keys);
        }
        let quit = gio::ActionEntry::builder("quit").activate(|app: &adw::Application, _, _| app.quit()).build();
        app.add_action_entries([quit]);
    });
    app.connect_command_line(move |app, line| {
        let state = state.get().expect("startup comes first");
        if let Ok(Some(id)) = line.options_dict().lookup::<String>("launch") {
            if state.library.instance(&id).is_some_and(|i| state.build_of(&i).is_some()) {
                state.launch(&id, None);
                return glib::ExitCode::SUCCESS;
            }
            // The main window explains what is wrong.
            window::show(app, state);
            state.launch(&id, None);
            return glib::ExitCode::FAILURE;
        }
        let files: Vec<_> =
            line.arguments().iter().skip(1).filter_map(|a| line.create_file_for_arg(a).path()).collect();
        if files.is_empty() {
            window::show(app, state);
        }
        for file in files {
            open_file(app, state, &file);
        }
        glib::ExitCode::SUCCESS
    });
    app.run()
}

fn open_file(app: &adw::Application, state: &Rc<State>, file: &Path) {
    if !file.is_file() {
        window::show(app, state);
        return state.say(&trf("{0} does not exist", &[&(file.display())]));
    }
    match state.plan(file) {
        Plan::Open(id) => state.launch(&id, Some(file)),
        Plan::Ask => open_with::window(state, file, app),
        Plan::Impossible => {
            window::show(app, state);
            state.say(tr("Create an instance first, then open the file again"));
        }
    }
}
