use std::ffi::OsString;

use crate::{MediaError, MediaResult};

pub(super) const SOFTWARE_ENCODER: &str = "libopenh264";
const HARDWARE_ENCODERS: &[&str] = &["h264_qsv", "h264_nvenc", "h264_amf"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncoderSelection {
    pub primary: String,
    pub fallback: Option<String>,
}

/// Selects a compiled H.264 encoder. `auto` prefers QSV, NVENC, then AMF and
/// always keeps the LGPL-compatible `libopenh264` encoder as the runtime fallback.
///
/// # Errors
///
/// Returns an error when the requested encoder is not in the strict allowlist.
pub fn select_video_encoder(
    requested: &str,
    available_encoders: &[String],
) -> MediaResult<EncoderSelection> {
    let normalized = requested.trim().to_ascii_lowercase();
    if normalized.is_empty() || normalized == "auto" {
        let primary = HARDWARE_ENCODERS
            .iter()
            .find(|candidate| available_encoders.iter().any(|item| item == **candidate))
            .copied()
            .unwrap_or(SOFTWARE_ENCODER);
        return Ok(EncoderSelection {
            primary: primary.to_owned(),
            fallback: (primary != SOFTWARE_ENCODER).then(|| SOFTWARE_ENCODER.to_owned()),
        });
    }
    let encoder = validated_encoder(&normalized)?;
    Ok(EncoderSelection {
        primary: encoder.to_owned(),
        fallback: HARDWARE_ENCODERS
            .contains(&encoder)
            .then(|| SOFTWARE_ENCODER.to_owned()),
    })
}

pub(super) fn validated_encoder(value: &str) -> MediaResult<&'static str> {
    match value.trim().to_ascii_lowercase().as_str() {
        "libopenh264" => Ok("libopenh264"),
        "h264_mf" => Ok("h264_mf"),
        "h264_nvenc" => Ok("h264_nvenc"),
        "hevc_nvenc" => Ok("hevc_nvenc"),
        "h264_amf" => Ok("h264_amf"),
        "h264_qsv" => Ok("h264_qsv"),
        _ => Err(MediaError::InvalidInput(format!(
            "unsupported encoder: {value}"
        ))),
    }
}

const fn quality_to_quantizer(quality: u8) -> u8 {
    let quality = if quality > 100 { 100 } else { quality };
    35 - (quality / 4)
}

pub(super) fn encoder_quality_args(encoder: &str, quality: u8) -> Vec<OsString> {
    let value = quality_to_quantizer(quality).to_string();
    match encoder {
        "h264_nvenc" | "hevc_nvenc" => vec![OsString::from("-cq:v"), OsString::from(value)],
        "h264_qsv" => vec![OsString::from("-global_quality"), OsString::from(value)],
        "h264_amf" => vec![
            OsString::from("-qp_i"),
            OsString::from(&value),
            OsString::from("-qp_p"),
            OsString::from(value),
        ],
        "h264_mf" => vec![
            OsString::from("-rate_control"),
            OsString::from("quality"),
            OsString::from("-quality"),
            OsString::from(quality.min(100).to_string()),
        ],
        // OpenH264 has no CRF option. Bound its actual quantizer instead of
        // assigning the same bitrate to every resolution, FPS and scene.
        // Fixed QP deliberately lets high-detail exports use larger files.
        "libopenh264" => vec![
            OsString::from("-qmin"),
            OsString::from(&value),
            OsString::from("-qmax"),
            OsString::from(value),
        ],
        _ => vec![OsString::from("-crf"), OsString::from(value)],
    }
}
