use crate::{CaptureSettings, HlaeError, HlaePlan, validate_hlae_plan};

use super::{
    HLAE_FRAME_COUNT_LOWER_TOLERANCE, HLAE_FRAME_COUNT_UPPER_TOLERANCE,
    HLAE_TAKE_MAX_ESTIMATED_BYTES, HLAE_TAKE_MAX_FRAMES,
};

/// Bounded frame-count evidence derived from the ticks HLAE actually observed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HlaeFrameCountBounds {
    pub minimum: usize,
    pub maximum: usize,
}

/// Converts an observed demo-tick span into a strict but scheduler-tolerant
/// image-sequence frame range.
///
/// HLAE command callbacks can be observed a small number of ticks after their
/// scheduled point, so callers must use the actual accepted start/end ticks.
/// Two frames of tolerance cover a late start. The upper bound allows three:
/// HLAE can write an inclusive terminal frame after the end callback, as proven
/// by real 60 fps capture evidence. A materially shorter or longer take remains
/// a hard failure.
///
/// # Errors
///
/// Returns [`HlaeError`] for an empty/reversed span, invalid tick rate/FPS, a
/// numeric overflow, or a result beyond the process-wide take ceiling.
pub fn hlae_frame_count_bounds(
    observed_start_tick: u32,
    observed_end_tick: u32,
    tick_rate: f64,
    fps: u32,
) -> Result<HlaeFrameCountBounds, HlaeError> {
    if observed_start_tick >= observed_end_tick
        || !tick_rate.is_finite()
        || !(1.0..=256.0).contains(&tick_rate)
        || !(1..=1_000).contains(&fps)
    {
        return Err(HlaeError::InvalidPlan(
            "observed capture span, tick rate, or FPS is invalid".to_owned(),
        ));
    }
    let ticks = observed_end_tick - observed_start_tick;
    let nominal = (f64::from(ticks) / tick_rate) * f64::from(fps);
    let hard_maximum = u32::try_from(HLAE_TAKE_MAX_FRAMES - HLAE_FRAME_COUNT_UPPER_TOLERANCE)
        .map_err(|_| HlaeError::InvalidPlan("capture frame ceiling is unsupported".to_owned()))?;
    if !nominal.is_finite() || nominal <= 0.0 || nominal.ceil() > f64::from(hard_maximum) {
        return Err(HlaeError::InvalidPlan(format!(
            "observed capture exceeds the {HLAE_TAKE_MAX_FRAMES} frame budget"
        )));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let floor = usize::try_from(nominal.floor() as u32).map_err(|_| {
        HlaeError::InvalidPlan("observed capture frame count is unsupported".to_owned())
    })?;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let ceil = usize::try_from(nominal.ceil() as u32).map_err(|_| {
        HlaeError::InvalidPlan("observed capture frame count is unsupported".to_owned())
    })?;
    Ok(HlaeFrameCountBounds {
        minimum: floor
            .saturating_sub(HLAE_FRAME_COUNT_LOWER_TOLERANCE)
            .max(1),
        maximum: ceil + HLAE_FRAME_COUNT_UPPER_TOLERANCE,
    })
}

/// Conservative preflight estimate for one deterministic HLAE capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HlaeCaptureResourceEstimate {
    pub maximum_frame_count: usize,
    pub layer_count: u8,
    pub video_bytes: u64,
    pub audio_bytes: u64,
    pub total_bytes: u64,
}

/// Estimates worst-case TGA/depth and PCM staging before HLAE is launched.
///
/// # Errors
///
/// Returns [`HlaeError`] when the plan is invalid or the estimate overflows.
pub fn estimate_hlae_capture_resources(
    plan: &HlaePlan,
) -> Result<HlaeCaptureResourceEstimate, HlaeError> {
    validate_hlae_plan(plan)?;
    estimate_validated_hlae_capture_resources(plan)
}

pub(crate) fn estimate_validated_hlae_capture_resources(
    plan: &HlaePlan,
) -> Result<HlaeCaptureResourceEstimate, HlaeError> {
    let first_tick = plan
        .shots
        .first()
        .ok_or_else(|| HlaeError::InvalidPlan("a capture must contain a shot".into()))?
        .start_tick;
    let last_tick = plan
        .shots
        .last()
        .ok_or_else(|| HlaeError::InvalidPlan("a capture must contain a shot".into()))?
        .end_tick;
    let first_tick = u32::try_from(first_tick)
        .map_err(|_| HlaeError::InvalidPlan("capture start tick is unsupported".to_owned()))?;
    let last_tick = u32::try_from(last_tick)
        .map_err(|_| HlaeError::InvalidPlan("capture tick span is unsupported".to_owned()))?;
    estimate_hlae_capture_span_resources(first_tick, last_tick, plan.tick_rate, &plan.capture)
}

/// Estimates worst-case staging for an explicit, already bounded capture
/// span. Managed runtimes use this with the permitted scheduler-overshoot end
/// tick so disk preflight covers every protocol-accepted take.
///
/// # Errors
///
/// Returns [`HlaeError`] for invalid ticks, tick rate, FPS, dimensions, layer
/// count, or any numeric/resource-budget overflow.
pub fn estimate_hlae_capture_span_resources(
    first_tick: u32,
    last_tick: u32,
    tick_rate: f64,
    capture: &CaptureSettings,
) -> Result<HlaeCaptureResourceEstimate, HlaeError> {
    if !(320..=4_096).contains(&capture.width)
        || !(240..=2_304).contains(&capture.height)
        || !capture.width.is_multiple_of(2)
        || !capture.height.is_multiple_of(2)
        || !(1..=1_000).contains(&capture.fps)
        || (!capture.layers.screen && !capture.layers.world && !capture.layers.depth)
    {
        return Err(HlaeError::InvalidPlan(
            "capture settings are outside the native staging contract".to_owned(),
        ));
    }
    let maximum_frame_count =
        hlae_frame_count_bounds(first_tick, last_tick, tick_rate, capture.fps)?.maximum;
    let layer_count = u8::from(capture.layers.screen)
        + u8::from(capture.layers.world)
        + u8::from(capture.layers.depth);
    let pixels = u64::from(capture.width)
        .checked_mul(u64::from(capture.height))
        .ok_or_else(|| HlaeError::InvalidPlan("capture pixel count overflow".to_owned()))?;
    let bytes_per_frame_and_layer = pixels
        .checked_mul(4)
        .and_then(|bytes| bytes.checked_add(18_u64))
        .ok_or_else(|| HlaeError::InvalidPlan("capture frame bytes overflow".to_owned()))?;
    let video_bytes =
        bytes_per_frame_and_layer
            .checked_mul(u64::try_from(maximum_frame_count).map_err(|_| {
                HlaeError::InvalidPlan("capture frame count is unsupported".to_owned())
            })?)
            .and_then(|bytes| bytes.checked_mul(u64::from(layer_count)))
            .ok_or_else(|| HlaeError::InvalidPlan("capture video bytes overflow".to_owned()))?;
    let audio_bytes = if capture.record_wav {
        // PCM16 stereo at 48 kHz is the conservative managed WAV budget.
        u64::try_from(maximum_frame_count)
            .ok()
            .and_then(|frames| frames.checked_mul(192_000))
            .and_then(|bytes| bytes.checked_add(u64::from(capture.fps) - 1))
            .map(|bytes| bytes / u64::from(capture.fps))
            .and_then(|bytes| bytes.checked_add(44))
            .ok_or_else(|| HlaeError::InvalidPlan("capture audio bytes overflow".to_owned()))?
    } else {
        0
    };
    let total_bytes = video_bytes
        .checked_add(audio_bytes)
        .ok_or_else(|| HlaeError::InvalidPlan("capture total bytes overflow".to_owned()))?;
    if total_bytes > HLAE_TAKE_MAX_ESTIMATED_BYTES {
        return Err(HlaeError::InvalidPlan(format!(
            "capture exceeds the {HLAE_TAKE_MAX_ESTIMATED_BYTES} byte staging budget"
        )));
    }
    Ok(HlaeCaptureResourceEstimate {
        maximum_frame_count,
        layer_count,
        video_bytes,
        audio_bytes,
        total_bytes,
    })
}
