//! Puts the library, blender.org's lists and all instances together.

use crate::{Change, InstalledBuild, Instance, Key, Library, Listing, Package, Resource, Version, compare_versions};
use std::collections::{BTreeMap, BTreeSet};

/// The lists of repositories: one for each repository and Blender version in use.
pub type Catalogs = BTreeMap<(String, Option<Version>), Vec<Listing>>;

/// A resource in one instance.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub instance: Instance,
    pub blender: Version,
    /// The version there now. Empty while it waits to be installed.
    pub version: Option<String>,
    /// The newest version that works there, when it is newer.
    pub update: Option<String>,
    pub waiting: Option<Change>,
}

impl Place {
    pub fn is_pinned(&self, key: &Key) -> bool {
        self.instance.pinned.contains(key)
    }

    /// The version to update to, unless it is pinned or waiting already.
    pub fn wanted(&self, key: &Key) -> Option<&str> {
        self.update.as_deref().filter(|_| !self.is_pinned(key) && self.waiting.is_none())
    }
}

/// A resource in the library, in an instance or on blender.org.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub key: Key,
    /// Describes the newest known version.
    pub package: Package,
    pub resource: Option<Resource>,
    pub listing: Option<Listing>,
    pub places: Vec<Place>,
}

impl Entry {
    /// A newer version that has to be downloaded by hand, such as one from a shop.
    pub fn waiting(&self) -> Option<&str> {
        self.resource.as_ref()?.waiting_version()
    }

    pub fn has_update(&self) -> bool {
        self.places.iter().any(|p| p.wanted(&self.key).is_some())
    }

    /// The versions in use, oldest first, or the newest known one.
    pub fn versions(&self) -> Vec<&str> {
        let mut v: Vec<&str> = self.places.iter().filter_map(|p| p.version.as_deref()).collect();
        v.sort_by(|a, b| compare_versions(a, b));
        v.dedup();
        if v.is_empty() { vec![&self.package.version] } else { v }
    }

    /// All updates that are not held back.
    pub fn updates(&self) -> Vec<(String, Change)> {
        let wanted = |p: &Place| {
            let version = p.wanted(&self.key)?.to_owned();
            Some((p.instance.id.clone(), Change::Install { key: self.key.clone(), version }))
        };
        self.places.iter().filter_map(wanted).collect()
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Overview {
    /// In the library or in an instance, by name.
    pub entries: Vec<Entry>,
    /// Instances whose Blender is there.
    pub instances: Vec<(Instance, InstalledBuild)>,
}

impl Overview {
    pub fn entry(&self, key: &Key) -> Option<&Entry> {
        self.entries.iter().find(|e| e.key == *key)
    }
}

/// The newest extensions of a repository for any Blender in use, by name.
pub fn browse<'a>(catalogs: &'a Catalogs, repo: &str) -> Vec<&'a Listing> {
    let mut found: BTreeMap<&str, &Listing> = BTreeMap::new();
    for l in catalogs.iter().filter(|((r, _), _)| r == repo).flat_map(|(_, list)| list) {
        found
            .entry(&l.package.id)
            .and_modify(|old| {
                if compare_versions(&l.package.version, &old.package.version).is_gt() {
                    *old = l;
                }
            })
            .or_insert(l);
    }
    let mut list: Vec<_> = found.into_values().collect();
    list.sort_by_cached_key(|l| (l.package.name.to_lowercase(), l.package.id.clone()));
    list
}

/// Looks an extension up in the lists, with exactly this version if one is given.
pub fn listing<'a>(catalogs: &'a Catalogs, key: &Key, version: Option<&str>) -> Option<&'a Listing> {
    let all = catalogs.iter().filter(|((r, _), _)| r == key.repo()).flat_map(|(_, list)| list);
    let all = all.filter(|l| l.package.id == key.id());
    all.filter(|l| version.is_none_or(|v| l.package.version == v))
        .max_by(|a, b| compare_versions(&a.package.version, &b.package.version))
}

/// The newest version that works with `blender`.
pub fn best<'a>(
    key: &Key,
    resource: Option<&'a Resource>,
    catalogs: &'a Catalogs,
    blender: Version,
) -> Option<&'a Package> {
    let listed = catalogs.get(&(key.repo().to_owned(), Some(blender))).into_iter().flatten();
    let listed = listed.filter(|l| l.package.id == key.id() && l.blocked.is_none()).map(|l| &l.package);
    let stored = resource.into_iter().flat_map(|r| &r.versions).map(|s| &s.package);
    listed.chain(stored).filter(|p| p.unfit(blender).is_none()).max_by(|a, b| compare_versions(&a.version, &b.version))
}

impl Library {
    pub fn overview(&self, catalogs: &Catalogs) -> Overview {
        let builds: Vec<_> = self.list().into_iter().filter(|b| !b.is_missing()).collect();
        let instances: Vec<(Instance, InstalledBuild)> = self
            .list_instances()
            .into_iter()
            .filter_map(|i| {
                let b = builds.iter().find(|b| b.id == i.build)?.clone();
                Some((i, b))
            })
            .collect();
        let mut entries: BTreeMap<Key, Entry> = BTreeMap::new();
        let mut resources: BTreeMap<Key, Resource> = self.resources().into_iter().map(|r| (r.key.clone(), r)).collect();
        for (i, b) in &instances {
            let installed = self.installed(i, b.version);
            let coming = i.waiting.iter().map(Change::key).filter(|k| !installed.iter().any(|x| x.key == **k));
            let keys: Vec<Key> = installed.iter().map(|x| &x.key).chain(coming).cloned().collect();
            for key in keys {
                let here = installed.iter().find(|x| x.key == key).map(|x| &x.package);
                let resource = entries.get(&key).and_then(|e| e.resource.as_ref()).or(resources.get(&key));
                let known = best(&key, resource, catalogs, b.version);
                let newer = |p: &&Package| here.is_some_and(|h| compare_versions(&p.version, &h.version).is_gt());
                let place = Place {
                    instance: i.clone(),
                    blender: b.version,
                    version: here.map(|h| h.version.clone()),
                    update: known.filter(newer).map(|p| p.version.clone()),
                    waiting: i.waiting.iter().find(|w| *w.key() == key).cloned(),
                };
                if !entries.contains_key(&key) {
                    let resource = resources.remove(&key);
                    let Some(package) = here.or(resource.as_ref().map(|r| &r.versions[0].package)).cloned() else {
                        continue;
                    };
                    let e = Entry { key: key.clone(), package, resource, listing: None, places: Vec::new() };
                    entries.insert(key.clone(), e);
                }
                let e = entries.get_mut(&key).unwrap();
                if let Some(h) = here.filter(|h| compare_versions(&h.version, &e.package.version).is_gt()) {
                    e.package = h.clone();
                }
                e.places.push(place);
            }
        }
        for (key, r) in resources {
            let package = r.versions[0].package.clone();
            entries.insert(key.clone(), Entry { key, package, resource: Some(r), listing: None, places: Vec::new() });
        }
        for e in entries.values_mut() {
            let stored = e.resource.as_ref().map(|r| r.versions[0].package.clone());
            e.listing = listing(catalogs, &e.key, None).cloned();
            for p in stored.into_iter().chain(e.listing.as_ref().map(|l| l.package.clone())) {
                if compare_versions(&p.version, &e.package.version).is_ge() {
                    e.package = p;
                }
            }
        }
        let mut entries: Vec<Entry> = entries.into_values().collect();
        entries.sort_by_cached_key(|e| (e.package.name.to_lowercase(), e.key.clone()));
        Overview { entries, instances }
    }

    /// The Blender versions that need their own list from blender.org.
    pub fn catalog_versions(&self) -> BTreeSet<Option<Version>> {
        let builds: Vec<_> = self.list().into_iter().filter(|b| !b.is_missing()).collect();
        let supported = |v: &Version| *v >= Version::new(4, 2, 0);
        let used: BTreeSet<_> = self
            .list_instances()
            .iter()
            .filter_map(|i| builds.iter().find(|b| b.id == i.build).map(|b| b.version))
            .filter(supported)
            .map(Some)
            .collect();
        if used.is_empty() {
            // Nothing to update, but something to browse.
            return [builds.iter().map(|b| b.version).find(supported)].into();
        }
        used
    }
}
