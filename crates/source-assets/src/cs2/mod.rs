mod loose;
mod radar;
#[cfg(test)]
mod tests;

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use crate::{
    ActorPackage, ActorReader, Result, SourceAssetError, VpkArchive, VpkLimits,
    cosmetics::ItemSchema, map_render,
};

use loose::{find_content_root, normalize_map_name};
use radar::{
    MAX_RADAR_OVERVIEW_BYTES, checked_radar_aggregate_size, enforce_radar_aggregate_size,
    radar_candidates,
};
pub use radar::{
    RadarDisplayResource, RadarOverview, RadarOverviewLocation, RadarResource,
    RadarResourceDescriptor, RadarResourceKind, RadarResourceOrigin, select_display_resource,
};

/// Where a map's scene is read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapSceneSources {
    pub map_name: String,
    /// Search order: each resource comes from the first package that holds it.
    pub packages: Vec<PathBuf>,
    /// The package of the world that is the map's 3D skybox, searched before
    /// `packages` for the skies.
    pub sky: Option<SkyPackage>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkyPackage {
    Loose(PathBuf),
    /// Stored as the entry `entry` of `packages[package]`.
    Nested {
        package: usize,
        entry: String,
    },
}

impl MapSceneSources {
    /// Every file the scene is read from. Whoever caches a scene fingerprints
    /// all of them.
    pub fn files(&self) -> impl Iterator<Item = &Path> {
        let loose = match &self.sky {
            Some(SkyPackage::Loose(path)) => Some(path),
            _ => None,
        };
        self.packages.iter().chain(loose).map(PathBuf::as_path)
    }
}

#[derive(Debug)]
pub struct Cs2AssetStore {
    installation_root: PathBuf,
    pub(super) content_root: PathBuf,
    /// Never read through: a store lives as long as the app, and the files it
    /// held would stop the game from updating. Reads go through a copy from
    /// [`Self::package`].
    package: Option<VpkArchive>,
    reader: Option<ActorReader>,
    pub(crate) schema: OnceLock<Arc<ItemSchema>>,
    pub(super) limits: VpkLimits,
}

impl Cs2AssetStore {
    /// Load individual actor models in a worker with no filesystem access.
    /// The reader receives normalized, lower-case package paths and returns
    /// complete resource bytes or [`SourceAssetError::EntryNotFound`]. Keep
    /// one store per source so that item definitions can be reused safely.
    #[cfg(any(target_arch = "wasm32", test))]
    pub fn from_reader(read: fn(&str) -> Result<Vec<u8>>) -> Self {
        Self {
            installation_root: PathBuf::new(),
            content_root: PathBuf::new(),
            package: None,
            reader: Some(read),
            schema: OnceLock::new(),
            limits: VpkLimits::default(),
        }
    }

    pub fn open(installation_root: impl AsRef<Path>) -> Result<Self> {
        Self::open_with_limits(installation_root, VpkLimits::default())
    }

    pub fn open_with_limits(
        installation_root: impl AsRef<Path>,
        limits: VpkLimits,
    ) -> Result<Self> {
        let requested_root = installation_root.as_ref().to_path_buf();
        let installation_root = fs::canonicalize(&requested_root)
            .map_err(|error| SourceAssetError::io(&requested_root, error))?;
        let content_root = find_content_root(&installation_root)
            .ok_or(SourceAssetError::Cs2ContentNotFound(requested_root))?;
        let package_path = content_root.join("pak01_dir.vpk");
        let package = match fs::metadata(&package_path) {
            Ok(metadata) if metadata.is_file() => {
                Some(VpkArchive::open_with_limits(&package_path, limits)?)
            }
            Ok(_) => {
                return Err(SourceAssetError::io(
                    &package_path,
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "pak01_dir.vpk is not a regular file",
                    ),
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(SourceAssetError::io(&package_path, error)),
        };
        Ok(Self {
            installation_root,
            content_root,
            package,
            reader: None,
            schema: OnceLock::new(),
            limits,
        })
    }

    pub fn installation_root(&self) -> &Path {
        &self.installation_root
    }

    pub fn content_root(&self) -> &Path {
        &self.content_root
    }

    /// Locate a standalone map package inside the active installation.
    pub fn map_package_path(&self, map_name: &str) -> Result<PathBuf> {
        let map_name = normalize_map_name(map_name)?;
        let path = self
            .content_root
            .join("maps")
            .join(format!("{map_name}.vpk"));
        let canonical =
            fs::canonicalize(&path).map_err(|error| SourceAssetError::io(&path, error))?;
        if !canonical.starts_with(&self.content_root) {
            return Err(SourceAssetError::ResourceOutsideContent(canonical));
        }
        Ok(canonical)
    }

    /// The shared game package, for one piece of work: it holds the files it
    /// reads until it is dropped.
    pub fn package(&self) -> Option<VpkArchive> {
        self.package.clone()
    }

    pub(crate) fn actor_package(&self) -> Result<ActorPackage> {
        if let Some(read) = self.reader {
            return Ok(ActorPackage::Reader(read));
        }
        self.package()
            .map(ActorPackage::Archive)
            .ok_or_else(|| SourceAssetError::EntryNotFound("pak01_dir.vpk".to_owned()))
    }

    /// Reads an arbitrary normalized virtual entry from the active actor source
    /// (local VPK or browser worker reader).
    pub fn read_actor_entry(&self, path: &str) -> Result<Vec<u8>> {
        self.actor_package()?.read(path)
    }

    /// The optional core package, inside the installation the user opened.
    pub fn engine_package_path(&self) -> Result<Option<PathBuf>> {
        let Some(game) = self.game_root() else {
            return Ok(None);
        };
        self.existing_package(&game.join("core").join("pak01_dir.vpk"))
    }

    /// Opening just csgo puts its sibling content outside the selected root.
    fn game_root(&self) -> Option<&Path> {
        self.content_root
            .parent()
            .filter(|parent| parent.starts_with(&self.installation_root))
    }

    fn existing_package(&self, candidate: &Path) -> Result<Option<PathBuf>> {
        match fs::canonicalize(candidate) {
            Ok(path) if path.starts_with(&self.installation_root) => Ok(Some(path)),
            Ok(path) => Err(SourceAssetError::ResourceOutsideContent(path)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(SourceAssetError::io(candidate, error)),
        }
    }

    /// What a map's scene is read from. The map's own package must exist; the
    /// others are listed when they do. Opens the map package, whose entities
    /// name the 3D skybox.
    pub fn map_scene_sources(&self, map_name: &str) -> Result<MapSceneSources> {
        let map_name = normalize_map_name(map_name)?;
        let packages = self.map_scene_package_paths(&map_name)?;
        let sky = self.sky_package(&packages, &map_name)?;
        Ok(MapSceneSources {
            map_name,
            packages,
            sky,
        })
    }

    /// The search order follows the search paths of the game's `gameinfo.gi`:
    /// the map, the official addon of the same name (some maps keep their
    /// materials there), then the shared game and engine packages.
    fn map_scene_package_paths(&self, map_name: &str) -> Result<Vec<PathBuf>> {
        let mut paths = vec![self.map_package_path(map_name)?];
        if let Some(game) = self.game_root() {
            let addon = game
                .join("csgo_community_addons")
                .join(map_name)
                .join(format!("{map_name}_dir.vpk"));
            paths.extend(self.existing_package(&addon)?);
        }
        paths.extend(self.existing_package(&self.content_root.join("pak01_dir.vpk"))?);
        paths.extend(self.engine_package_path()?);
        Ok(paths)
    }

    /// The 3D skybox is a map of its own: a loose package below the content
    /// folder for the shipped maps, an entry of the addon package for
    /// community ones. `None` when the map refers to none or it is not there.
    fn sky_package(&self, packages: &[PathBuf], map_name: &str) -> Result<Option<SkyPackage>> {
        let Some(map_package) = packages.first() else {
            return Ok(None);
        };
        let map_package = VpkArchive::open_with_limits(map_package, self.limits)?;
        let Some(sky) = map_render::sky_map_name(&[&map_package], map_name)? else {
            return Ok(None);
        };
        self.locate_sky(packages, &sky)
    }

    /// The package of the world filed as `sky`.
    fn locate_sky(&self, packages: &[PathBuf], sky: &str) -> Result<Option<SkyPackage>> {
        let entry = format!("maps/{sky}.vpk");
        let loose = entry
            .split('/')
            .fold(self.content_root.clone(), |path, component| {
                path.join(component)
            });
        match fs::canonicalize(&loose) {
            Ok(path) => {
                self.ensure_inside_content(&path)?;
                return Ok(Some(SkyPackage::Loose(path)));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(SourceAssetError::io(&loose, error)),
        }
        for (package, path) in packages.iter().enumerate() {
            if VpkArchive::open_with_limits(path, self.limits)?
                .entry(&entry)?
                .is_some()
            {
                return Ok(Some(SkyPackage::Nested { package, entry }));
            }
        }
        Ok(None)
    }

    pub fn locate_radar_overview(&self, map_name: &str) -> Result<RadarOverviewLocation> {
        let map_name = normalize_map_name(map_name)?;
        let mut resources = Vec::new();
        for (kind, virtual_path) in radar_candidates(&map_name) {
            if let Some(descriptor) = self.locate_loose(kind, &virtual_path)? {
                resources.push(descriptor);
                continue;
            }
            if let Some(package) = &self.package
                && let Some(entry) = package.entry(&virtual_path)?
            {
                resources.push(RadarResourceDescriptor {
                    kind,
                    virtual_path: entry.path().to_owned(),
                    size: entry.total_size(),
                    crc32: Some(entry.crc32()),
                    origin: RadarResourceOrigin::VpkEntry {
                        directory_path: package.directory_path().to_path_buf(),
                        virtual_path: entry.path().to_owned(),
                    },
                });
            }
        }
        if resources.is_empty() {
            return Err(SourceAssetError::RadarOverviewNotFound(map_name));
        }
        Ok(RadarOverviewLocation {
            map_name,
            resources,
        })
    }

    pub fn extract_radar_overview(&self, map_name: &str) -> Result<RadarOverview> {
        let location = self.locate_radar_overview(map_name)?;
        enforce_radar_aggregate_size(&location.resources, MAX_RADAR_OVERVIEW_BYTES)?;
        let package = self.package();
        let mut resources = Vec::with_capacity(location.resources.len());
        let mut extracted_bytes = 0_u64;
        for descriptor in location.resources {
            let bytes = match &descriptor.origin {
                RadarResourceOrigin::LooseFile { path } => {
                    self.read_loose_file(path, extracted_bytes, MAX_RADAR_OVERVIEW_BYTES)?
                }
                RadarResourceOrigin::VpkEntry { virtual_path, .. } => package
                    .as_ref()
                    .ok_or_else(|| SourceAssetError::EntryNotFound(virtual_path.clone()))?
                    .read(virtual_path)?,
            };
            extracted_bytes = checked_radar_aggregate_size(
                extracted_bytes,
                u64::try_from(bytes.len()).unwrap_or(u64::MAX),
                MAX_RADAR_OVERVIEW_BYTES,
            )?;
            resources.push(RadarResource { descriptor, bytes });
        }
        Ok(RadarOverview {
            map_name: location.map_name,
            resources,
        })
    }
}
