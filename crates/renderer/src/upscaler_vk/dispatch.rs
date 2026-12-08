//! `ffxDispatch(UPSCALE)` recorded through `CommandEncoder::as_hal_mut` with explicit layout hand-off.

use std::ffi::c_void;

use ash::vk;
use wgpu_hal::api::Vulkan;

use super::{
    ffx_abi as ffx,
    fsr3_ffx::{FfxDispatchInputs, FfxUpscaler},
    loader,
};

fn raw_image(tex: &wgpu::Texture) -> Result<vk::Image, String> {
    // SAFETY: handle query only; the texture outlives the dispatch submission.
    unsafe { tex.as_hal::<Vulkan>() }
        .map(|t| unsafe { t.raw_handle() })
        .ok_or_else(|| "texture is not Vulkan".into())
}

fn resource(
    img: vk::Image,
    tex: &wgpu::Texture,
    format: u32,
    usage: u32,
    state: u32,
) -> ffx::FfxApiResource {
    ffx::FfxApiResource {
        resource: vk::Handle::as_raw(img) as *mut c_void,
        description: ffx::FfxApiResourceDescription {
            type_: ffx::FFX_API_RESOURCE_TYPE_TEXTURE2D,
            format,
            width: tex.width(),
            height: tex.height(),
            depth: 1,
            mip_count: 1,
            flags: ffx::FFX_API_RESOURCE_FLAGS_NONE,
            usage,
        },
        state,
    }
}

fn depth_barrier(
    img: vk::Image,
    old: vk::ImageLayout,
    new: vk::ImageLayout,
) -> vk::ImageMemoryBarrier<'static> {
    vk::ImageMemoryBarrier::default()
        .src_access_mask(
            vk::AccessFlags::SHADER_READ | vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_WRITE,
        )
        .dst_access_mask(vk::AccessFlags::SHADER_READ)
        .old_layout(old)
        .new_layout(new)
        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .image(img)
        .subresource_range(vk::ImageSubresourceRange {
            aspect_mask: vk::ImageAspectFlags::DEPTH,
            base_mip_level: 0,
            level_count: 1,
            base_array_layer: 0,
            layer_count: 1,
        })
}

impl FfxUpscaler {
    /// Upscales `inputs.color` into `inputs.output`.
    ///
    /// `encoder` is flushed (submitted) after `wgpu` transitions every input to its sampled layout
    /// (`SHADER_READ_ONLY_OPTIMAL`, depth `DEPTH_STENCIL_READ_ONLY_OPTIMAL`) and `output` to storage
    /// (`GENERAL`); FFX then runs in its own command buffer (depth is moved to `SHADER_READ_ONLY_OPTIMAL`
    /// and back around the call), so `wgpu`'s layout tracking stays exact for the next pass.
    pub fn dispatch(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        inputs: &FfxDispatchInputs<'_>,
    ) -> Result<(), String> {
        use wgpu::{TextureTransition as T, TextureUses as U};
        let tt = |texture, state| T {
            texture,
            selector: None,
            state,
        };
        encoder.transition_resources(
            std::iter::empty(),
            [
                tt(inputs.color, U::RESOURCE),
                tt(inputs.depth, U::RESOURCE),
                tt(inputs.motion, U::RESOURCE),
                tt(inputs.reactive, U::RESOURCE),
                tt(inputs.output, U::STORAGE_READ_WRITE),
            ]
            .into_iter(),
        );
        let device = self.device.clone();
        let prev = std::mem::replace(
            encoder,
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("post-after-ffx"),
            }),
        );
        queue.submit([prev.finish()]);

        let (color, depth, motion, reactive, output) = (
            raw_image(inputs.color)?,
            raw_image(inputs.depth)?,
            raw_image(inputs.motion)?,
            raw_image(inputs.reactive)?,
            raw_image(inputs.output)?,
        );
        let read = ffx::FFX_API_RESOURCE_STATE_COMPUTE_READ;
        let mut desc = ffx::FfxDispatchDescUpscale {
            header: ffx::FfxApiHeader::new(ffx::FFX_API_DISPATCH_DESC_TYPE_UPSCALE),
            command_list: std::ptr::null_mut(),
            color: resource(
                color,
                inputs.color,
                ffx::FFX_API_SURFACE_FORMAT_R16G16B16A16_FLOAT,
                ffx::FFX_API_RESOURCE_USAGE_READ_ONLY,
                read,
            ),
            depth: resource(
                depth,
                inputs.depth,
                ffx::FFX_API_SURFACE_FORMAT_R32_FLOAT,
                ffx::FFX_API_RESOURCE_USAGE_DEPTHTARGET,
                read,
            ),
            motion_vectors: resource(
                motion,
                inputs.motion,
                ffx::FFX_API_SURFACE_FORMAT_R16G16_FLOAT,
                ffx::FFX_API_RESOURCE_USAGE_READ_ONLY,
                read,
            ),
            exposure: ffx::FfxApiResource::null(),
            reactive: resource(
                reactive,
                inputs.reactive,
                ffx::FFX_API_SURFACE_FORMAT_R8_UNORM,
                ffx::FFX_API_RESOURCE_USAGE_READ_ONLY,
                read,
            ),
            transparency_and_composition: ffx::FfxApiResource::null(),
            output: resource(
                output,
                inputs.output,
                ffx::FFX_API_SURFACE_FORMAT_R16G16B16A16_FLOAT,
                ffx::FFX_API_RESOURCE_USAGE_UAV,
                ffx::FFX_API_RESOURCE_STATE_UNORDERED_ACCESS,
            ),
            jitter_offset: ffx::FfxApiFloatCoords2D {
                x: inputs.jitter_px[0],
                y: inputs.jitter_px[1],
            },
            motion_vector_scale: ffx::FfxApiFloatCoords2D {
                x: inputs.motion_vector_scale[0],
                y: inputs.motion_vector_scale[1],
            },
            render_size: ffx::FfxApiDimensions2D {
                width: inputs.render_size.0,
                height: inputs.render_size.1,
            },
            upscale_size: ffx::FfxApiDimensions2D {
                width: inputs.output.width(),
                height: inputs.output.height(),
            },
            enable_sharpening: inputs.sharpness > 0.01,
            sharpness: inputs.sharpness.clamp(0.0, 1.0),
            frame_time_delta: inputs.frame_time_ms,
            pre_exposure: 1.0,
            reset: inputs.reset,
            camera_near: inputs.camera_near,
            camera_far: inputs.camera_far,
            camera_fov_angle_vertical: inputs.fov_y_rad,
            view_space_to_meters_factor: 0.0254,
            flags: 0,
        };
        // SAFETY: handle-only clone of the live `ash::Device` function table.
        let raw_device = unsafe { device.as_hal::<Vulkan>() }
            .map(|d| d.raw_device().clone())
            .ok_or("device is not Vulkan")?;
        let mut ffx_encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ffx-upscale"),
        });
        let (lib, ctx): (&loader::FfxLibrary, *mut ffx::FfxContext) = (self.lib, &raw mut self.ctx);
        // SAFETY: the callback records into the encoder's open Vulkan command buffer; every image
        // handle belongs to a live texture whose layout `wgpu` set above.
        let rc = unsafe {
            ffx_encoder.as_hal_mut::<Vulkan, _, _>(|enc| -> Result<u32, String> {
                let enc = enc.ok_or("encoder is not Vulkan")?;
                let cmd = enc.raw_handle();
                let stages = vk::PipelineStageFlags::ALL_COMMANDS;
                let to = depth_barrier(
                    depth,
                    vk::ImageLayout::DEPTH_STENCIL_READ_ONLY_OPTIMAL,
                    vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                );
                raw_device.cmd_pipeline_barrier(
                    cmd,
                    stages,
                    stages,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[],
                    &[to],
                );
                desc.command_list = vk::Handle::as_raw(cmd) as *mut c_void;
                let rc = (lib.dispatch)(ctx, (&raw const desc).cast());
                let back = depth_barrier(
                    depth,
                    vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                    vk::ImageLayout::DEPTH_STENCIL_READ_ONLY_OPTIMAL,
                );
                raw_device.cmd_pipeline_barrier(
                    cmd,
                    stages,
                    stages,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[],
                    &[back],
                );
                Ok(rc)
            })
        }?;
        queue.submit([ffx_encoder.finish()]);
        super::DISPATCHES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if inputs.reset {
            super::RESETS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        if rc == ffx::FFX_API_RETURN_OK {
            Ok(())
        } else {
            Err(format!("ffxDispatch(UPSCALE) failed: {rc}"))
        }
    }
}
