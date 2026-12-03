//! The integrity-pinned desktop process and Demo Worker exchange one bounded,
//! typed `MessagePack` request and response per task.
use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use uuid::Uuid;
use vibe_cs_domain::{MatchAnalysis, ReplayRequest, RoundReplayRequest};

const HEADER: &[u8; 5] = b"VCMP\x03";
pub const REQUEST_BYTES: u64 = 8 * 1024 * 1024;
pub const RESPONSE_BYTES: u64 = 512 * 1024 * 1024;
pub const BUFFER_BYTES: usize = 256 * 1024;

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkerRequest {
    Analyze {
        demo_path: String,
        demo_id: Uuid,
    },
    Replay {
        demo_path: String,
        request: Box<ReplayRequest>,
    },
    ReplayRound {
        demo_path: String,
        request: Box<RoundReplayRequest>,
    },
    Heatmap {
        analysis: Box<MatchAnalysis>,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerResponse<T> {
    Success(T),
    Failure(WorkerFailure),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerFailureCode {
    InvalidInput,
    NotFound,
    DependencyUnavailable,
    Cancelled,
    ResourceLimit,
    ParseError,
    InternalError,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerFailure {
    pub code: WorkerFailureCode,
    pub message: String,
}

struct LimitedWriter<W> {
    inner: W,
    remaining: u64,
}

impl<W: Write> Write for LimitedWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() as u64 > self.remaining {
            return Err(io::Error::other("worker message exceeds its size limit"));
        }
        let written = self.inner.write(bytes)?;
        self.remaining -= written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Encode directly to the destination, without materializing an intermediate value tree.
///
/// # Errors
/// Returns an error on serialization failure, an output limit or an I/O error.
pub fn write_message(output: impl Write, limit: u64, message: &impl Serialize) -> io::Result<()> {
    let mut output = LimitedWriter {
        inner: output,
        remaining: limit,
    };
    output.write_all(HEADER)?;
    let mut encoder = rmp_serde::Serializer::new(&mut output)
        .with_struct_map()
        .with_human_readable();
    message.serialize(&mut encoder).map_err(io::Error::other)
}

/// Decode exactly one document within the endpoint's byte and nesting bounds.
///
/// # Errors
/// Returns an error on format mismatch, invalid data, trailing data or an I/O error.
pub fn read_message<T: DeserializeOwned>(input: impl Read, limit: u64) -> io::Result<T> {
    let mut input = input.take(limit);
    let mut header = [0; HEADER.len()];
    input.read_exact(&mut header)?;
    if &header != HEADER {
        return Err(io::Error::other("unknown worker message format"));
    }
    let mut decoder = rmp_serde::Deserializer::new(&mut input).with_human_readable();
    decoder.set_max_depth(128);
    let message = T::deserialize(&mut decoder).map_err(io::Error::other)?;
    let mut trailing = [0; 1];
    if input.into_inner().read(&mut trailing)? != 0 {
        return Err(io::Error::other("trailing worker message bytes"));
    }
    Ok(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_envelope_is_bounded_and_rejects_trailing_or_old_payloads() {
        let message = WorkerResponse::Success(vec![1_u32, 24]);
        let mut bytes = Vec::new();
        write_message(&mut bytes, 128, &message).unwrap();
        let decoded =
            read_message::<WorkerResponse<Vec<u32>>>(&bytes[..], bytes.len() as u64).unwrap();
        assert!(matches!(decoded, WorkerResponse::Success(values) if values == [1, 24]));
        let size = bytes.len() as u64;
        assert!(write_message(Vec::new(), size - 1, &message).is_err());
        assert!(read_message::<WorkerResponse<Vec<u32>>>(&bytes[..], size - 1).is_err());
        let mut old = bytes.clone();
        old[4] = 2;
        assert!(read_message::<WorkerResponse<Vec<u32>>>(&old[..], size).is_err());
        bytes.push(0);
        assert!(read_message::<WorkerResponse<Vec<u32>>>(&bytes[..], 128).is_err());
        assert!(
            read_message::<WorkerResponse<Vec<u32>>>(&b"{\"status\":\"success\"}"[..], 128)
                .is_err()
        );
    }
}
