//! Everything Blendhub knows about Blender builds, instances and resources, without any interface code.

mod blend;
mod build;
mod catalog;
mod change;
mod config;
mod error;
mod fetch;
mod forks;
mod github;
mod host;
mod i18n;
mod install;
mod instance;
mod library;
mod overview;
mod package;
mod repository;
mod resources;
mod sources;

pub use blend::saved_with;
pub use build::{Channel, Checksum, Fork, RemoteBuild, Version};
pub use catalog::{Listing, host};
pub use change::{Change, Outcome};
pub use config::Config;
pub use error::{Error, Result};
pub use fetch::Cancel;
pub use github::{Asset, Found, GitHub, Release};
pub use host::{for_host, has_program, in_flatpak};
pub use i18n::{DOMAIN, tr, trf, trn};
pub use install::{Progress, install};
pub use instance::{
    BANNER_LIMIT, Color, Fit, Graphics, Instance, Options, Rgb, Settings, Start, normal_settings_for, rank,
    running_instances,
};
pub use library::{InstalledBuild, Library, is_running};
pub use overview::{Catalogs, Entry, Overview, Place, best, browse, listing};
pub use package::{Kind, Package, compare_versions, read_folder, read_package};
pub use repository::{BlenderRepository, Repository};
pub use resources::{Installed, Key, Links, Resource, Stored};
pub use sources::Sources;
