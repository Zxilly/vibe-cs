mod encoder;
mod pipeline_and_launch;
mod stability;

use std::path::Path;

#[cfg(unix)]
pub(super) fn create_directory_link(original: &Path, link: &Path) {
    std::os::unix::fs::symlink(original, link).expect("directory symlink");
}

#[cfg(windows)]
pub(super) fn create_directory_link(original: &Path, link: &Path) {
    let output = std::process::Command::new("cmd")
        .args([
            "/d",
            "/c",
            "mklink",
            "/J",
            &link.to_string_lossy(),
            &original.to_string_lossy(),
        ])
        .output()
        .expect("create directory junction");
    assert!(
        output.status.success(),
        "unable to create test junction: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

pub(super) fn write_test_tga(path: &Path, width: u16, height: u16) {
    let mut bytes = vec![0_u8; 18];
    bytes[2] = 2;
    bytes[12..14].copy_from_slice(&width.to_le_bytes());
    bytes[14..16].copy_from_slice(&height.to_le_bytes());
    bytes[16] = 24;
    bytes[17] = 0x20;
    bytes.resize(18 + usize::from(width) * usize::from(height) * 3, 0x40);
    std::fs::write(path, bytes).expect("test TGA");
}

#[cfg(windows)]
pub(super) fn write_test_pcm_wav(path: &Path, sample_frame_count: u32) {
    const CHANNEL_COUNT: u16 = 2;
    const SAMPLE_RATE: u32 = 48_000;
    const BITS_PER_SAMPLE: u16 = 16;
    let block_align = CHANNEL_COUNT * (BITS_PER_SAMPLE / 8);
    let data_bytes = sample_frame_count * u32::from(block_align);
    let mut bytes = Vec::with_capacity(44 + data_bytes as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16_u32.to_le_bytes());
    bytes.extend_from_slice(&1_u16.to_le_bytes());
    bytes.extend_from_slice(&CHANNEL_COUNT.to_le_bytes());
    bytes.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    bytes.extend_from_slice(&(SAMPLE_RATE * u32::from(block_align)).to_le_bytes());
    bytes.extend_from_slice(&block_align.to_le_bytes());
    bytes.extend_from_slice(&BITS_PER_SAMPLE.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_bytes.to_le_bytes());
    bytes.resize(44 + data_bytes as usize, 0);
    std::fs::write(path, bytes).expect("test PCM WAV");
}
