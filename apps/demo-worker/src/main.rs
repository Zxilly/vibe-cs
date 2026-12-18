use std::{
    io::{self, BufReader, BufWriter, Write as _},
    process::ExitCode,
};

use serde::Serialize;
use vibe_cs_demo::{
    DemoEngine, DemoEngineConfig, DemoError, DemoParserBackend, ParseCancellation, extract_replay,
    extract_round_replay, heatmap_from_events,
    worker_protocol::{
        BUFFER_BYTES, REQUEST_BYTES, RESPONSE_BYTES, WorkerFailure, WorkerFailureCode,
        WorkerRequest, WorkerResponse, read_message, write_message,
    },
};
use vibe_cs_domain::{
    HeatPoint, MatchAnalysis, ReplayArtifact, RoundReplayArtifact, TimelineEvent,
};

#[tokio::main]
async fn main() -> ExitCode {
    let response = match read_message(BufReader::new(io::stdin().lock()), REQUEST_BYTES) {
        Ok(request) => {
            let task = tokio::spawn(execute(request));
            match task.await {
                Ok(Ok(result)) => WorkerResponse::Success(result),
                Ok(Err(error)) => WorkerResponse::Failure(error),
                Err(error) => WorkerResponse::Failure(WorkerFailure {
                    code: WorkerFailureCode::InternalError,
                    message: if error.is_panic() {
                        "worker operation panicked".to_owned()
                    } else {
                        "worker operation was cancelled".to_owned()
                    },
                }),
            }
        }
        Err(error) => WorkerResponse::Failure(invalid(format!("invalid worker request: {error}"))),
    };
    let mut output = BufWriter::with_capacity(BUFFER_BYTES, io::stdout().lock());
    match write_message(&mut output, RESPONSE_BYTES, &response).and_then(|()| output.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

#[derive(Serialize)]
#[serde(untagged)]
enum WorkerOutput {
    Analysis(Box<MatchAnalysis>),
    Replay(ReplayArtifact),
    ReplayRound(RoundReplayArtifact),
    Heatmap(Vec<HeatPoint>),
}

async fn execute(request: WorkerRequest) -> Result<WorkerOutput, WorkerFailure> {
    match request {
        WorkerRequest::Analyze { demo_path, demo_id } => {
            if demo_path.trim().is_empty() {
                return Err(invalid("analyze requires a non-empty demo_path"));
            }
            let backend = worker_backend(std::env::var("VIBE_CS_DEMO_BACKEND").ok().as_deref());
            let analysis = DemoEngine::new(DemoEngineConfig {
                backend,
                ..DemoEngineConfig::default()
            })
            .analyze(demo_path, demo_id, ParseCancellation::default())
            .await
            .map_err(|error| demo_failure(&error))?;
            Ok(WorkerOutput::Analysis(Box::new(analysis)))
        }
        WorkerRequest::Replay { demo_path, request } => {
            if demo_path.trim().is_empty() {
                return Err(invalid("replay requires a non-empty demo_path"));
            }
            let replay = extract_replay(demo_path, &request, &ParseCancellation::default())
                .map_err(|error| demo_failure(&error))?;
            Ok(WorkerOutput::Replay(replay))
        }
        WorkerRequest::ReplayRound { demo_path, request } => {
            if demo_path.trim().is_empty() {
                return Err(invalid("replay_round requires a non-empty demo_path"));
            }
            let replay = extract_round_replay(demo_path, &request, &ParseCancellation::default())
                .map_err(|error| demo_failure(&error))?;
            Ok(WorkerOutput::ReplayRound(replay))
        }
        WorkerRequest::Heatmap { analysis } => {
            let events = analysis_events(*analysis);
            let heatmap = heatmap_from_events(&events).map_err(|error| demo_failure(&error))?;
            Ok(WorkerOutput::Heatmap(heatmap))
        }
    }
}

fn worker_backend(configured: Option<&str>) -> DemoParserBackend {
    DemoParserBackend::from_environment_value(configured)
}

fn analysis_events(analysis: MatchAnalysis) -> Vec<TimelineEvent> {
    analysis
        .rounds
        .into_iter()
        .flat_map(|round| round.events)
        .collect()
}

fn invalid(message: impl Into<String>) -> WorkerFailure {
    WorkerFailure {
        code: WorkerFailureCode::InvalidInput,
        message: message.into(),
    }
}

fn demo_failure(error: &DemoError) -> WorkerFailure {
    let code = match error {
        DemoError::NotFound(_) => WorkerFailureCode::NotFound,
        DemoError::Unavailable { .. } => WorkerFailureCode::DependencyUnavailable,
        DemoError::Cancelled => WorkerFailureCode::Cancelled,
        DemoError::EventLimitExceeded { .. } | DemoError::ParserResourceLimit { .. } => {
            WorkerFailureCode::ResourceLimit
        }
        DemoError::ParserPanicked | DemoError::Join(_) | DemoError::Io { .. } => {
            WorkerFailureCode::InternalError
        }
        _ => WorkerFailureCode::ParseError,
    };
    WorkerFailure {
        code,
        message: error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use uuid::Uuid;

    fn decode_request(value: &serde_json::Value) -> std::io::Result<WorkerRequest> {
        let mut bytes = Vec::new();
        write_message(&mut bytes, REQUEST_BYTES, value)?;
        read_message(bytes.as_slice(), REQUEST_BYTES)
    }

    #[test]
    fn request_shape_requires_exact_operation_payloads() {
        assert!(
            decode_request(&serde_json::json!({"analyze": {"demo_id": Uuid::new_v4()}})).is_err()
        );
        assert!(decode_request(&serde_json::json!({"replay": {}})).is_err());
        assert!(
            decode_request(&serde_json::json!({"heatmap": {"analysis": null,"unexpected": true}}))
                .is_err()
        );
    }

    #[test]
    fn parser_resource_limits_have_a_stable_worker_code() {
        let failure = demo_failure(&DemoError::ParserResourceLimit {
            resource: "game events".to_owned(),
            limit: 10,
            actual: 11,
        });

        assert_eq!(failure.code, WorkerFailureCode::ResourceLimit);
        assert_eq!(
            serde_json::to_value(failure.code).unwrap(),
            "resource_limit"
        );
        assert!(
            failure
                .message
                .starts_with("demo parser resource limit exceeded")
        );
        assert!(!failure.message.starts_with("demo parser failed:"));
    }

    #[test]
    fn isolated_worker_defaults_fast_and_allows_only_an_explicit_cooperative_override() {
        assert_eq!(worker_backend(None), DemoParserBackend::Fast);
        assert_eq!(
            worker_backend(Some("cooperative")),
            DemoParserBackend::Cooperative
        );
        assert_eq!(worker_backend(Some("unknown")), DemoParserBackend::Fast);
        assert_eq!(worker_backend(Some("fast")), DemoParserBackend::Fast);
    }

    #[test]
    fn worker_rejects_analysis_without_current_total_tick_field() {
        let mut analysis = serde_json::to_value(MatchAnalysis {
            demo_id: Uuid::nil(),
            map_name: "de_mirage".to_owned(),
            tick_rate: 64.0,
            duration_seconds: 120.0,
            verified_total_ticks: None,
            timeline_events: std::collections::BTreeMap::new(),
            teams: Vec::new(),
            players: Vec::new(),
            rounds: Vec::new(),
            highlights: Vec::new(),
        })
        .expect("current analysis JSON");
        analysis
            .as_object_mut()
            .expect("analysis is an object")
            .remove("verified_total_ticks");
        let request = decode_request(&serde_json::json!({ "heatmap": { "analysis": analysis } }));
        assert!(request.is_err());
    }

    #[test]
    fn worker_request_preserves_parser_observed_spectator_slot() {
        let analysis = MatchAnalysis {
            demo_id: Uuid::nil(),
            map_name: "de_mirage".to_owned(),
            tick_rate: 64.0,
            duration_seconds: 120.0,
            verified_total_ticks: None,
            timeline_events: std::collections::BTreeMap::new(),
            teams: Vec::new(),
            players: vec![vibe_cs_domain::PlayerStats {
                steam_id: "76561198000000001".to_owned(),
                spectator_slot: Some(8),
                name: "Player One".to_owned(),
                team: "T".to_owned(),
                kills: 1,
                deaths: 0,
                assists: 0,
                headshots: 1,
                damage: 100,
                adr: 100.0,
                kill_death_ratio: 1.0,
                score: 2,
            }],
            rounds: Vec::new(),
            highlights: Vec::new(),
        };
        let request = decode_request(&serde_json::json!({ "heatmap": { "analysis": analysis } }))
            .expect("worker request with spectator slot");

        let WorkerRequest::Heatmap { analysis } = request else {
            panic!("expected heatmap request");
        };
        assert_eq!(analysis.players[0].spectator_slot, Some(8));
    }

    #[test]
    #[ignore = "set VIBE_WORKER_BENCH_REPLAY to a compact whole-replay JSON capture"]
    fn compare_real_replay_worker_encodings() {
        use std::time::Instant;

        let path = std::env::var_os("VIBE_WORKER_BENCH_REPLAY").expect("replay artifact");
        let source = fs::read(path).expect("read compact replay");
        let replay: ReplayArtifact = serde_json::from_slice(&source).expect("parse compact replay");
        drop(source);
        let count = replay.frames.len();
        let message = WorkerResponse::Success(replay);

        let start = Instant::now();
        let json = serde_json::to_vec(&message).unwrap();
        let json_write = start.elapsed();
        let start = Instant::now();
        let parsed: WorkerResponse<ReplayArtifact> = serde_json::from_slice(&json).unwrap();
        let json_read = start.elapsed();
        let WorkerResponse::Success(json_replay) = parsed else {
            panic!("expected replay");
        };
        assert_eq!(json_replay.frames.len(), count);
        drop(json_replay);
        let json_size = json.len();
        drop(json);

        let start = Instant::now();
        let mut msgpack = Vec::new();
        write_message(&mut msgpack, RESPONSE_BYTES, &message).unwrap();
        let msgpack_write = start.elapsed();
        let start = Instant::now();
        let parsed: WorkerResponse<ReplayArtifact> =
            read_message(msgpack.as_slice(), RESPONSE_BYTES).unwrap();
        let msgpack_read = start.elapsed();
        let (WorkerResponse::Success(source), WorkerResponse::Success(parsed)) = (message, parsed)
        else {
            panic!("expected replay");
        };
        assert!(
            source == parsed,
            "all replay evidence round-trips through the new protocol"
        );
        eprintln!(
            "{count} frames, JSON: {json_size} bytes, {json_write:?} encode, {json_read:?} decode. MessagePack: {} bytes, {msgpack_write:?} encode, {msgpack_read:?} decode",
            msgpack.len()
        );
    }
}
