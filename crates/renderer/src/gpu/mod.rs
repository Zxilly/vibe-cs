//! Native Vulkan-first `wgpu` device and persistent disk `PipelineCache`.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use thiserror::Error;

#[cfg(test)]
pub(crate) mod test_textures;
#[cfg(test)]
mod tests;
mod vulkan_init;

use vulkan_init::{VulkanInteropInfo, load_pipeline_cache};

const PIPELINE_CACHE_FILE: &str = "wgpu-vulkan-pipeline.cache";

#[derive(Debug, Error)]
pub enum GpuError {
    #[error("no compatible hardware GPU adapter found")]
    NoAdapter,
    #[error("failed to request GPU device: {0}")]
    DeviceRequest(String),
    #[error("failed to start GPU render thread: {0}")]
    RenderThread(String),
}

/// Shared native GPU context with persistent disk pipeline cache.
pub struct GpuContext {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: Arc<wgpu::Device>,
    pub queue: Arc<wgpu::Queue>,
    pub pipeline_cache: Option<wgpu::PipelineCache>,
    pub cache_path: Option<PathBuf>,
    last_persisted_cache_len: AtomicUsize,
    pub adapter_name: String,
    pub backend: wgpu::Backend,
    pub has_bc_compression: bool,
    pub sample_count: u32,
    pub supported_sample_counts: [bool; 5],
    /// True when the device was created through the `wgpu-hal` Vulkan interop path.
    pub vulkan_interop: bool,
    /// Vulkan queue family index of the `wgpu` queue (`0` when not on Vulkan).
    pub vk_queue_family_index: u32,
    /// True when every NVIDIA NGX (DLSS) instance + device extension was enabled.
    pub has_ngx_vulkan_extensions: bool,
}

impl std::fmt::Debug for GpuContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuContext")
            .field("adapter_name", &self.adapter_name)
            .field("backend", &self.backend)
            .field("has_bc_compression", &self.has_bc_compression)
            .field("has_pipeline_cache", &self.pipeline_cache.is_some())
            .field("vulkan_interop", &self.vulkan_interop)
            .field("has_ngx_vulkan_extensions", &self.has_ngx_vulkan_extensions)
            .finish_non_exhaustive()
    }
}

impl GpuContext {
    /// Creates a Vulkan-first `wgpu` GPU context (falling back to DX12/Metal if needed),
    /// loading any persisted `PipelineCache` from `cache_dir`.
    pub fn new(cache_dir: Option<&Path>) -> Result<Self, GpuError> {
        // Windows Vulkan: create instance/device through `wgpu-hal` so NGX (DLSS) and FidelityFX
        // (FSR 3.1) Vulkan extensions are enabled; any failure falls back to the portable path.
        #[cfg(windows)]
        if std::env::var_os("VIBE_CS_DISABLE_VK_INTEROP").is_none()
            && let Some(ctx) = vulkan_init::try_create(cache_dir)
        {
            return Ok(ctx);
        }
        Self::new_portable(cache_dir)
    }

    fn new_portable(cache_dir: Option<&Path>) -> Result<Self, GpuError> {
        let backends = wgpu::Backends::VULKAN | wgpu::Backends::DX12 | wgpu::Backends::METAL;
        #[cfg(windows)]
        let desc = wgpu::InstanceDescriptor {
            backends,
            ..wgpu::InstanceDescriptor::new_with_display_handle(Box::new(
                vulkan_init::WinDisplayHandle,
            ))
        };
        #[cfg(not(windows))]
        let desc = wgpu::InstanceDescriptor {
            backends,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        };
        Self::from_instance(wgpu::Instance::new(desc), cache_dir)
    }

    pub(crate) fn from_instance(
        instance: wgpu::Instance,
        cache_dir: Option<&Path>,
    ) -> Result<Self, GpuError> {
        let adapter = pick_best_adapter(&instance)?;
        let required_features = base_features(&adapter);
        let (device, queue) = pollster_block_on(adapter.request_device(&device_descriptor(
            required_features,
            device_limits(&adapter),
        )))
        .map_err(|e| GpuError::DeviceRequest(e.to_string()))?;
        Ok(Self::assemble(
            instance,
            adapter,
            device,
            queue,
            cache_dir,
            VulkanInteropInfo::default(),
        ))
    }

    /// Shared post-device setup (pipeline cache, MSAA capabilities, logging).
    fn assemble(
        instance: wgpu::Instance,
        adapter: wgpu::Adapter,
        device: wgpu::Device,
        queue: wgpu::Queue,
        cache_dir: Option<&Path>,
        interop: VulkanInteropInfo,
    ) -> Self {
        let info = adapter.get_info();
        let enabled = device.features();
        let has_bc_compression = enabled.contains(wgpu::Features::TEXTURE_COMPRESSION_BC);
        let supports_pipeline_cache = enabled.contains(wgpu::Features::PIPELINE_CACHE);
        let cache_path = cache_dir.map(|dir| dir.join(PIPELINE_CACHE_FILE));
        let (pipeline_cache, loaded_cache_len) = if supports_pipeline_cache {
            let (cache, len) = load_pipeline_cache(&device, cache_path.as_deref());
            (Some(cache), len)
        } else {
            (None, 0)
        };

        let supports_samples = |samples| {
            [crate::pipelines::HDR_FORMAT, crate::pipelines::DEPTH_FORMAT]
                .into_iter()
                .all(|format| {
                    let adapter_support = adapter
                        .get_texture_format_features(format)
                        .flags
                        .sample_count_supported(samples);
                    adapter_support
                        && (enabled
                            .contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES)
                            || format
                                .guaranteed_format_features(enabled)
                                .flags
                                .sample_count_supported(samples))
                })
        };
        let supports_2x = supports_samples(2);
        let supports_4x = supports_samples(4);
        let supported_sample_counts = [false, true, supports_2x, false, supports_4x];
        let default_samples = if supports_4x {
            4
        } else if supports_2x {
            2
        } else {
            1
        };

        tracing::info!(
            adapter = %info.name,
            backend = ?info.backend,
            driver = %info.driver,
            bc_compression = has_bc_compression,
            pipeline_cache = pipeline_cache.is_some(),
            msaa_2x = supports_2x,
            msaa_4x = supports_4x,
            vulkan_interop = interop.active,
            ngx_extensions = interop.ngx_extensions,
            "initialized native wgpu renderer"
        );

        let ctx = Self {
            instance,
            adapter,
            device: Arc::new(device),
            queue: Arc::new(queue),
            pipeline_cache,
            cache_path,
            last_persisted_cache_len: AtomicUsize::new(loaded_cache_len),
            adapter_name: info.name,
            backend: info.backend,
            has_bc_compression,
            sample_count: default_samples,
            supported_sample_counts,
            vulkan_interop: interop.active,
            vk_queue_family_index: interop.queue_family_index,
            has_ngx_vulkan_extensions: interop.ngx_extensions,
        };
        if ctx.vulkan_interop && ctx.has_ngx_vulkan_extensions {
            let p = crate::upscaler_vk::probe_dlss(&ctx);
            tracing::info!(
                dlss_available = p.super_sampling_available,
                needs_updated_driver = p.needs_updated_driver,
                "probed NVIDIA DLSS 4 capability"
            );
        }
        ctx
    }

    /// Resolves a requested MSAA sample count (1, 2, or 4) to the nearest count supported by this GPU.
    #[must_use]
    pub fn resolve_sample_count(&self, requested: u32) -> u32 {
        match requested {
            0 | 1 => 1,
            2 => {
                if self.supported_sample_counts[2] {
                    2
                } else if self.supported_sample_counts[4] {
                    4
                } else {
                    1
                }
            }
            _ => {
                if self.supported_sample_counts[4] {
                    4
                } else if self.supported_sample_counts[2] {
                    2
                } else {
                    1
                }
            }
        }
    }

    /// Persists the compiled GPU driver pipeline cache to disk so subsequent launches skip
    /// driver shader compilation completely.
    pub fn persist_pipeline_cache(&self) {
        let (Some(cache), Some(path)) = (&self.pipeline_cache, &self.cache_path) else {
            return;
        };
        let Some(data) = cache.get_data() else {
            return;
        };
        if data.is_empty() || data.len() == self.last_persisted_cache_len.load(Ordering::Relaxed) {
            return;
        }
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let tmp = path.with_extension("cache.tmp");
        if fs::write(&tmp, &data).is_ok() {
            let _ = fs::rename(&tmp, path);
            self.last_persisted_cache_len
                .store(data.len(), Ordering::Relaxed);
            tracing::info!(
                bytes = data.len(),
                path = %path.display(),
                "persisted native wgpu pipeline cache"
            );
        }
    }
}

fn pick_best_adapter(instance: &wgpu::Instance) -> Result<wgpu::Adapter, GpuError> {
    // Prefer discrete Vulkan GPU first because Vulkan provides persistent PipelineCache on Windows.
    let mut best: Option<(i32, wgpu::Adapter)> = None;
    for adapter in
        pollster_block_on(instance.enumerate_adapters(
            wgpu::Backends::VULKAN | wgpu::Backends::DX12 | wgpu::Backends::METAL,
        ))
    {
        let info = adapter.get_info();
        let mut score = match info.device_type {
            wgpu::DeviceType::DiscreteGpu => 1000,
            wgpu::DeviceType::IntegratedGpu => 500,
            wgpu::DeviceType::VirtualGpu => 200,
            wgpu::DeviceType::Cpu => 10,
            wgpu::DeviceType::Other => 100,
        };
        if info.backend == wgpu::Backend::Vulkan {
            score += 300;
        } else if info.backend == wgpu::Backend::Dx12 {
            score += 100;
        }
        if adapter
            .features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC)
        {
            score += 200;
        }
        if adapter.features().contains(wgpu::Features::PIPELINE_CACHE) {
            score += 150;
        }
        if best
            .as_ref()
            .is_none_or(|(best_score, _)| score > *best_score)
        {
            best = Some((score, adapter));
        }
    }
    if let Some((_, adapter)) = best {
        return Ok(adapter);
    }
    pollster_block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: None,
        force_fallback_adapter: false,
        ..Default::default()
    }))
    .map_err(|_| GpuError::NoAdapter)
}

/// Optional device features shared by portable and Vulkan interop initialization.
fn base_features(adapter: &wgpu::Adapter) -> wgpu::Features {
    let supported = adapter.features();
    supported
        & (wgpu::Features::TEXTURE_COMPRESSION_BC
            | wgpu::Features::RG11B10UFLOAT_RENDERABLE
            | wgpu::Features::PIPELINE_CACHE
            | wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES)
}

/// Renderer device limits clamped to the adapter.
fn device_limits(adapter: &wgpu::Adapter) -> wgpu::Limits {
    let mut limits = wgpu::Limits::default();
    let adapter_limits = adapter.limits();
    limits.max_texture_dimension_2d = adapter_limits.max_texture_dimension_2d.min(8192);
    limits.max_sampled_textures_per_shader_stage =
        adapter_limits.max_sampled_textures_per_shader_stage.min(64);
    limits.max_samplers_per_shader_stage = adapter_limits.max_samplers_per_shader_stage.min(16);
    limits.max_bind_groups = adapter_limits.max_bind_groups.min(4);
    limits
}

fn device_descriptor(
    required_features: wgpu::Features,
    required_limits: wgpu::Limits,
) -> wgpu::DeviceDescriptor<'static> {
    wgpu::DeviceDescriptor {
        label: Some("vibe-cs-native-renderer"),
        required_features,
        required_limits,
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        memory_hints: wgpu::MemoryHints::Performance,
        trace: wgpu::Trace::Off,
        ..Default::default()
    }
}

/// Minimal single-threaded future executor for synchronous `wgpu` setup calls (which resolve
/// immediately on native backends without an async runtime).
pub(crate) fn pollster_block_on<F: std::future::Future>(future: F) -> F::Output {
    use std::task::{Context, Poll, Waker};
    let mut cx = Context::from_waker(Waker::noop());
    let mut pinned = std::pin::pin!(future);
    loop {
        match pinned.as_mut().poll(&mut cx) {
            Poll::Ready(out) => return out,
            Poll::Pending => std::thread::yield_now(),
        }
    }
}

/// One upload per viewport for the color resolve and smoke integration.
/// A 1x1 texture leaves the native resolve off when the asset is unavailable.
pub(crate) fn upload_blue_noise(
    gpu: &GpuContext,
    mip: Option<&vibe_cs_source_assets::NativeMip>,
) -> wgpu::TextureView {
    use wgpu::util::DeviceExt as _;
    let device = &gpu.device;
    let (width, height, bytes): (u32, u32, &[u8]) =
        mip.map_or((1, 1, &[0; 4]), |mip| (mip.width, mip.height, &mip.data));
    let texture = device.create_texture_with_data(
        &gpu.queue,
        &wgpu::TextureDescriptor {
            label: Some("cs2-blue-noise"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        bytes,
    );
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}
