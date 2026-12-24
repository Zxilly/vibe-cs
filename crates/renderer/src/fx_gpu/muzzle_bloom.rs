//! Isolated muzzle effects reuse colour-pass quads for sprites and build
//! the authored, differently tapered copies of each visible beam.

use std::{ops::Range, sync::Arc};

use glam::Vec3;
use vibe_cs_source_assets::TrailBloomLayer;

use super::{
    geometry::sprite_color,
    pipeline::FxSpriteVertex,
    render::sprite_quad_budget_left,
    sprite_sheet::{CardSample, GpuSpriteSheet, append_tapered_ribbon_quad, fit_sprite_quad},
    types::SheetId,
};

pub(super) struct Beam {
    pub tail: Vec3,
    pub head: Vec3,
    pub width: f32,
    pub alpha: f32,
    pub soft_depth: f32,
    pub card: CardSample,
    pub seq_seed: u32,
    pub frame: f32,
    pub layers: Arc<[TrailBloomLayer]>,
}

pub(super) struct Batch {
    pub sheet: SheetId,
    pub indices: Range<u32>,
    pub lighten: bool,
}

/// The steam sheet has its own frame durations and packing. Reuse the
/// visible quad, mapping the fire's crop through the full steam tile.
pub(super) fn place_steam(quad: &mut [FxSpriteVertex; 4], sample: &CardSample) {
    let [left, top, right, bottom] = sample.frame.uncropped;
    for vertex in quad {
        sample.set_next(vertex, 1);
        let [s, t] = vertex.card_uv;
        vertex.card_uv = [left + s * (right - left), top + t * (bottom - top)];
    }
}

/// Primary and alternate flashes can share a sheet but have different
/// bloom blends. Only merge consecutive quads from the same renderer.
pub(super) fn record(batches: &mut Vec<Batch>, sheet: SheetId, indices: Range<u32>, lighten: bool) {
    if indices.is_empty() {
        return;
    }
    if let Some(prev) = batches.last_mut()
        && prev.sheet == sheet
        && prev.lighten == lighten
        && prev.indices.end == indices.start
    {
        prev.indices.end = indices.end;
    } else {
        batches.push(Batch {
            sheet,
            indices,
            lighten,
        });
    }
}

/// Keep the extra geometry out of both the world and POV colour batches.
/// Preserve the authored order of mixed POV trails before the independent cards.
pub(super) fn append_beams(
    batches: &mut Vec<Batch>,
    beams: &[Beam],
    pov_overlay: bool,
    flame: &GpuSpriteSheet,
    eye: Vec3,
    verts: &mut Vec<FxSpriteVertex>,
    indices: &mut Vec<u32>,
) {
    // The narrow beam and flame in a mixed trail must be combined with
    // MAX before the wide additive beam. Independent MAX draws still go
    // after additive sprites, even when they share a camera with that trail.
    let mut ordered = Vec::new();
    for beam in beams {
        let target = if pov_overlay
            && beam
                .layers
                .windows(2)
                .any(|w| w[0].lighten && !w[1].lighten)
        {
            &mut ordered
        } else {
            &mut *batches
        };
        for layer in &*beam.layers {
            if !sprite_quad_budget_left(indices.len()) {
                break;
            }
            let flame_card;
            let (sheet, card) = if layer.flame {
                flame_card = flame.sample_card(beam.seq_seed, beam.frame, true);
                (SheetId::MuzzleFlame, &flame_card)
            } else {
                (SheetId::MuzzleBeam, &beam.card)
            };
            let [u0, v0, u1, v1] = card.frame.cropped;
            if u0 >= u1 {
                continue;
            }
            let start = indices.len() as u32;
            let tint = Vec3::from_array(layer.tint) / 255.;
            let color = |rgb| {
                let rgb = sprite_color((Vec3::from_array(rgb) * tint).round());
                rgb.extend(beam.alpha).to_array()
            };
            let first = verts.len();
            append_tapered_ribbon_quad(
                verts,
                indices,
                beam.tail,
                beam.head,
                eye,
                beam.width * layer.radius_scale,
                layer.taper,
                [u0, v1, u1, v0],
                [color(layer.tail_color), color(layer.head_color)],
                [beam.soft_depth, 0., 0., layer.overbright],
            );
            if let Some(quad) = verts[first..].first_chunk_mut() {
                fit_sprite_quad(quad, card, Some(layer.taper));
            }
            record(target, sheet, start..indices.len() as u32, layer.lighten);
        }
    }
    batches.sort_by_key(|b| b.lighten);
    if !ordered.is_empty() {
        ordered.append(batches);
        *batches = ordered;
    }
}

#[test]
fn same_sheet_flashes_preserve_independent_blends_and_skip_unlit_quads() {
    let mut batches = Vec::new();
    let sheet = SheetId::MuzzleFire;
    record(&mut batches, sheet, 0..6, true);
    record(&mut batches, sheet, 6..12, true);
    record(&mut batches, sheet, 12..18, false);
    record(&mut batches, sheet, 24..30, false);
    record(&mut batches, SheetId::MuzzleBeam, 30..36, false);
    record(&mut batches, SheetId::MuzzleBeam, 36..36, true);
    assert_eq!(batches.len(), 4);
    assert_eq!(batches[0].indices, 0..12);
    assert!(batches[0].lighten);
    assert!(!batches[1].lighten);
    assert_eq!(batches[1].indices, 12..18);
    assert_eq!(batches[2].indices, 24..30);
    assert_eq!(batches[3].sheet, SheetId::MuzzleBeam);
}
