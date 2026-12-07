//! Instrumentation and summary statistics for real-map assembly runs.
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

use super::super::{AssetSource, MapRender, Packages, model::Model};
use crate::{Kv3Value, Resource, Result, SurfaceMaterial, decode_kv3};

/// Records how large the inputs held during assembly get, and where the time
/// goes.
pub(super) struct Measured<'a> {
    pub(super) packages: Packages<'a>,
    pub(super) models: usize,
    pub(super) model_bytes: usize,
    pub(super) largest_model_bytes: usize,
    pub(super) largest_resource_bytes: usize,
    pub(super) reading: Duration,
    pub(super) decoding: Duration,
}

impl Measured<'_> {
    fn timed_read(&mut self, name: &str) -> Result<Option<Vec<u8>>> {
        let started = Instant::now();
        let bytes = self.packages.compiled(name);
        self.reading += started.elapsed();
        bytes
    }
}

impl AssetSource for Measured<'_> {
    fn compiled(&mut self, name: &str) -> Result<Option<Vec<u8>>> {
        self.timed_read(name)
    }

    fn data(&mut self, name: &str) -> Result<Option<Kv3Value>> {
        let Some(bytes) = self.timed_read(name)? else {
            return Ok(None);
        };
        let started = Instant::now();
        let data = decode_kv3(Resource::parse(&bytes)?.required(*b"DATA")?.data);
        self.decoding += started.elapsed();
        data.map(Some)
    }

    fn model(&mut self, name: &str) -> Result<Option<Model>> {
        let Some(bytes) = self.timed_read(name)? else {
            return Ok(None);
        };
        self.largest_resource_bytes = self.largest_resource_bytes.max(bytes.len());
        let started = Instant::now();
        let model = Some(Model::parse(
            &bytes,
            super::super::model::Skinning::Ignored,
        )?);
        self.decoding += started.elapsed();
        if let Some(model) = &model {
            let bytes = model
                .meshes
                .iter()
                .flat_map(|mesh| &mesh.draws)
                .map(|draw| draw.positions.len() * 20 + draw.triangles.len() * 12)
                .sum::<usize>();
            self.models += 1;
            self.model_bytes += bytes;
            self.largest_model_bytes = self.largest_model_bytes.max(bytes);
        }
        Ok(model)
    }
}

/// Bytes of vertex and index data held by the assembled batches.
pub(super) fn output_bytes(render: &MapRender) -> usize {
    render
        .batches
        .iter()
        .map(|batch| batch.positions.len() * 24 + batch.triangles.len() * 12)
        .sum()
}

pub(super) fn mib(bytes: usize) -> f32 {
    bytes as f32 / 1_048_576.0
}

pub(super) fn summarize(render: &MapRender) {
    let vertices = render
        .batches
        .iter()
        .map(|b| b.positions.len())
        .sum::<usize>();
    let triangles = render
        .batches
        .iter()
        .map(|b| b.triangles.len())
        .sum::<usize>();
    let materials = render
        .batches
        .iter()
        .map(|batch| &batch.material)
        .collect::<BTreeSet<_>>();
    let where_material = |holds: fn(&SurfaceMaterial) -> bool| {
        render
            .batches
            .iter()
            .filter(|batch| holds(&batch.surface))
            .map(|batch| batch.triangles.len())
            .sum::<usize>()
    };
    println!(
        "material traits (triangles): tint mask {}, second UV set {}, csgo_effects {}; ordered overlay batches {}",
        where_material(|surface| surface.tint_mask.is_some()),
        where_material(|surface| surface.second_uv_set),
        where_material(|surface| surface.shader == "csgo_effects"),
        render
            .batches
            .iter()
            .filter(|b| b.overlay_order != 0)
            .count(),
    );
    println!(
        "{triangles} triangles, {vertices} vertices, {} batches ({} materials, {} overlay batches with {} triangles)",
        render.batches.len(),
        materials.len(),
        render.batches.iter().filter(|b| b.overlay).count(),
        render
            .batches
            .iter()
            .filter(|b| b.overlay)
            .map(|b| b.triangles.len())
            .sum::<usize>(),
    );
    println!(
        "output {:.1} MiB; largest batch {} vertices / {} triangles",
        mib(output_bytes(render)),
        render
            .batches
            .iter()
            .map(|b| b.positions.len())
            .max()
            .unwrap_or(0),
        render
            .batches
            .iter()
            .map(|b| b.triangles.len())
            .max()
            .unwrap_or(0),
    );
    let report = &render.report;
    println!(
        "nodes {}, placed draws {}, transformed {}, mirrored {}, without UV {}, hidden-layer {}, LOD fragments {}, degenerate {}, clutter instances {}",
        report.world_nodes,
        report.placed_draws,
        report.transformed_draws,
        report.mirrored_draws,
        report.draws_without_uv,
        report.hidden_layer_objects,
        report.lod_fragments,
        report.degenerate_placements,
        report.clutter_instances,
    );
    for (name, skip) in &report.skipped_materials {
        println!(
            "  skipped material {:?} {:8} triangles {name}",
            skip.reason, skip.triangles
        );
    }
    for (name, skip) in &report.skipped_models {
        println!(
            "  skipped model {:?}: {} placements, {name}",
            skip.reason, skip.placements
        );
    }
}
