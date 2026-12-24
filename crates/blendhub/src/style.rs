use blendhub_core::Instance;
use gtk::gio::prelude::*;
use std::{cell::RefCell, collections::BTreeMap};

// Instance colors are dark enough for white text. They are the user's own marking, so they stay the
// same in light and dark style.
const CSS: &str = "
.build-version { font-weight: 700; font-size: 118%; font-feature-settings: 'tnum'; }
.build-row { padding: 9px 12px; min-height: 40px; }

.instance-blue { background: #1c71d8; color: white; }
.instance-purple { background: #813d9c; color: white; }
.instance-orange { background: #c64600; color: white; }
.instance-red { background: #c01c28; color: white; }
.instance-brown { background: #865e3c; color: white; }
.instance-gray { background: #5e5c64; color: white; }

flowbox.cards > flowboxchild { padding: 0; }
.tile { border-radius: 6px; padding: 3px 8px; font-size: 82%; font-weight: 700; }
button.instance-top { border-radius: 0; padding: 12px 18px; min-height: 88px; font-weight: 700; }
button.instance-top:hover { background-image: image(alpha(white, 0.08)); }
.instance-number { font-size: 340%; font-weight: 800; letter-spacing: -0.03em; }
.instance-banner { border-radius: 12px; padding: 18px; min-height: 112px; font-weight: 700; }
.instance-banner .instance-number { font-size: 490%; }
button.color-button { min-width: 32px; min-height: 32px; padding: 0; }
";

pub fn load() {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(CSS);
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
}

thread_local! {
    /// The rules for the banners shown so far, by class.
    static BANNERS: RefCell<(Option<gtk::CssProvider>, BTreeMap<String, String>)> = const { RefCell::new((None, BTreeMap::new())) };
}

/// The class that puts the instance's banner picture behind its version, if it has one. The
/// picture is darkened towards the bottom, where the version is, so that white text stays
/// readable; the instance's color shows if the picture cannot be read.
pub fn banner_class(i: &Instance) -> Option<String> {
    use std::hash::{Hash, Hasher};
    let file = i.banner_file()?;
    let mut hash = std::hash::DefaultHasher::new();
    file.hash(&mut hash);
    let class = format!("banner-{:016x}", hash.finish());
    BANNERS.with_borrow_mut(|(provider, rules)| {
        if rules.contains_key(&class) {
            return;
        }
        let uri = gtk::gio::File::for_path(&file).uri().replace('\\', "\\\\").replace('"', "\\\"");
        let shade = "linear-gradient(alpha(black, 0.1), alpha(black, 0.55))";
        let layers = format!("{shade}, url(\"{uri}\")");
        rules.insert(
            class.clone(),
            format!(
                ".instance-banner.{class}, button.instance-top.{class} {{ background-image: {layers}; background-size: cover; background-position: center; background-repeat: no-repeat; background-origin: border-box; background-clip: border-box; }}\n\
                 button.instance-top.{class}:hover {{ background-image: image(alpha(white, 0.08)), {layers}; }}\n"
            ),
        );
        let provider = provider.get_or_insert_with(|| {
            let p = gtk::CssProvider::new();
            if let Some(display) = gtk::gdk::Display::default() {
                gtk::style_context_add_provider_for_display(&display, &p, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
            }
            p
        });
        provider.load_from_string(&rules.values().cloned().collect::<String>());
    });
    Some(class)
}
