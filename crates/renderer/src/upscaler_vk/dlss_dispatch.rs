//! `NVSDK_NGX_VULKAN_EvaluateFeature_C` recorded via `CommandEncoder::as_hal_mut` with explicit
//! Vulkan image layout hand-off matching `wgpu`'s resource tracker.

use std::ptr;

use ash::vk;
use wgpu_hal::api::Vulkan;

use super::{
    dlss_ngx::{self, DlssDispatchInputs, imp::DlssContext},
    ngx_abi::{
        self as ngx, NVSDK_NGX_Parameter_SetF, NVSDK_NGX_Parameter_SetI, NVSDK_NGX_Parameter_SetUI,
        NVSDK_NGX_Parameter_SetVoidPointer, NVSDK_NGX_VULKAN_EvaluateFeature_C, ResourceVk,
    },
};

fn raw_image_and_view(view: &wgpu::TextureView) -> Result<(vk::Image, vk::ImageView), String> {
    let tex = view.texture();
    // SAFETY: handle query only; texture and view outlive the dispatch submission.
    let img = unsafe { tex.as_hal::<Vulkan>() }
        .map(|t| unsafe { t.raw_handle() })
        .ok_or_else(|| "texture is not Vulkan".to_owned())?;
    // SAFETY: handle query only; view outlives the dispatch submission.
    let iv = unsafe { view.as_hal::<Vulkan>() }
        .map(|v| unsafe { v.raw_handle() })
        .ok_or_else(|| "texture view is not Vulkan".to_owned())?;
    Ok((img, iv))
}

fn color_subresource() -> vk::ImageSubresourceRange {
    vk::ImageSubresourceRange {
        aspect_mask: vk::ImageAspectFlags::COLOR,
        base_mip_level: 0,
        level_count: 1,
        base_array_layer: 0,
        layer_count: 1,
    }
}

fn depth_subresource() -> vk::ImageSubresourceRange {
    vk::ImageSubresourceRange {
        aspect_mask: vk::ImageAspectFlags::DEPTH,
        base_mip_level: 0,
        level_count: 1,
        base_array_layer: 0,
        layer_count: 1,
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
        .subresource_range(depth_subresource())
}

pub(super) fn dispatch(
    ctx: &mut DlssContext,
    queue: &wgpu::Queue,
    encoder: &mut wgpu::CommandEncoder,
    inputs: &DlssDispatchInputs<'_>,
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
            tt(inputs.color_view.texture(), U::RESOURCE),
            tt(inputs.depth_view.texture(), U::RESOURCE),
            tt(inputs.motion_view.texture(), U::RESOURCE),
            tt(inputs.reactive_view.texture(), U::RESOURCE),
            tt(inputs.output_view.texture(), U::STORAGE_READ_WRITE),
        ]
        .into_iter(),
    );
    let device = ctx.device.clone();
    let prev = std::mem::replace(
        encoder,
        device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("post-after-dlss"),
        }),
    );
    queue.submit([prev.finish()]);

    let (color_img, color_iv) = raw_image_and_view(inputs.color_view)?;
    let (depth_img, depth_iv) = raw_image_and_view(inputs.depth_view)?;
    let (motion_img, motion_iv) = raw_image_and_view(inputs.motion_view)?;
    let (reactive_img, reactive_iv) = raw_image_and_view(inputs.reactive_view)?;
    let (out_img, out_iv) = raw_image_and_view(inputs.output_view)?;

    let c_tex = inputs.color_view.texture();
    let d_tex = inputs.depth_view.texture();
    let m_tex = inputs.motion_view.texture();
    let r_tex = inputs.reactive_view.texture();
    let o_tex = inputs.output_view.texture();

    let mut color_res = ResourceVk::image_view(
        color_iv,
        color_img,
        color_subresource(),
        vk::Format::R16G16B16A16_SFLOAT,
        c_tex.width(),
        c_tex.height(),
        false,
    );
    let mut depth_res = ResourceVk::image_view(
        depth_iv,
        depth_img,
        depth_subresource(),
        vk::Format::D32_SFLOAT,
        d_tex.width(),
        d_tex.height(),
        false,
    );
    let mut motion_res = ResourceVk::image_view(
        motion_iv,
        motion_img,
        color_subresource(),
        vk::Format::R16G16_SFLOAT,
        m_tex.width(),
        m_tex.height(),
        false,
    );
    let mut reactive_res = ResourceVk::image_view(
        reactive_iv,
        reactive_img,
        color_subresource(),
        vk::Format::R8_UNORM,
        r_tex.width(),
        r_tex.height(),
        false,
    );
    let mut output_res = ResourceVk::image_view(
        out_iv,
        out_img,
        color_subresource(),
        vk::Format::R16G16B16A16_SFLOAT,
        o_tex.width(),
        o_tex.height(),
        true,
    );

    let params = ctx.params;
    // SAFETY: `params` is a live NGX parameter block and every stack `ResourceVk` stays alive until
    // after `NVSDK_NGX_VULKAN_EvaluateFeature_C` returns below.
    unsafe {
        NVSDK_NGX_Parameter_SetVoidPointer(params, c"Color".as_ptr(), (&raw mut color_res).cast());
        NVSDK_NGX_Parameter_SetVoidPointer(
            params,
            c"Output".as_ptr(),
            (&raw mut output_res).cast(),
        );
        NVSDK_NGX_Parameter_SetVoidPointer(params, c"Depth".as_ptr(), (&raw mut depth_res).cast());
        NVSDK_NGX_Parameter_SetVoidPointer(
            params,
            c"MotionVectors".as_ptr(),
            (&raw mut motion_res).cast(),
        );
        NVSDK_NGX_Parameter_SetVoidPointer(
            params,
            c"DLSS.Input.Bias.Current.Color.Mask".as_ptr(),
            (&raw mut reactive_res).cast(),
        );
        NVSDK_NGX_Parameter_SetVoidPointer(params, c"TransparencyMask".as_ptr(), ptr::null_mut());
        NVSDK_NGX_Parameter_SetVoidPointer(params, c"ExposureTexture".as_ptr(), ptr::null_mut());
        NVSDK_NGX_Parameter_SetF(params, c"Jitter.Offset.X".as_ptr(), inputs.jitter_px[0]);
        NVSDK_NGX_Parameter_SetF(params, c"Jitter.Offset.Y".as_ptr(), inputs.jitter_px[1]);
        NVSDK_NGX_Parameter_SetF(params, c"Sharpness".as_ptr(), 0.0);
        NVSDK_NGX_Parameter_SetI(params, c"Reset".as_ptr(), i32::from(inputs.reset));
        NVSDK_NGX_Parameter_SetF(
            params,
            c"MV.Scale.X".as_ptr(),
            inputs.motion_vector_scale[0],
        );
        NVSDK_NGX_Parameter_SetF(
            params,
            c"MV.Scale.Y".as_ptr(),
            inputs.motion_vector_scale[1],
        );
        NVSDK_NGX_Parameter_SetF(
            params,
            c"FrameTimeDeltaInMsec".as_ptr(),
            inputs.frame_time_ms,
        );
        NVSDK_NGX_Parameter_SetUI(params, c"DLSS.Input.Color.Subrect.Base.X".as_ptr(), 0);
        NVSDK_NGX_Parameter_SetUI(params, c"DLSS.Input.Color.Subrect.Base.Y".as_ptr(), 0);
        NVSDK_NGX_Parameter_SetUI(params, c"DLSS.Input.Depth.Subrect.Base.X".as_ptr(), 0);
        NVSDK_NGX_Parameter_SetUI(params, c"DLSS.Input.Depth.Subrect.Base.Y".as_ptr(), 0);
        NVSDK_NGX_Parameter_SetUI(params, c"DLSS.Input.MV.Subrect.Base.X".as_ptr(), 0);
        NVSDK_NGX_Parameter_SetUI(params, c"DLSS.Input.MV.Subrect.Base.Y".as_ptr(), 0);
        NVSDK_NGX_Parameter_SetUI(
            params,
            c"DLSS.Input.Bias.Current.Color.Subrect.Base.X".as_ptr(),
            0,
        );
        NVSDK_NGX_Parameter_SetUI(
            params,
            c"DLSS.Input.Bias.Current.Color.Subrect.Base.Y".as_ptr(),
            0,
        );
        NVSDK_NGX_Parameter_SetUI(params, c"DLSS.Output.Subrect.Base.X".as_ptr(), 0);
        NVSDK_NGX_Parameter_SetUI(params, c"DLSS.Output.Subrect.Base.Y".as_ptr(), 0);
        NVSDK_NGX_Parameter_SetUI(
            params,
            c"DLSS.Render.Subrect.Dimensions.Width".as_ptr(),
            inputs.render_size.0,
        );
        NVSDK_NGX_Parameter_SetUI(
            params,
            c"DLSS.Render.Subrect.Dimensions.Height".as_ptr(),
            inputs.render_size.1,
        );
        NVSDK_NGX_Parameter_SetF(params, c"DLSS.Pre.Exposure".as_ptr(), 1.0);
        NVSDK_NGX_Parameter_SetF(params, c"DLSS.Exposure.Scale".as_ptr(), 1.0);
    }

    // SAFETY: handle-only clone of the live `ash::Device` function table.
    let raw_device = unsafe { device.as_hal::<Vulkan>() }
        .map(|d| d.raw_device().clone())
        .ok_or("device is not Vulkan")?;
    let mut dlss_encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("dlss-evaluate"),
    });
    let handle = ctx.handle;
    // SAFETY: records DLSS evaluate into the open Vulkan command buffer; all image/view handles
    // are live and transitioned to the expected Vulkan layouts above.
    let rc = unsafe {
        dlss_encoder.as_hal_mut::<Vulkan, _, _>(|enc| -> Result<u32, String> {
            let enc = enc.ok_or("encoder is not Vulkan")?;
            let cmd = enc.raw_handle();
            let stages = vk::PipelineStageFlags::ALL_COMMANDS;
            let to = depth_barrier(
                depth_img,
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
            let rc = NVSDK_NGX_VULKAN_EvaluateFeature_C(cmd, handle, params, ptr::null());
            let back = depth_barrier(
                depth_img,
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
    queue.submit([dlss_encoder.finish()]);
    dlss_ngx::record_dlss_dispatch(inputs.reset);
    if ngx::succeeded(rc) {
        Ok(())
    } else {
        Err(format!(
            "NVSDK_NGX_VULKAN_EvaluateFeature(DLSS) failed: {rc:#x}"
        ))
    }
}
