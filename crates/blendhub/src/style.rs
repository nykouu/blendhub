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
