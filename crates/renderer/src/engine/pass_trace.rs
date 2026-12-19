//! Optional, low-overhead frame/pass trace for comparing the native renderer with CS2 captures.
//!
//! Set `VIBE_CS_PASS_TRACE` to a JSONL file before starting the renderer. The trace records one
//! line per encoded frame with the exact viewport dimensions, sample count, replay tick, camera
//! matrices and the high-level pass boundaries. It deliberately does not add GPU readbacks or
//! change the render graph, so it can be enabled during a capture run without perturbing pixels.

use std::{
    fs::OpenOptions,
    io::Write,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::Serialize;

#[derive(Debug, Serialize)]
struct TraceFrame {
    sequence: u64,
    unix_ms: u128,
    viewport_id: String,
    map: Option<String>,
    tick: f64,
    tick_rate: f64,
    render_size: [u32; 2],
    output_size: [u32; 2],
    samples: u32,
    camera_mode: String,
    eye: [f32; 3],
    forward: [f32; 3],
    up: [f32; 3],
    fov_y_rad: f32,
    view: [f32; 16],
    projection: [f32; 16],
    view_projection: [f32; 16],
    passes: Vec<String>,
}

#[derive(Debug, Default)]
pub(super) struct PassTrace {
    path: Option<PathBuf>,
    sequence: u64,
    frame: Option<TraceFrame>,
    disabled_after_error: bool,
    skip_next: bool,
}

pub(super) struct FrameInput<'a> {
    pub(super) viewport_id: &'a str,
    pub(super) map: Option<&'a str>,
    pub(super) tick: f64,
    pub(super) tick_rate: f64,
    pub(super) render_size: [u32; 2],
    pub(super) output_size: [u32; 2],
    pub(super) samples: u32,
    pub(super) camera_mode: String,
    pub(super) cam: &'a crate::camera::CameraMatrices,
}

impl PassTrace {
    pub(super) fn from_env() -> Self {
        let Some(path) = std::env::var_os("VIBE_CS_PASS_TRACE").map(PathBuf::from) else {
            return Self::default();
        };
        Self::from_path(path)
    }

    fn from_path(path: PathBuf) -> Self {
        // A trace is a capture artifact, so every renderer process must start a
        // fresh JSONL document. Appending to a previous run silently mixes ticks,
        // camera poses and pass lists and makes an otherwise valid comparison
        // impossible to audit.
        let initialized = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| {
                OpenOptions::new()
                    .create(true)
                    .write(true)
                    .truncate(true)
                    .open(&path)
                    .map(|_| ())
            });
        if let Err(error) = initialized {
            tracing::warn!(path = %path.display(), %error, "disabling native renderer pass trace after initialization failure");
            return Self {
                disabled_after_error: true,
                ..Self::default()
            };
        }
        tracing::info!(path = %path.display(), "native renderer pass trace enabled");
        Self {
            path: Some(path),
            ..Self::default()
        }
    }

    pub(super) fn begin_frame(&mut self, input: FrameInput<'_>) {
        if self.path.is_none() || self.disabled_after_error {
            return;
        }
        if self.skip_next {
            self.skip_next = false;
            return;
        }
        self.sequence = self.sequence.wrapping_add(1);
        self.frame = Some(TraceFrame {
            sequence: self.sequence,
            unix_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_millis()),
            viewport_id: input.viewport_id.to_owned(),
            map: input.map.map(str::to_owned),
            tick: input.tick,
            tick_rate: input.tick_rate,
            render_size: input.render_size,
            output_size: input.output_size,
            samples: input.samples,
            camera_mode: input.camera_mode,
            eye: input.cam.eye.to_array(),
            forward: input.cam.forward.to_array(),
            up: input.cam.up.to_array(),
            fov_y_rad: input.cam.fov_y_rad,
            view: input.cam.view.to_cols_array(),
            projection: input.cam.proj.to_cols_array(),
            view_projection: input.cam.view_proj.to_cols_array(),
            passes: Vec::new(),
        });
    }

    pub(super) fn skip_next_frame(&mut self) {
        self.skip_next = true;
    }

    pub(super) fn mark(&mut self, label: &'static str) {
        if let Some(frame) = self.frame.as_mut() {
            frame.passes.push(label.to_owned());
        }
    }

    pub(super) fn finish_frame(&mut self) {
        let Some(frame) = self.frame.take() else {
            return;
        };
        let Some(path) = &self.path else {
            return;
        };
        let Ok(mut line) = serde_json::to_vec(&frame) else {
            self.disabled_after_error = true;
            tracing::warn!("failed to serialize native renderer pass trace");
            return;
        };
        line.push(b'\n');
        let result = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| {
                OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                    .and_then(|mut file| file.write_all(&line))
            });
        if let Err(error) = result {
            self.disabled_after_error = true;
            tracing::warn!(path = %path.display(), %error, "disabling native renderer pass trace after write failure");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::PassTrace;

    #[test]
    fn opening_a_trace_starts_a_fresh_document() {
        let root = std::env::temp_dir().join(format!(
            "vibe-cs-pass-trace-{}",
            std::process::id(),
        ));
        let path = root.join("nested/trace.jsonl");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"{\"stale\":true}\n").unwrap();

        let trace = PassTrace::from_path(path.clone());

        assert!(trace.path.is_some());
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
        std::fs::remove_dir_all(root).unwrap();
    }
}
