use std::{collections::BTreeMap, sync::Mutex};

use vibe_cs_source_assets::{NativeAmbient, NativeSpriteSequence};

use super::super::ambient_particle_styles::VpcfLayer;
use super::{
    GpuContext, SpritecardPipelines, parse_particle_playback,
    simulation::{Simulation, TrailInstance},
};

pub(in crate::map_lighting_gpu) struct Trails {
    state: Mutex<State>,
    passes: [bool; 2],
    pub(in crate::map_lighting_gpu) emitter_count: usize,
}

struct State {
    simulations: Vec<Simulation>,
    batches: Vec<Batch>,
}

struct Batch {
    renderers: Vec<(usize, VpcfLayer)>,
    sequences: Vec<NativeSpriteSequence>,
    bloom: bool,
    binding: wgpu::BindGroup,
    vertices: wgpu::Buffer,
    instances: Vec<TrailInstance>,
}

impl Trails {
    pub(in crate::map_lighting_gpu) fn upload(
        gpu: &GpuContext,
        pipelines: &SpritecardPipelines,
        ambient: &NativeAmbient,
        frame: &wgpu::Buffer,
    ) -> Self {
        let mut simulations = Vec::new();
        let mut groups = BTreeMap::<(String, bool), Vec<_>>::new();
        let mut emitter_count = 0;
        for emitter in ambient.emitters.iter().filter(|e| e.start_active) {
            let playback = parse_particle_playback(emitter);
            let mut current = None;
            let mut active = false;
            for (index, layer) in playback.layers.iter().enumerate() {
                if !layer.secondary {
                    current = None;
                }
                let (Some(trail), Some(path)) = (&layer.trail, &layer.texture) else {
                    continue;
                };
                if !ambient.spritecards.contains_key(path) {
                    continue;
                }
                // A secondary renderer (Train sparks) reads the same particles, including
                // their random initializers and previous positions, in a different pass.
                let id = if let Some(id) = current {
                    id
                } else {
                    let Some(sim) = Simulation::new(emitter, &playback, index) else {
                        continue;
                    };
                    let id = simulations.len();
                    simulations.push(sim);
                    current = Some(id);
                    id
                };
                active = true;
                groups
                    .entry((path.clone(), trail.effects_bloom))
                    .or_default()
                    .push((id, layer.clone()));
            }
            if active && playback.layers.iter().all(|layer| layer.trail.is_some()) {
                emitter_count += 1;
            }
        }
        let mut bindings = BTreeMap::new();
        let mut batches = Vec::new();
        let mut passes = [false; 2];
        for ((path, bloom), renderers) in groups {
            let Some(binding) = bindings
                .entry(path.clone())
                .or_insert_with(|| pipelines.binding(gpu, frame, ambient, &path))
            else {
                continue;
            };
            let capacity: usize = renderers
                .iter()
                .map(|(id, _)| simulations[*id].capacity)
                .sum();
            let vertices = gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ambient-trail-instances"),
                size: (capacity * size_of::<TrailInstance>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            passes[usize::from(bloom)] = true;
            batches.push(Batch {
                renderers,
                sequences: ambient.spritecards[&path].sequences.clone(),
                bloom,
                binding: binding.clone(),
                vertices,
                instances: Vec::with_capacity(capacity),
            });
        }
        Self {
            state: Mutex::new(State {
                simulations,
                batches,
            }),
            passes,
            emitter_count,
        }
    }

    pub(in crate::map_lighting_gpu) fn has_pass(&self, bloom: bool) -> bool {
        self.passes[usize::from(bloom)]
    }

    pub(in crate::map_lighting_gpu) fn is_empty(&self) -> bool {
        !self.passes.contains(&true)
    }

    pub(in crate::map_lighting_gpu) fn particle_count(&self) -> u32 {
        self.state
            .lock()
            .unwrap()
            .simulations
            .iter()
            .map(Simulation::live_count)
            .sum()
    }

    pub(in crate::map_lighting_gpu) fn update(&self, queue: &wgpu::Queue, time: f32) {
        let mut state = self.state.lock().unwrap();
        let State {
            simulations,
            batches,
        } = &mut *state;
        for sim in simulations.iter_mut() {
            sim.advance(time);
        }
        for batch in batches {
            batch.instances.clear();
            for (id, layer) in &batch.renderers {
                simulations[*id].pack(layer, &batch.sequences, &mut batch.instances);
            }
            if !batch.instances.is_empty() {
                queue.write_buffer(&batch.vertices, 0, bytemuck::cast_slice(&batch.instances));
            }
        }
    }

    pub(super) fn draw(&self, pass: &mut wgpu::RenderPass<'_>, bloom: bool) {
        for batch in &self.state.lock().unwrap().batches {
            if batch.bloom != bloom || batch.instances.is_empty() {
                continue;
            }
            pass.set_bind_group(0, &batch.binding, &[]);
            pass.set_vertex_buffer(0, batch.vertices.slice(..));
            pass.draw(0..6, 0..batch.instances.len() as u32);
        }
    }
}
