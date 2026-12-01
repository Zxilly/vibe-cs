//! The players of the 3D preview: the kit, the agents and the weapons, each
//! built from the game package on its first request and cached as one file in
//! `<cache root>/player-assets/`. The kit is one `.vpkt` that each new one
//! replaces; every agent and weapon is a `.vskm` of its own, kept until the
//! cache is cleared.

use std::path::Path;

use sha2::{Digest, Sha256};
use vibe_cs_application::{PlayerAssetRequest, WeaponPaint};
use vibe_cs_domain::DomainError;
use vibe_cs_source_assets::{
    AGENT_REVISION, Cs2AssetStore, PLAYER_KIT_REVISION, SourceAssetError, WEAPON_REVISION,
    build_agent_appearance, build_player_kit, build_weapon_appearance, player_asset_packages,
    validate_agent, validate_player_kit, validate_weapon,
};

use super::{
    cache::{self, ArtifactKind, CacheEntry},
    map_source_asset_error,
};

/// Holds every player asset. A map's directory is named after its package, and
/// a map called this would only share the folder: its kinds are others.
const DIRECTORY: &str = "player-assets";

#[derive(Debug)]
pub(super) struct PlayerSource<'a> {
    store: &'a Cs2AssetStore,
    request: PlayerAssetRequest,
    pub entry: CacheEntry,
}

const fn kind(request: PlayerAssetRequest) -> &'static ArtifactKind {
    match request {
        PlayerAssetRequest::Kit => &cache::PLAYER_KIT,
        PlayerAssetRequest::Agent { .. } | PlayerAssetRequest::Weapon { .. } => {
            &cache::PLAYER_MODEL
        }
    }
}

/// The key of what a request gives: its kind's revision, the request itself and
/// the packages the assets are read from.
fn key(store: &Cs2AssetStore, request: PlayerAssetRequest) -> Result<String, DomainError> {
    let mut hash = Sha256::new();
    hash.update(b"vibe-player-asset\0");
    match request {
        PlayerAssetRequest::Kit => {
            hash.update(b"kit\0");
            hash.update(PLAYER_KIT_REVISION.to_le_bytes());
        }
        PlayerAssetRequest::Agent {
            character,
            appearance,
        } => {
            hash.update(b"agent\0");
            hash.update(AGENT_REVISION.to_le_bytes());
            hash.update(character.to_le_bytes());
            if let Some(mask) = appearance.mesh_group_mask {
                hash.update(b"mask\0");
                hash.update(mask.to_le_bytes());
            }
            if let Some(glove) = appearance.glove {
                hash.update(b"glove\0");
                hash.update(glove.item.to_le_bytes());
                if let Some(paint) = glove.paint {
                    hash.update(paint.kit.get().to_le_bytes());
                    hash.update(paint.seed.to_le_bytes());
                    hash.update([paint.wear_hundredths()]);
                }
            }
        }
        PlayerAssetRequest::Weapon {
            item,
            paint,
            decorations,
        } => {
            hash.update(b"weapon\0");
            hash.update(WEAPON_REVISION.to_le_bytes());
            hash.update(item.to_le_bytes());
            if let Some(paint) = paint {
                hash.update(paint.kit.get().to_le_bytes());
                hash.update(paint.seed.to_le_bytes());
                hash.update([paint.wear_hundredths()]);
            }
            for sticker in decorations.stickers {
                hash.update([u8::from(sticker.is_some())]);
                if let Some(values) = sticker {
                    for value in values {
                        hash.update(value.to_le_bytes());
                    }
                }
            }
            for value in decorations.charm.unwrap_or_default() {
                hash.update(value.to_le_bytes());
            }
            hash.update([
                u8::from(decorations.stattrak),
                u8::from(decorations.name_tag),
            ]);
        }
    }
    for package in player_asset_packages(store) {
        cache::hash_package(&mut hash, &package)?;
    }
    Ok(hex::encode(hash.finalize()))
}

impl<'a> PlayerSource<'a> {
    pub(super) fn open(
        store: &'a Cs2AssetStore,
        root: &Path,
        request: PlayerAssetRequest,
    ) -> Result<Self, DomainError> {
        let entry = CacheEntry::open(root, DIRECTORY, kind(request), key(store, request)?)?;
        Ok(Self {
            store,
            request,
            entry,
        })
    }

    /// The cached asset, or a newly built one: a kit takes seconds.
    pub(super) fn load(&self) -> Result<Vec<u8>, DomainError> {
        let store = self.store;
        self.load_with(|request| build(store, request))
    }

    fn load_with(
        &self,
        build: impl FnOnce(PlayerAssetRequest) -> Result<Vec<u8>, DomainError>,
    ) -> Result<Vec<u8>, DomainError> {
        let request = self.request;
        if let Some(bytes) = self.entry.read(|bytes| validate(request, bytes))? {
            return Ok(bytes);
        }
        let bytes = build(request)?;
        if key(self.store, request)? != self.entry.key {
            return Err(DomainError::Conflict(
                "CS2 updated while a player asset was being prepared; retry with the new packages"
                    .to_owned(),
            ));
        }
        self.entry.publish(&bytes)?;
        Ok(bytes)
    }
}

fn validate(request: PlayerAssetRequest, bytes: &[u8]) -> bool {
    match request {
        PlayerAssetRequest::Kit => validate_player_kit(bytes),
        PlayerAssetRequest::Agent { .. } => validate_agent(bytes),
        PlayerAssetRequest::Weapon { .. } => validate_weapon(bytes),
    }
    .is_ok()
}

fn build(store: &Cs2AssetStore, request: PlayerAssetRequest) -> Result<Vec<u8>, DomainError> {
    let built = match request {
        PlayerAssetRequest::Kit => build_player_kit(store),
        PlayerAssetRequest::Agent {
            character,
            appearance,
        } => {
            let glove = appearance.glove.map(|glove| {
                let (kit, seed, wear) = glove.paint.map_or((0, 0, 0.0), |paint| {
                    (paint.kit.get(), paint.seed, paint.wear())
                });
                (glove.item, kit, seed, wear)
            });
            build_agent_appearance(store, character, appearance.mesh_group_mask, glove)
        }
        PlayerAssetRequest::Weapon {
            item,
            paint,
            decorations,
        } => build_weapon_appearance(
            store,
            item,
            paint.map(|paint: WeaponPaint| (paint.kit.get(), paint.seed, paint.wear())),
            decorations.stickers,
            decorations.stattrak,
            decorations.name_tag,
            decorations.charm.map(|[id, x, y, z]| {
                let offset = [x, y, z].map(f32::from_bits);
                (
                    id,
                    ([x, y, z] != [0; 3]
                        && offset.iter().all(|value| (-128.0..=128.0).contains(value)))
                    .then_some(offset),
                )
            }),
        ),
    };
    let bytes = built.map_err(|error| {
        tracing::warn!(%error, ?request, "unable to build player asset");
        player_asset_error(error)
    })?;
    tracing::info!(?request, bytes = bytes.len(), "built player asset");
    Ok(bytes)
}

/// Whatever stops the installed content from giving an asset, an item that is
/// no agent or weapon included, leaves the player without it: none of it is a
/// fault of this application.
fn player_asset_error(error: SourceAssetError) -> DomainError {
    match error {
        SourceAssetError::Io { .. } => map_source_asset_error(error),
        error => {
            DomainError::DependencyUnavailable(format!("player asset is unavailable: {error}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        num::NonZeroU32,
        time::{Duration, SystemTime},
    };

    use vibe_cs_application::{AgentAppearance, MapGeometryCacheSummary, WeaponDecorations};

    use super::{super::cache::cache_contents, *};

    const KIT: &[u8] = include_bytes!("../../../source-assets/tests/fixtures/player_kit.vpkt");
    const AGENT: &[u8] = include_bytes!("../../../source-assets/tests/fixtures/player_agent.vskm");
    const WEAPON: &[u8] =
        include_bytes!("../../../source-assets/tests/fixtures/player_weapon.vskm");
    const PACKAGE: &str = "game/csgo/pak01_dir.vpk";

    fn agent(character: u16) -> PlayerAssetRequest {
        PlayerAssetRequest::Agent {
            character,
            appearance: AgentAppearance::default(),
        }
    }

    fn weapon(item: u16, paint: Option<(u32, u32, f32)>) -> PlayerAssetRequest {
        PlayerAssetRequest::Weapon {
            item,
            decorations: WeaponDecorations::default(),
            paint: paint.map(|(kit, seed, wear)| {
                WeaponPaint::new(NonZeroU32::new(kit).unwrap(), seed, wear).unwrap()
            }),
        }
    }

    /// An installation whose game package is only a placeholder: the fake
    /// builder never reads it, the key only fingerprints it.
    fn fixture() -> (tempfile::TempDir, Cs2AssetStore) {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("game/csgo/resource/overviews")).unwrap();
        let store = Cs2AssetStore::open(root.path()).unwrap();
        fs::write(root.path().join(PACKAGE), b"package").unwrap();
        (root, store)
    }

    // Stands in for the builders, whose signatures can fail.
    #[allow(clippy::unnecessary_wraps)]
    fn built(request: PlayerAssetRequest) -> Result<Vec<u8>, DomainError> {
        Ok(match request {
            PlayerAssetRequest::Kit => KIT,
            PlayerAssetRequest::Agent { .. } => AGENT,
            PlayerAssetRequest::Weapon { .. } => WEAPON,
        }
        .to_vec())
    }

    fn not_rebuilt(_: PlayerAssetRequest) -> Result<Vec<u8>, DomainError> {
        panic!("a cache hit must not build")
    }

    #[test]
    fn caches_each_asset_apart_and_rebuilds_a_damaged_or_mismatched_one() {
        let (root, store) = fixture();
        let cache = root.path().join("cache");
        let requests = [
            PlayerAssetRequest::Kit,
            agent(5036),
            agent(5037),
            weapon(7, None),
            weapon(7, Some((44, 661, 0.15))),
        ];
        let sources = requests.map(|request| PlayerSource::open(&store, &cache, request).unwrap());
        for source in &sources {
            assert_eq!(
                source.load_with(built).unwrap(),
                built(source.request).unwrap()
            );
        }
        // Publishing one model retires no other.
        for source in &sources {
            assert!(source.entry.path.exists(), "{:?}", source.request);
            assert_eq!(
                source.load_with(not_rebuilt).unwrap(),
                built(source.request).unwrap()
            );
        }
        assert_eq!(sources[0].entry.path.extension().unwrap(), "vpkt");
        assert_eq!(sources[1].entry.path.extension().unwrap(), "vskm");
        assert_eq!(
            cache_contents(&cache, false).unwrap(),
            MapGeometryCacheSummary {
                files: 5,
                bytes: (KIT.len() + 2 * AGENT.len() + 2 * WEAPON.len()) as u64,
            }
        );

        let mut damaged = AGENT.to_vec();
        *damaged.last_mut().unwrap() ^= 1;
        fs::write(&sources[1].entry.path, &damaged).unwrap();
        assert_eq!(sources[1].load_with(built).unwrap(), AGENT);
        // An agent is not a weapon: the one has no attachment, the other has.
        fs::write(&sources[3].entry.path, AGENT).unwrap();
        assert_eq!(sources[3].load_with(built).unwrap(), WEAPON);
        fs::File::options()
            .write(true)
            .open(&sources[0].entry.path)
            .unwrap()
            .set_len(cache::PLAYER_KIT.max_bytes + 1)
            .unwrap();
        assert_eq!(sources[0].load_with(built).unwrap(), KIT);

        cache_contents(&cache, true).unwrap();
        assert!(sources.iter().all(|source| !source.entry.path.exists()));
    }

    #[test]
    fn the_key_covers_the_request_the_revision_and_the_package() {
        let (root, store) = fixture();
        let cache = root.path().join("cache");
        let key = |request| key(&store, request).unwrap();
        let keys = [
            key(PlayerAssetRequest::Kit),
            key(agent(5036)),
            key(agent(5037)),
            key(weapon(5036, None)),
            key(weapon(7, None)),
            key(weapon(7, Some((44, 661, 0.15)))),
            key(weapon(7, Some((44, 662, 0.15)))),
            key(weapon(7, Some((44, 661, 0.16)))),
            key(weapon(7, Some((45, 661, 0.15)))),
        ];
        let distinct = keys.iter().collect::<std::collections::BTreeSet<_>>();
        assert_eq!(distinct.len(), keys.len());
        // Wear counts in hundredths.
        assert_eq!(
            key(weapon(7, Some((44, 661, 0.151)))),
            key(weapon(7, Some((44, 661, 0.149))))
        );

        let kit = PlayerSource::open(&store, &cache, PlayerAssetRequest::Kit).unwrap();
        kit.load_with(built).unwrap();
        fs::File::options()
            .write(true)
            .open(root.path().join(PACKAGE))
            .unwrap()
            .set_modified(SystemTime::now() + Duration::from_secs(5))
            .unwrap();
        let updated = PlayerSource::open(&store, &cache, PlayerAssetRequest::Kit).unwrap();
        assert_ne!(updated.entry.key, kit.entry.key);
        assert!(kit.entry.path.exists(), "kept until replaced");
        updated.load_with(built).unwrap();
        assert!(!kit.entry.path.exists(), "a new kit retires the old one");
    }

    #[test]
    fn does_not_publish_an_asset_whose_package_changed_while_building() {
        let (root, store) = fixture();
        let source = PlayerSource::open(&store, &root.path().join("cache"), agent(5037)).unwrap();
        let result = source.load_with(|request| {
            fs::write(root.path().join(PACKAGE), b"updated package").unwrap();
            built(request)
        });
        assert!(matches!(result, Err(DomainError::Conflict(_))));
        assert!(!source.entry.path.exists());
    }

    #[test]
    fn an_installation_without_the_package_has_no_players() {
        let (root, store) = fixture();
        let cache = root.path().join("cache");
        fs::remove_file(root.path().join(PACKAGE)).unwrap();
        assert!(matches!(
            PlayerSource::open(&store, &cache, PlayerAssetRequest::Kit),
            Err(DomainError::DependencyUnavailable(_))
        ));
        // Present but unreadable: the build itself fails.
        fs::write(root.path().join(PACKAGE), b"package").unwrap();
        let source = PlayerSource::open(&store, &cache, agent(5037)).unwrap();
        assert!(matches!(
            source.load(),
            Err(DomainError::DependencyUnavailable(_))
        ));
        assert!(!source.entry.path.exists());
        assert!(matches!(
            player_asset_error(SourceAssetError::EntryNotFound("x".to_owned())),
            DomainError::DependencyUnavailable(_)
        ));
    }
}
