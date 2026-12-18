use super::{NativeSceneEngine, targets::create_offscreen_targets};

impl NativeSceneEngine {
    pub(super) fn sync_viewport_resources(
        &mut self,
        viewport_id: &str,
        render_w: u32,
        render_h: u32,
        output_w: u32,
        output_h: u32,
        samples: u32,
    ) {
        let map_gen = self.map_generation;
        let lut_ref = self.map.as_ref().and_then(|m| m.color_correction.as_ref());
        let sky_cube_ref = self.map.as_ref().map(|m| &m.sky_cube_view);
        let raw_probes_ref = self.map.as_ref().and_then(|m| m.raw_actor_probes.as_ref());
        let probes_gen = if self.map.is_some() { map_gen } else { 0 };
        let sprites_ref = self.utility_sprites.as_deref();
        let sprites_gen = self.utility_sprites_gen;

        let session = self.sessions.get_mut(viewport_id).expect("session exists");
        session.ensure_vfx_resources(
            &self.gpu,
            samples,
            sprites_ref,
            sprites_gen,
            raw_probes_ref,
            probes_gen,
        );
        if session.lut_generation != map_gen {
            session.post.upload_lut(&self.gpu, lut_ref);
            session.lut_generation = map_gen;
        }
        if session.viewmodel_map_gen != map_gen {
            session.viewmodel.set_sky_cube(
                &self.gpu.device,
                &self.pipelines.actor_pbr,
                sky_cube_ref,
            );
            session.viewmodel_map_gen = map_gen;
        }

        let needs_alloc = session.targets.as_ref().is_none_or(|t| {
            t.render_width != render_w
                || t.render_height != render_h
                || t.output_width != output_w
                || t.output_height != output_h
                || t.sample_count != samples
        });
        if needs_alloc {
            session.targets = Some(create_offscreen_targets(
                &self.gpu,
                &self.pipelines,
                self.output_format,
                render_w,
                render_h,
                output_w,
                output_h,
                samples,
            ));
            self.gpu.persist_pipeline_cache();
        }
    }
}
