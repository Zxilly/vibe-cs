//! Opt-in forensic dump of de_inferno lighting / height-blend material inputs
//! (`VIBE_INFERNO_FORENSICS=1`). CPU-only: reads the native map scene, no GPU needed.

use vibe_cs_source_assets::{Cs2AssetStore, NativeBlend, load_native_map_scene};

use super::inferno_bench::find_local_cs2_root;

#[test]
fn dump_inferno_lighting_and_height_blend_forensics() {
    if std::env::var_os("VIBE_INFERNO_FORENSICS").is_none() {
        return;
    }
    let Some(cs2_root) = find_local_cs2_root() else {
        eprintln!("[FORENSICS] skipped (no local CS2 install found)");
        return;
    };
    let store = Cs2AssetStore::open(&cs2_root).expect("open CS2 store");
    let sources = store
        .map_scene_sources("de_inferno")
        .expect("inferno sources");
    let scene = load_native_map_scene(&sources).expect("load de_inferno");
    let l = &scene.lighting;
    eprintln!(
        "[FORENSICS] exposure={} params={:?}",
        l.exposure, l.exposure_params
    );
    eprintln!("[FORENSICS] tonemap={:?}", l.tonemap);
    eprintln!(
        "[FORENSICS] sun_dir={:?} sun_color={:?} lut={}",
        l.sun_direction,
        l.sun_color,
        l.color_correction.is_some()
    );
    eprintln!(
        "[FORENSICS] backdrop={:?}",
        scene
            .backdrop
            .as_ref()
            .map(|b| format!("{b:?}").chars().take(160).collect::<String>())
    );
    eprintln!(
        "[FORENSICS] baked_local_lights={}",
        l.baked_local_lights.len()
    );
    for (i, ll) in l.baked_local_lights.iter().enumerate() {
        eprintln!(
            "[FORENSICS] light#{i} kind={:?} pos={:?} color={:?} lumens={:?} range={} shadow={:?} fade={:?} prio={:?}",
            ll.kind,
            ll.position,
            ll.color,
            ll.lumens,
            ll.range,
            ll.baked_shadow_index,
            ll.distance_fade,
            ll.priority
        );
    }

    let mut n_height = 0usize;
    let mut n_layers = 0usize;
    let mut n_correct = 0usize;
    let mut n_bias_saturating = 0usize;
    let mut used = vec![false; scene.materials.len()];
    for b in &scene.batches {
        if let Some(u) = used.get_mut(b.material) {
            *u = true;
        }
    }
    for (i, m) in scene.materials.iter().enumerate() {
        let Some(NativeBlend::Height {
            new_blending,
            color_tint,
            model_tint_amount,
            layers,
        }) = &m.blend
        else {
            continue;
        };
        if !used[i] {
            continue;
        }
        n_height += 1;
        for (li, layer) in layers.iter().enumerate() {
            n_layers += 1;
            n_correct += usize::from(layer.correct.is_some());
            // Old WGSL: clamp((h-0.5)*x + 0.5 + y) saturates to 1 for y >= 0.5 regardless of h.
            n_bias_saturating += usize::from(layer.tint_mask[1] >= 0.5);
            if n_height <= 12 {
                eprintln!(
                    "[FORENSICS] mat#{i} {} new={} tint={:?} mta={} L{li} tint_mask={:?} correct={:?} tinted={:?} vcm={} model_tint={} under={} overlay={} replace={}",
                    m.shader,
                    new_blending,
                    color_tint,
                    model_tint_amount,
                    layer.tint_mask,
                    layer.correct,
                    layer.tinted,
                    layer.vertex_color_mode,
                    layer.model_tint,
                    layer.underlying,
                    layer.color_overlay,
                    layer.color_replace
                );
            }
        }
    }
    eprintln!(
        "[FORENSICS] height materials={n_height} layers={n_layers} with_correct={n_correct} tint_mask_y>=0.5={n_bias_saturating}"
    );

    // tex_ao1 slot sharing: layer-1 AO vs blend_color_overlay vs self-illum mask on in-use materials.
    let (mut ao1_overlay, mut ao1_self_illum, mut overlay_self_illum) = (0usize, 0usize, 0usize);
    for (i, m) in scene.materials.iter().enumerate() {
        if !used[i] {
            continue;
        }
        let (ao1, ov, si) = (
            m.ao1.is_some(),
            m.blend_color_overlay.is_some(),
            m.self_illum.is_some(),
        );
        ao1_overlay += usize::from(ao1 && ov);
        ao1_self_illum += usize::from(ao1 && si);
        overlay_self_illum += usize::from(ov && si);
    }
    eprintln!(
        "[FORENSICS] tex_ao1 collisions: ao1+overlay={ao1_overlay} ao1+self_illum={ao1_self_illum} overlay+self_illum={overlay_self_illum}"
    );
}
