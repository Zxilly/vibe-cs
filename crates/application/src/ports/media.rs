use std::path::PathBuf;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;
use vibe_cs_cosmetics::{CosmeticInspectionReport, RewriteReport, RewriteRequest};
use vibe_cs_domain::{
    AudioAnalysis, AudioAnalysisOptions, BeatAlignmentDraft, BeatAlignmentRequest, DemoRecord,
    DomainError, ExportJob, RecordingJob, RecordingRequest,
};

#[derive(Debug, Clone, PartialEq)]
pub struct CosmeticRewriteOutput {
    pub demo: DemoRecord,
    pub report: RewriteReport,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[ts(export)]
pub struct CosmeticCatalogItemDto {
    pub item_definition_index: u16,
    pub internal_name: String,
    pub display_name: String,
    pub category: String,
    pub base_image_available: bool,
    pub paint_kit_ids: Vec<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[ts(export)]
pub struct CosmeticPaintKitDto {
    pub id: u32,
    pub internal_name: String,
    pub display_name: String,
    pub wear_min: f32,
    pub wear_max: f32,
    pub compatible_item_definition_indices: Vec<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[ts(export)]
pub struct CosmeticCatalogDto {
    pub items: Vec<CosmeticCatalogItemDto>,
    pub paint_kits: Vec<CosmeticPaintKitDto>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CosmeticImageOutput {
    pub mime_type: String,
    pub bytes: Vec<u8>,
}

#[async_trait]
pub trait CosmeticsPort: Send + Sync + std::fmt::Debug {
    async fn catalog(&self) -> Result<CosmeticCatalogDto, DomainError>;
    async fn image(
        &self,
        item_definition_index: u16,
        paint_kit: u32,
    ) -> Result<CosmeticImageOutput, DomainError>;
    async fn inspect(&self, demo: DemoRecord) -> Result<CosmeticInspectionReport, DomainError>;
    async fn rewrite(
        &self,
        demo: DemoRecord,
        request: RewriteRequest,
    ) -> Result<CosmeticRewriteOutput, DomainError>;
}

#[derive(Debug, Default)]
pub struct DisabledCosmeticsPort;

#[async_trait]
impl CosmeticsPort for DisabledCosmeticsPort {
    async fn catalog(&self) -> Result<CosmeticCatalogDto, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "cosmetic catalog adapter".to_owned(),
        ))
    }

    async fn image(
        &self,
        _item_definition_index: u16,
        _paint_kit: u32,
    ) -> Result<CosmeticImageOutput, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "cosmetic catalog adapter".to_owned(),
        ))
    }

    async fn inspect(&self, _demo: DemoRecord) -> Result<CosmeticInspectionReport, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "cosmetic inspection adapter".to_owned(),
        ))
    }

    async fn rewrite(
        &self,
        _demo: DemoRecord,
        _request: RewriteRequest,
    ) -> Result<CosmeticRewriteOutput, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "cosmetic rewrite adapter".to_owned(),
        ))
    }
}

#[async_trait]
pub trait RecordingPort: Send + Sync + std::fmt::Debug {
    /// Validates an executable recording plan against current authoritative
    /// Demo, analysis, configuration, and backend capability evidence.
    ///
    /// This check is read-only with respect to recording jobs and must not
    /// launch the game or capture runtime. Execution revalidates independently.
    async fn preflight(&self, items: &[RecordingRequest]) -> Result<(), DomainError>;
    /// Starts a job and durably registers its current state before returning.
    ///
    /// The application layer treats this method as the single persistence owner
    /// for the start transition; implementations must not return a successful
    /// job that cannot immediately be retrieved from durable storage.
    async fn execute(&self, job: RecordingJob) -> Result<RecordingJob, DomainError>;
    async fn cancel(&self, job: RecordingJob) -> Result<RecordingJob, DomainError>;
}

#[derive(Debug, Default)]
pub struct DisabledRecordingPort;

#[async_trait]
impl RecordingPort for DisabledRecordingPort {
    async fn preflight(&self, _items: &[RecordingRequest]) -> Result<(), DomainError> {
        Err(DomainError::DependencyUnavailable(
            "recording runtime".to_owned(),
        ))
    }

    async fn execute(&self, _job: RecordingJob) -> Result<RecordingJob, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "recording runtime".to_owned(),
        ))
    }

    async fn cancel(&self, _job: RecordingJob) -> Result<RecordingJob, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "recording runtime".to_owned(),
        ))
    }
}

#[async_trait]
pub trait ExportPort: Send + Sync + std::fmt::Debug {
    /// Starts and durably registers an export before returning its active job.
    async fn start(
        &self,
        kind: &str,
        input: crate::PreparedProjectRender,
        options: crate::ProjectRenderOptions,
    ) -> Result<ExportJob, DomainError>;

    /// Persists the cancellation request before signalling the active process.
    async fn cancel(&self, job_id: Uuid) -> Result<ExportJob, DomainError>;

    /// The video encoders this build can actually write with.
    ///
    /// Empty means exporting is unavailable, which is what the disabled adapter
    /// answers. The quick check reports it: a machine that can record but not
    /// encode has a specific problem, and "export failed" at the end of a render
    /// is a bad time to discover it.
    async fn encoders(&self) -> Vec<String>;
}

#[derive(Debug, Default)]
pub struct DisabledExportPort;

#[async_trait]
impl ExportPort for DisabledExportPort {
    async fn start(
        &self,
        kind: &str,
        _input: crate::PreparedProjectRender,
        _options: crate::ProjectRenderOptions,
    ) -> Result<ExportJob, DomainError> {
        Err(DomainError::DependencyUnavailable(format!(
            "{kind} export adapter"
        )))
    }

    async fn cancel(&self, _job_id: Uuid) -> Result<ExportJob, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "export adapter".to_owned(),
        ))
    }

    async fn encoders(&self) -> Vec<String> {
        Vec::new()
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProbedMediaMetadata {
    pub duration_seconds: Option<f64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub has_audio: bool,
    pub timecode_start_seconds: Option<f64>,
    /// Exact frame rate as a reduced rational string — `"60"`, `"30000/1001"`.
    /// A float would make 29.97 and 30 the same number at the precision the UI
    /// prints, and those are different formats.
    pub frame_rate: Option<String>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MediaProxyRequest {
    pub duration_seconds: f64,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub has_audio: bool,
}

#[async_trait]
pub trait MediaPort: Send + Sync + std::fmt::Debug {
    async fn probe(&self, path: PathBuf) -> Result<ProbedMediaMetadata, DomainError>;
    async fn waveform(&self, path: PathBuf, buckets: usize) -> Result<Vec<f32>, DomainError>;

    async fn thumbnail(
        &self,
        _path: PathBuf,
        _time_seconds: f64,
        _maximum_width: u32,
        _maximum_height: u32,
    ) -> Result<Vec<u8>, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "media thumbnail adapter".to_owned(),
        ))
    }

    async fn analyze_audio(
        &self,
        _path: PathBuf,
        _options: AudioAnalysisOptions,
    ) -> Result<AudioAnalysis, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "audio intelligence adapter".to_owned(),
        ))
    }

    async fn align_clips_to_beats(
        &self,
        _request: BeatAlignmentRequest,
    ) -> Result<BeatAlignmentDraft, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "beat alignment adapter".to_owned(),
        ))
    }

    async fn generate_proxy(
        &self,
        _source: PathBuf,
        _output: PathBuf,
        _request: MediaProxyRequest,
    ) -> Result<(), DomainError> {
        Err(DomainError::DependencyUnavailable(
            "media proxy adapter".to_owned(),
        ))
    }

    async fn extract_audio(
        &self,
        _source: PathBuf,
        _output: PathBuf,
        _duration_seconds: f64,
    ) -> Result<(), DomainError> {
        Err(DomainError::DependencyUnavailable(
            "audio extraction adapter".to_owned(),
        ))
    }
}

#[derive(Debug, Default)]
pub struct DisabledMediaPort;

#[async_trait]
impl MediaPort for DisabledMediaPort {
    async fn probe(&self, _path: PathBuf) -> Result<ProbedMediaMetadata, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "media probe adapter".to_owned(),
        ))
    }

    async fn waveform(&self, _path: PathBuf, _buckets: usize) -> Result<Vec<f32>, DomainError> {
        Err(DomainError::DependencyUnavailable(
            "waveform adapter".to_owned(),
        ))
    }
}
