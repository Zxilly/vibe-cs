use rayon::prelude::*;
use wgpu::{CommandBuffer, CommandEncoder, CommandEncoderDescriptor, Device};

/// Keep the last encoder open for the presentation blit or readback copy.
/// The frame still has one ordered queue submission.
pub(super) struct FrameCommands {
    previous: Option<Vec<CommandEncoder>>,
    pub(super) tail: CommandEncoder,
}

impl FrameCommands {
    pub(super) fn new(device: &Device, parallel: bool) -> Self {
        Self {
            previous: (parallel && rayon::current_num_threads() > 1).then(Vec::new),
            tail: device.create_command_encoder(&CommandEncoderDescriptor {
                label: Some("vibe-cs-full-frame-encoder"),
            }),
        }
    }

    pub(super) fn split(&mut self, device: &Device, label: &'static str) {
        if let Some(previous) = &mut self.previous {
            let next =
                device.create_command_encoder(&CommandEncoderDescriptor { label: Some(label) });
            previous.push(std::mem::replace(&mut self.tail, next));
        }
    }

    pub(super) fn finish(self) -> Vec<CommandBuffer> {
        let Some(mut encoders) = self.previous else {
            return vec![self.tail.finish()];
        };
        encoders.push(self.tail);
        // wgpu-core replays and validates commands in finish(). Indexed
        // collection preserves pass dependencies regardless of worker order.
        encoders
            .into_par_iter()
            .map(CommandEncoder::finish)
            .collect()
    }
}

#[test]
fn split_passes_preserve_texture_dependencies_through_the_last_copy() {
    use crate::gpu::{
        GpuContext,
        test_textures::{read_texture, texture},
    };
    use wgpu::{TextureFormat, TextureUsages};

    let gpu = GpuContext::new(None).unwrap();
    let images = [0; 5].map(|_| {
        texture(
            &gpu,
            "pass output",
            [64, 1],
            1,
            TextureFormat::Rgba8Unorm,
            TextureUsages::COPY_SRC | TextureUsages::COPY_DST,
        )
    });
    let pixels = [0x5a; 256];
    gpu.queue.write_texture(
        images[0].as_image_copy(),
        &pixels,
        wgpu::TexelCopyBufferLayout::default(),
        images[0].size(),
    );
    let mut frame = FrameCommands::new(&gpu.device, true);
    for (i, pair) in images.windows(2).enumerate() {
        if i != 0 {
            frame.split(&gpu.device, "dependent copy");
        }
        frame.tail.copy_texture_to_texture(
            pair[0].as_image_copy(),
            pair[1].as_image_copy(),
            pair[0].size(),
        );
    }
    let commands = frame.finish();
    assert_eq!(
        commands.len(),
        if rayon::current_num_threads() > 1 {
            4
        } else {
            1
        }
    );
    gpu.queue.submit(commands);
    assert_eq!(read_texture::<[u8; 4]>(&gpu, &images[4]), [[0x5a; 4]; 64]);
}
