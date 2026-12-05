//! The post processing of installed maps, as the bake reads it.
//!
//! `VIBE_CS2_INSTALL=<install root> VIBE_CS2_MAPS=de_mirage,de_nuke cargo test
//! --release -p vibe-cs-source-assets map_render::post::real_install --
//! --ignored --nocapture`
use std::path::PathBuf;

use super::*;
use crate::{
    Cs2AssetStore, VpkArchive,
    map_render::{MapRenderReport, Packages, entities},
};

/// The largest and the mean difference of a table from the identity, in
/// steps of 1/255.
fn from_identity(lut: &ColorLut) -> (u8, f32) {
    let size = lut.size as usize;
    let mut largest = 0;
    let mut sum = 0_u64;
    for (index, texel) in lut.texels.as_chunks::<4>().0.iter().enumerate() {
        let at = [index % size, index / size % size, index / size / size];
        for (&stored, at) in texel.iter().zip(at) {
            let identity = u8::try_from(at * 255 / (size - 1)).expect("a byte");
            let difference = stored.abs_diff(identity);
            largest = largest.max(difference);
            sum += u64::from(difference);
        }
    }
    #[allow(clippy::cast_precision_loss, reason = "a mean for printing")]
    let mean = sum as f32 / (lut.texels.len() / 4 * 3) as f32;
    (largest, mean)
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn reads_the_post_processing_of_installed_maps() {
    let root = PathBuf::from(std::env::var_os("VIBE_CS2_INSTALL").expect("VIBE_CS2_INSTALL"));
    let store = Cs2AssetStore::open(root).expect("installation");
    let maps = std::env::var("VIBE_CS2_MAPS").unwrap_or_else(|_| "de_mirage".to_owned());
    for map in maps.split(',') {
        let opened = store
            .map_scene_sources(map)
            .expect("sources")
            .packages
            .iter()
            .map(|path| VpkArchive::open(path).expect("package"))
            .collect::<Vec<_>>();
        let packages = opened.iter().collect::<Vec<_>>();
        let mut source = Packages(&packages);
        let world = source
            .data(&format!("maps/{map}/world.vwrld"))
            .expect("world")
            .expect("installed");
        let entities =
            entities::read(&mut source, &world, &mut MapRenderReport::default()).expect("entities");
        let mut fallbacks = BTreeMap::new();
        let post = post(&mut source, &entities, &mut fallbacks).expect("post processing");
        println!(
            "\n== {map}\n{:?}\n{:?}\n{:?}\n{:?}",
            post.tonemap, post.exposure, post.bloom, post.vignette
        );
        match &post.color_correction {
            Some(lut) => {
                let (largest, mean) = from_identity(lut);
                println!(
                    "colour correction {} a side, from identity by {largest} at most, {mean:.2} on average",
                    lut.size
                );
            }
            None => println!("no colour correction"),
        }
        println!("fallbacks: {fallbacks:?}");
    }
}
