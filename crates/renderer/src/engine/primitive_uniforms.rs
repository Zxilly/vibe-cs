use crate::pipelines::PrimitiveFrameUniforms;

/// All viewports and both primitive passes share one buffer. Its last write
/// must follow the buffer, not a viewport, even when frames alternate.
pub(super) struct PrimitiveUniformBuffer {
    buffer: wgpu::Buffer,
    pub(super) bind_group: wgpu::BindGroup,
    uploaded: Option<PrimitiveFrameUniforms>,
}

impl PrimitiveUniformBuffer {
    pub(super) fn new(device: &wgpu::Device, layout: &wgpu::BindGroupLayout) -> Self {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("prim-uniforms"),
            size: size_of::<PrimitiveFrameUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("prim-bg"),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
        Self {
            buffer,
            bind_group,
            uploaded: None,
        }
    }

    pub(super) fn upload(&mut self, queue: &wgpu::Queue, next: PrimitiveFrameUniforms) {
        upload_if_changed(&mut self.uploaded, next, |bytes| {
            queue.write_buffer(&self.buffer, 0, bytes);
        });
    }
}

fn upload_if_changed(
    uploaded: &mut Option<PrimitiveFrameUniforms>,
    next: PrimitiveFrameUniforms,
    write: impl FnOnce(&[u8]),
) {
    // Pod has no padding: compare the exact GPU representation, including signed zero.
    let bytes = bytemuck::bytes_of(&next);
    if uploaded.as_ref().map(bytemuck::bytes_of) != Some(bytes) {
        write(bytes);
        *uploaded = Some(next);
    }
}

#[cfg(test)]
mod tests {
    use bytemuck::Zeroable;

    use super::*;

    #[test]
    fn tracks_exact_writes_across_viewports_and_new_buffers() {
        let a = PrimitiveFrameUniforms::zeroed();
        let mut b = a;
        b.clip_plane[3] = -0.0;
        let mut c = b;
        c.view_proj[0][0] = 1.0;
        let mut d = c;
        d.sun_color[1] = 0.5;

        let mut uploaded = None;
        let mut writes = Vec::new();
        for frame in [a, a, b, c, c, d, a, a] {
            upload_if_changed(&mut uploaded, frame, |bytes| writes.push(bytes.to_vec()));
        }
        upload_if_changed(&mut None, a, |bytes| writes.push(bytes.to_vec()));
        assert_eq!(
            writes,
            [a, b, c, d, a, a].map(|u| bytemuck::bytes_of(&u).to_vec())
        );
    }
}
