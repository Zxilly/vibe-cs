use super::{
    WorldDecalSystem,
    types::{
        ClippedDecalEntry, DecalFrameUniforms, DecalRenderParams, DecalVertex, DrawRange,
        MAX_DECAL_INDICES, MAX_DECAL_VERTICES,
    },
};

impl WorldDecalSystem {
    /// Uploads modified triangle-clipped decal meshes grouped in CS2 blend order and updates
    /// per-frame uniforms.
    pub fn prepare(&mut self, queue: &wgpu::Queue, params: &DecalRenderParams) {
        let decal_time = self.decal_time_sec.unwrap_or(params.time_sec);
        let u = DecalFrameUniforms {
            view_proj: params.view_proj.to_cols_array_2d(),
            eye_pos: [
                params.eye_pos.x,
                params.eye_pos.y,
                params.eye_pos.z,
                params.pom_strength.clamp(0.0, 1.0),
            ],
            sun_dir: [
                params.sun_dir.x,
                params.sun_dir.y,
                params.sun_dir.z,
                decal_time,
            ],
            sun_color: [
                params.sun_color.x,
                params.sun_color.y,
                params.sun_color.z,
                if self.has_blood_normal { 1.0 } else { 0.0 },
            ],
            sky_color: [
                params.sky_color.x,
                params.sky_color.y,
                params.sky_color.z,
                0.0,
            ],
            ground_color: [
                params.ground_color.x,
                params.ground_color.y,
                params.ground_color.z,
                0.0,
            ],
            clip_plane: params.clip_plane,
            fog_grad: self.map_fog[0],
            fog_height: self.map_fog[1],
            fog_color: self.map_fog[2],
        };
        queue.write_buffer(&self.frame_buf, 0, bytemuck::bytes_of(&u));

        if !self.dirty {
            return;
        }
        self.dirty = false;
        self.cpu_vertices.clear();
        self.cpu_indices.clear();

        // Pack in exact CS2 render order:
        // 1) HE scorches (alpha)
        // 2) Molotov per-cell burns (2x modulate)
        // 3) Modulated concrete/wood bullets (multiply)
        // 4) Alpha-blended metal/glass bullets (alpha)
        // 5) Blood splatters (alpha)
        self.scorch_range = append_ring_entries(
            &mut self.cpu_vertices,
            &mut self.cpu_indices,
            self.scorch_ring.iter(),
        );
        self.burn_range = append_ring_entries(
            &mut self.cpu_vertices,
            &mut self.cpu_indices,
            self.burn_ring.iter(),
        );
        self.mod_bullet_range = append_ring_entries(
            &mut self.cpu_vertices,
            &mut self.cpu_indices,
            self.bullet_ring
                .iter()
                .filter(|e| is_modulated_bullet_slot(e.decal.slot)),
        );
        self.alpha_bullet_range = append_ring_entries(
            &mut self.cpu_vertices,
            &mut self.cpu_indices,
            self.bullet_ring.iter().filter(|e| {
                !is_modulated_bullet_slot(e.decal.slot) && !is_glass_bullet_slot(e.decal.slot)
            }),
        );
        self.translucent_bullet_range = append_ring_entries(
            &mut self.cpu_vertices,
            &mut self.cpu_indices,
            self.bullet_ring
                .iter()
                .filter(|e| is_glass_bullet_slot(e.decal.slot)),
        );
        self.blood_range = append_ring_entries(
            &mut self.cpu_vertices,
            &mut self.cpu_indices,
            self.blood_ring.iter(),
        );

        if !self.cpu_vertices.is_empty() && !self.cpu_indices.is_empty() {
            queue.write_buffer(
                &self.vertex_buf,
                0,
                bytemuck::cast_slice(&self.cpu_vertices),
            );
            queue.write_buffer(&self.index_buf, 0, bytemuck::cast_slice(&self.cpu_indices));
        }
    }

    /// Returns whether any opaque-surface world decals are queued for slot #22.
    #[must_use]
    pub fn has_opaque_decals(&self) -> bool {
        self.scorch_range.count
            + self.burn_range.count
            + self.mod_bullet_range.count
            + self.alpha_bullet_range.count
            + self.blood_range.count
            > 0
    }

    /// Returns whether any translucent-surface (glass) decals are queued for slot #32.
    #[must_use]
    pub fn has_translucent_decals(&self) -> bool {
        self.translucent_bullet_range.count > 0
    }

    /// Draws all active persistent world decals (opaque + translucent) in CS2 blend order.
    pub fn render<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        self.render_opaque(pass);
        self.render_translucent(pass);
    }

    /// CS2 #22: draws opaque-surface world decals after character forward in official blend order:
    /// `scorch -> burn -> modulated bullets -> metal bullets -> blood`.
    pub fn render_opaque<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        if !self.has_opaque_decals() {
            return;
        }
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_vertex_buffer(0, self.vertex_buf.slice(..));
        pass.set_index_buffer(self.index_buf.slice(..), wgpu::IndexFormat::Uint32);

        if self.scorch_range.count > 0 {
            pass.set_pipeline(&self.pipeline_alpha);
            pass.draw_indexed(
                self.scorch_range.start..(self.scorch_range.start + self.scorch_range.count),
                0,
                0..1,
            );
        }

        if self.burn_range.count > 0 {
            pass.set_pipeline(&self.pipeline_scorch_modulate2x);
            pass.draw_indexed(
                self.burn_range.start..(self.burn_range.start + self.burn_range.count),
                0,
                0..1,
            );
        }

        if self.mod_bullet_range.count > 0 {
            pass.set_pipeline(&self.pipeline_bullet_multiply);
            pass.draw_indexed(
                self.mod_bullet_range.start
                    ..(self.mod_bullet_range.start + self.mod_bullet_range.count),
                0,
                0..1,
            );
        }

        if self.alpha_bullet_range.count > 0 || self.blood_range.count > 0 {
            pass.set_pipeline(&self.pipeline_alpha);
            if self.alpha_bullet_range.count > 0 {
                pass.draw_indexed(
                    self.alpha_bullet_range.start
                        ..(self.alpha_bullet_range.start + self.alpha_bullet_range.count),
                    0,
                    0..1,
                );
            }
            if self.blood_range.count > 0 {
                pass.draw_indexed(
                    self.blood_range.start..(self.blood_range.start + self.blood_range.count),
                    0,
                    0..1,
                );
            }
        }
    }

    /// CS2 #32: draws decals projected onto translucent/glass surfaces (`csgo_projected_decals:b230d2f1`).
    pub fn render_translucent<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        if self.translucent_bullet_range.count == 0 {
            return;
        }
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_vertex_buffer(0, self.vertex_buf.slice(..));
        pass.set_index_buffer(self.index_buf.slice(..), wgpu::IndexFormat::Uint32);
        pass.set_pipeline(&self.pipeline_alpha);
        pass.draw_indexed(
            self.translucent_bullet_range.start
                ..(self.translucent_bullet_range.start + self.translucent_bullet_range.count),
            0,
            0..1,
        );
    }
}

fn is_modulated_bullet_slot(slot: f32) -> bool {
    let s = (slot + 0.5) as u32;
    s == 0 || s == 1
}

fn is_glass_bullet_slot(slot: f32) -> bool {
    let s = (slot + 0.5) as u32;
    s == 6
}

fn append_ring_entries<'a>(
    verts: &mut Vec<DecalVertex>,
    indices: &mut Vec<u32>,
    entries: impl Iterator<Item = &'a ClippedDecalEntry>,
) -> DrawRange {
    let start = indices.len() as u32;
    for entry in entries {
        if verts.len() + entry.vertices.len() > MAX_DECAL_VERTICES
            || indices.len() + entry.indices.len() > MAX_DECAL_INDICES
        {
            break;
        }
        let base = verts.len() as u32;
        verts.extend_from_slice(&entry.vertices);
        for &idx in &entry.indices {
            indices.push(base + idx);
        }
    }
    let count = indices.len() as u32 - start;
    DrawRange { start, count }
}
