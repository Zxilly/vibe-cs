//! Assets shared by every map. One kit and one utility sprite atlas are
//! cached per installation. Agents and weapons have one file per appearance.

use std::path::Path;

use sha2::{Digest, Sha256};
use vibe_cs_application::{InstalledAssetRequest, PlayerAssetRole, WeaponPaint};
use vibe_cs_domain::DomainError;
use vibe_cs_source_assets::{
    AGENT_REVISION, Cs2AssetStore, PLAYER_KIT_REVISION, SourceAssetError, UTILITY_SPRITES_REVISION,
    WEAPON_REVISION, build_agent_appearance, build_player_kit, build_utility_sprites,
    build_weapon_appearance, player_asset_packages, validate_agent, validate_player_kit,
    validate_utility_sprites, validate_weapon,
};

use super::{
    cache::{self, ArtifactKind, CacheEntry},
    map_source_asset_error,
};

/// Holds every player asset. A map's directory is named after its package, and
/// a map called this would only share the folder: its kinds are others.
const DIRECTORY: &str = "player-assets";

#[derive(Debug)]
pub(super) struct InstalledSource<'a> {
    store: &'a Cs2AssetStore,
    request: InstalledAssetRequest,
    pub entry: CacheEntry,
}

const fn kind(request: InstalledAssetRequest) -> &'static ArtifactKind {
    match request {
        InstalledAssetRequest::UtilitySprites => &cache::UTILITY_SPRITES,
        InstalledAssetRequest::Kit => &cache::PLAYER_KIT,
        InstalledAssetRequest::Agent { .. } | InstalledAssetRequest::Weapon { .. } => {
            &cache::PLAYER_MODEL
        }
    }
}

/// The key of what a request gives: its kind's revision, the request itself and
/// the packages the assets are read from.
fn key(store: &Cs2AssetStore, request: InstalledAssetRequest) -> Result<String, DomainError> {
    let mut hash = Sha256::new();
    hash.update(b"vibe-player-asset\0");
    match request {
        InstalledAssetRequest::UtilitySprites => {
            hash.update(b"utility-sprites\0");
            hash.update(UTILITY_SPRITES_REVISION.to_le_bytes());
            if let Some(core) = store
                .engine_package_path()
                .map_err(installation_asset_error)?
            {
                cache::hash_package(&mut hash, &core)?;
            }
        }
        InstalledAssetRequest::Kit => {
            hash.update(b"kit\0");
            hash.update(PLAYER_KIT_REVISION.to_le_bytes());
        }
        InstalledAssetRequest::Agent {
            character,
            appearance,
        } => {
            hash.update(b"agent\0");
            hash.update(AGENT_REVISION.to_le_bytes());
            hash.update(appearance.role.key());
            hash.update(character.to_le_bytes());
            if appearance.role == PlayerAssetRole::ThirdPerson
                && let Some(mask) = appearance.mesh_group_mask
            {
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
        InstalledAssetRequest::Weapon {
            item,
            paint,
            decorations,
        } => {
            hash.update(b"weapon\0");
            hash.update(WEAPON_REVISION.to_le_bytes());
            hash.update(decorations.role.key());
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

impl<'a> InstalledSource<'a> {
    pub(super) fn open(
        store: &'a Cs2AssetStore,
        root: &Path,
        request: InstalledAssetRequest,
    ) -> Result<Self, DomainError> {
        let subject = if request == InstalledAssetRequest::UtilitySprites {
            "utility-assets"
        } else {
            DIRECTORY
        };
        let entry = CacheEntry::open(root, subject, kind(request), key(store, request)?)?;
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
        build: impl FnOnce(InstalledAssetRequest) -> Result<Vec<u8>, DomainError>,
    ) -> Result<Vec<u8>, DomainError> {
        let request = self.request;
        if let Some(bytes) = self.entry.read(|bytes| validate(request, bytes))? {
            return Ok(bytes);
        }
        let bytes = build(request)?;
        if key(self.store, request)? != self.entry.key {
            return Err(DomainError::Conflict(
                "CS2 updated while an installation asset was being prepared; retry with the new packages"
                    .to_owned(),
            ));
        }
        self.entry.publish(&bytes)?;
        Ok(bytes)
    }
}

fn validate(request: InstalledAssetRequest, bytes: &[u8]) -> bool {
    match request {
        InstalledAssetRequest::UtilitySprites => validate_utility_sprites(bytes),
        InstalledAssetRequest::Kit => validate_player_kit(bytes),
        InstalledAssetRequest::Agent { .. } => validate_agent(bytes),
        InstalledAssetRequest::Weapon { .. } => validate_weapon(bytes),
    }
    .is_ok()
}

fn build(store: &Cs2AssetStore, request: InstalledAssetRequest) -> Result<Vec<u8>, DomainError> {
    let built = match request {
        InstalledAssetRequest::UtilitySprites => build_utility_sprites(store),
        InstalledAssetRequest::Kit => build_player_kit(store),
        InstalledAssetRequest::Agent {
            character,
            appearance,
        } => {
            let glove = appearance.glove.map(|glove| {
                let (kit, seed, wear) = glove.paint.map_or((0, 0, 0.0), |paint| {
                    (paint.kit.get(), paint.seed, paint.wear())
                });
                (glove.item, kit, seed, wear)
            });
            match appearance.role {
                PlayerAssetRole::ThirdPerson => {
                    build_agent_appearance(store, character, appearance.mesh_group_mask, glove)
                }
                PlayerAssetRole::FirstPerson => store.build_first_person_agent(character, glove),
            }
        }
        InstalledAssetRequest::Weapon {
            item,
            paint,
            decorations,
        } => {
            let build_weapon = match decorations.role {
                PlayerAssetRole::ThirdPerson => build_weapon_appearance,
                PlayerAssetRole::FirstPerson => Cs2AssetStore::build_first_person_weapon,
            };
            build_weapon(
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
            )
        }
    };
    let bytes = built.map_err(|error| {
        tracing::warn!(%error, ?request, "unable to build installation asset");
        installation_asset_error(error)
    })?;
    tracing::info!(?request, bytes = bytes.len(), "built installation asset");
    Ok(bytes)
}

/// Whatever stops the installed content from giving an asset, an item that is
/// no agent or weapon included, leaves the player without it: none of it is a
/// fault of this application.
fn installation_asset_error(error: SourceAssetError) -> DomainError {
    match error {
        SourceAssetError::Io { .. } => map_source_asset_error(error),
        error => DomainError::DependencyUnavailable(format!(
            "installation asset is unavailable: {error}"
        )),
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

    const KIT: &[u8] =
        include_bytes!("../../../source-assets/src/player_assets/fixtures/player_kit.vpkt");
    const SPRITES: &[u8] =
        include_bytes!("../../../source-assets/tests/fixtures/utility_sprites.vspr");
    const AGENT: &[u8] =
        include_bytes!("../../../source-assets/src/player_assets/fixtures/player_agent.vskm");
    const WEAPON: &[u8] =
        include_bytes!("../../../source-assets/src/player_assets/fixtures/player_weapon.vskm");
    const PACKAGE: &str = "game/csgo/pak01_dir.vpk";

    fn agent(character: u16) -> InstalledAssetRequest {
        InstalledAssetRequest::Agent {
            character,
            appearance: AgentAppearance::default(),
        }
    }

    fn weapon(item: u16, paint: Option<(u32, u32, f32)>) -> InstalledAssetRequest {
        InstalledAssetRequest::Weapon {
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
    fn built(request: InstalledAssetRequest) -> Result<Vec<u8>, DomainError> {
        Ok(match request {
            InstalledAssetRequest::Kit => KIT,
            InstalledAssetRequest::UtilitySprites => SPRITES,
            InstalledAssetRequest::Agent { .. } => AGENT,
            InstalledAssetRequest::Weapon { .. } => WEAPON,
        }
        .to_vec())
    }

    fn not_rebuilt(_: InstalledAssetRequest) -> Result<Vec<u8>, DomainError> {
        panic!("a cache hit must not build")
    }

    #[test]
    fn caches_each_asset_apart_and_rebuilds_a_damaged_or_mismatched_one() {
        let (root, store) = fixture();
        let cache = root.path().join("cache");
        let requests = [
            InstalledAssetRequest::Kit,
            agent(5036),
            agent(5037),
            weapon(7, None),
            weapon(7, Some((44, 661, 0.15))),
            InstalledAssetRequest::UtilitySprites,
        ];
        let sources =
            requests.map(|request| InstalledSource::open(&store, &cache, request).unwrap());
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
        assert_eq!(sources[5].entry.path.extension().unwrap(), "vspr");
        assert_eq!(
            cache_contents(&cache, false).unwrap(),
            MapGeometryCacheSummary {
                files: 6,
                bytes: (KIT.len() + 2 * AGENT.len() + 2 * WEAPON.len() + SPRITES.len()) as u64,
            }
        );

        let mut damaged = AGENT.to_vec();
        *damaged.last_mut().unwrap() ^= 1;
        fs::write(&sources[1].entry.path, &damaged).unwrap();
        assert_eq!(sources[1].load_with(built).unwrap(), AGENT);
        // An agent is not a weapon: the one has no attachment, the other has.
        fs::write(&sources[3].entry.path, AGENT).unwrap();
        assert_eq!(sources[3].load_with(built).unwrap(), WEAPON);
        fs::write(&sources[5].entry.path, KIT).unwrap();
        assert_eq!(sources[5].load_with(built).unwrap(), SPRITES);
        let mut obsolete_sprites = SPRITES.to_vec();
        obsolete_sprites[4..8].copy_from_slice(&5_u32.to_le_bytes());
        fs::write(&sources[5].entry.path, obsolete_sprites).unwrap();
        assert_eq!(sources[5].load_with(built).unwrap(), SPRITES);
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
            key(InstalledAssetRequest::UtilitySprites),
            key(InstalledAssetRequest::Kit),
            key(agent(5036)),
            key(agent(5037)),
            key(weapon(5036, None)),
            key(weapon(7, None)),
            key(weapon(7, Some((44, 661, 0.15)))),
            key(weapon(7, Some((44, 662, 0.15)))),
            key(weapon(7, Some((44, 661, 0.16)))),
            key(weapon(7, Some((45, 661, 0.15)))),
            key(InstalledAssetRequest::Agent {
                character: 5037,
                appearance: AgentAppearance {
                    role: PlayerAssetRole::FirstPerson,
                    ..AgentAppearance::default()
                },
            }),
            key(InstalledAssetRequest::Weapon {
                item: 7,
                paint: None,
                decorations: WeaponDecorations {
                    role: PlayerAssetRole::FirstPerson,
                    ..WeaponDecorations::default()
                },
            }),
        ];
        let distinct = keys.iter().collect::<std::collections::BTreeSet<_>>();
        assert_eq!(distinct.len(), keys.len());
        // Wear counts in hundredths.
        assert_eq!(
            key(weapon(7, Some((44, 661, 0.151)))),
            key(weapon(7, Some((44, 661, 0.149))))
        );

        let kit = InstalledSource::open(&store, &cache, InstalledAssetRequest::Kit).unwrap();
        kit.load_with(built).unwrap();
        fs::File::options()
            .write(true)
            .open(root.path().join(PACKAGE))
            .unwrap()
            .set_modified(SystemTime::now() + Duration::from_secs(5))
            .unwrap();
        let updated = InstalledSource::open(&store, &cache, InstalledAssetRequest::Kit).unwrap();
        assert_ne!(updated.entry.key, kit.entry.key);
        assert!(kit.entry.path.exists(), "kept until replaced");
        updated.load_with(built).unwrap();
        assert!(!kit.entry.path.exists(), "a new kit retires the old one");
    }

    #[test]
    fn only_utility_sprites_follow_the_selected_engine_package() {
        let (root, store) = fixture();
        let utility = InstalledAssetRequest::UtilitySprites;
        let without_core = key(&store, utility).unwrap();
        let kit = key(&store, InstalledAssetRequest::Kit).unwrap();
        let core = root.path().join("game/core/pak01_dir.vpk");
        fs::create_dir_all(core.parent().unwrap()).unwrap();
        fs::write(&core, b"version one").unwrap();
        let first = key(&store, utility).unwrap();
        assert_ne!(first, without_core);
        fs::write(&core, b"updated engine package").unwrap();
        assert_ne!(first, key(&store, utility).unwrap());
        assert_eq!(kit, key(&store, InstalledAssetRequest::Kit).unwrap());
        fs::remove_file(core).unwrap();
        assert_eq!(key(&store, utility).unwrap(), without_core);
    }

    #[test]
    fn does_not_publish_an_asset_whose_package_changed_while_building() {
        let (root, store) = fixture();
        let source =
            InstalledSource::open(&store, &root.path().join("cache"), agent(5037)).unwrap();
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
            InstalledSource::open(&store, &cache, InstalledAssetRequest::Kit),
            Err(DomainError::DependencyUnavailable(_))
        ));
        // Present but unreadable: the build itself fails.
        fs::write(root.path().join(PACKAGE), b"package").unwrap();
        let source = InstalledSource::open(&store, &cache, agent(5037)).unwrap();
        assert!(matches!(
            source.load(),
            Err(DomainError::DependencyUnavailable(_))
        ));
        assert!(!source.entry.path.exists());
        assert!(matches!(
            installation_asset_error(SourceAssetError::EntryNotFound("x".to_owned())),
            DomainError::DependencyUnavailable(_)
        ));
    }
}
