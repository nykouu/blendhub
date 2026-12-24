use blendhub_core::{Color, Instance};
use gtk::gio::prelude::*;
use std::{cell::RefCell, collections::BTreeMap};

// Instance colors are the user's own marking, so they stay the same in light and dark style. Their
// rules are made from blendhub_core::Color.
const CSS: &str = "
.build-version { font-weight: 700; font-size: 118%; font-feature-settings: 'tnum'; }
.build-row { padding: 9px 12px; min-height: 40px; }


flowbox.cards > flowboxchild { padding: 0; }
.tile { border-radius: 6px; padding: 3px 8px; font-size: 82%; font-weight: 700; }
button.instance-top { border-radius: 0; padding: 12px 18px; min-height: 88px; font-weight: 700; }
button.instance-top:hover { background-image: image(alpha(white, 0.08)); }
.instance-number { font-size: 340%; font-weight: 800; letter-spacing: -0.03em; }
.instance-banner { border-radius: 12px; padding: 18px; min-height: 112px; font-weight: 700; }
.instance-banner .instance-number { font-size: 490%; }
button.color-button { min-width: 32px; min-height: 32px; padding: 0; }
button.color-button.custom-color:not(.has-color) {
  background-image: linear-gradient(135deg, #e01b24, #f6d32d, #33d17a, #3584e4, #9141ac);
  color: white;
}
flowbox.colors > flowboxchild { padding: 0; }
";

/// The rule that gives a color's class its look.
fn color_rule(color: Color) -> String {
    let text = if color.wants_dark_text() { "#000000de" } else { "white" };
    format!(".instance-{} {{ background: {}; color: {text}; }}\n", color.slug(), color.rgb())
}

/// The style class for an instance color. A custom color gets its rule the first time it is asked for.
pub fn color_class(color: Color) -> String {
    let class = format!("instance-{}", color.slug());
    if matches!(color, Color::Custom(_)) {
        add_rule(&class, || color_rule(color));
    }
    class
}

pub fn load() {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(&(CSS.to_owned() + &Color::ALL.map(color_rule).concat()));
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
}

thread_local! {
    /// The rules made at run time, for custom colors and banners, by class.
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
    add_rule(&class, || {
        let uri = gtk::gio::File::for_path(&file).uri().replace('\\', "\\\\").replace('"', "\\\"");
        let shade = "linear-gradient(alpha(black, 0.1), alpha(black, 0.55))";
        let layers = format!("{shade}, url(\"{uri}\")");
        format!(
            ".instance-banner.{class}, button.instance-top.{class} {{ background-image: {layers}; background-size: cover; background-position: center; background-repeat: no-repeat; background-origin: border-box; background-clip: border-box; }}\n\
                 button.instance-top.{class}:hover {{ background-image: image(alpha(white, 0.08)), {layers}; }}\n"
        )
    });
    Some(class)
}

/// Adds a rule made at run time, once for each class.
fn add_rule(class: &str, rule: impl FnOnce() -> String) {
    BANNERS.with_borrow_mut(|(provider, rules)| {
        if rules.contains_key(class) {
            return;
        }
        rules.insert(class.to_owned(), rule());
        let provider = provider.get_or_insert_with(|| {
            let p = gtk::CssProvider::new();
            if let Some(display) = gtk::gdk::Display::default() {
                gtk::style_context_add_provider_for_display(&display, &p, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
            }
            p
        });
        provider.load_from_string(&rules.values().cloned().collect::<String>());
    });
}
