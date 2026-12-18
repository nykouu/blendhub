//! Tokens for repositories. They go into the system keyring. Without one, into a file only the user can
//! read, which is what many programs do in that case.

use crate::APP_ID;
use blendhub_core::{tr, trf};
use gtk::{gio, glib};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::PathBuf,
    time::Duration,
};

/// Where a token was put.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Keyring,
    File,
}

fn file() -> PathBuf {
    glib::user_data_dir().join("blendhub/tokens.json")
}

fn read_file() -> BTreeMap<String, String> {
    serde_json::from_str(&fs::read_to_string(file()).unwrap_or_default()).unwrap_or_default()
}

fn write_file(tokens: &BTreeMap<String, String>) -> std::io::Result<()> {
    let path = file();
    fs::create_dir_all(path.parent().unwrap())?;
    let part = path.with_extension("tmp");
    let _ = fs::remove_file(&part);
    let mut out = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&part)?;
    out.write_all(serde_json::to_string(tokens).unwrap_or_default().as_bytes())?;
    out.sync_all()?;
    fs::set_permissions(&part, fs::Permissions::from_mode(0o600))?;
    fs::rename(part, path)
}

/// Runs a keyring task. Gives up when no keyring answers in time.
fn with_keyring<T>(task: impl AsyncFnOnce(&oo7::Keyring) -> oo7::Result<T>) -> Option<T> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().ok()?;
    runtime.block_on(async {
        let work = async {
            let keyring = oo7::Keyring::new().await?;
            keyring.unlock().await?;
            task(&keyring).await
        };
        match tokio::time::timeout(Duration::from_secs(20), work).await {
            Ok(Ok(v)) => Some(v),
            Ok(Err(e)) => {
                glib::g_message!("blendhub", "keyring: {e}");
                None
            }
            Err(_) => None,
        }
    })
}

fn attributes(module: &str) -> Vec<(&'static str, String)> {
    vec![("application", APP_ID.to_owned()), ("repository", module.to_owned())]
}

fn borrowed<'a>(a: &'a [(&'static str, String)]) -> Vec<(&'static str, &'a str)> {
    a.iter().map(|(k, v)| (*k, v.as_str())).collect()
}

pub async fn load(module: &str) -> Option<String> {
    let module = module.to_owned();
    let found = gio::spawn_blocking(move || {
        let a = attributes(&module);
        let item = with_keyring(async |k| {
            let items = k.search_items(&borrowed(&a)).await?;
            match items.first() {
                Some(item) => Ok(Some(String::from_utf8_lossy(&item.secret().await?).into_owned())),
                None => Ok(None),
            }
        });
        item.flatten().or_else(|| read_file().remove(&module))
    });
    found.await.ok().flatten().filter(|t| !t.is_empty())
}

pub async fn store(module: &str, name: &str, token: &str) -> Result<Place, String> {
    let (module, token) = (module.to_owned(), token.to_owned());
    let label = trf("Blendhub: {0} token", &[&name]);
    let stored = gio::spawn_blocking(move || {
        let a = attributes(&module);
        let saved = with_keyring(async |k| k.create_item(&label, &borrowed(&a), token.as_bytes(), true).await);
        let mut tokens = read_file();
        if saved.is_some() {
            // An older copy in the file is no longer needed.
            if tokens.remove(&module).is_some() {
                let _ = write_file(&tokens);
            }
            return Ok(Place::Keyring);
        }
        tokens.insert(module, token);
        write_file(&tokens).map(|()| Place::File).map_err(|e| e.to_string())
    });
    stored.await.unwrap_or_else(|_| Err(tr("Something went wrong").into()))
}

pub async fn forget(module: &str) {
    let module = module.to_owned();
    let _ = gio::spawn_blocking(move || {
        let a = attributes(&module);
        with_keyring(async |k| k.delete(&borrowed(&a)).await);
        let mut tokens = read_file();
        if tokens.remove(&module).is_some() {
            let _ = write_file(&tokens);
        }
    })
    .await;
}
