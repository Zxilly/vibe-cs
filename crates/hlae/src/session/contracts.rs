use std::{
    fmt,
    path::{Path, PathBuf},
};

use super::{
    HLAE_SESSION_MAX_TICK, HLAE_SESSION_MAX_TOKEN_BYTES, HLAE_SESSION_MIN_TOKEN_BYTES,
    HlaeSessionProtocolError,
    paths::{canonical_directory, canonical_file},
};

#[derive(Clone, PartialEq, Eq)]
pub struct SessionToken(Box<[u8]>);

impl SessionToken {
    /// Creates a fresh 256-bit token from the operating-system CSPRNG.
    ///
    /// # Errors
    ///
    /// Returns an error when the operating system cannot provide secure
    /// randomness.
    pub fn generate() -> Result<Self, HlaeSessionProtocolError> {
        let mut bytes = [0_u8; 32];
        getrandom::fill(&mut bytes).map_err(HlaeSessionProtocolError::TokenGeneration)?;
        Self::try_from_bytes(&bytes)
    }

    /// Constructs a token from opaque trusted bytes.
    ///
    /// # Errors
    ///
    /// Returns an error when the byte length is outside protocol bounds.
    pub fn try_from_bytes(bytes: &[u8]) -> Result<Self, HlaeSessionProtocolError> {
        if bytes.len() < HLAE_SESSION_MIN_TOKEN_BYTES {
            return Err(HlaeSessionProtocolError::TokenTooShort {
                actual: bytes.len(),
                minimum: HLAE_SESSION_MIN_TOKEN_BYTES,
            });
        }
        if bytes.len() > HLAE_SESSION_MAX_TOKEN_BYTES {
            return Err(HlaeSessionProtocolError::TokenTooLong {
                actual: bytes.len(),
                maximum: HLAE_SESSION_MAX_TOKEN_BYTES,
            });
        }
        Ok(Self(bytes.into()))
    }

    pub(crate) fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub(crate) fn as_hex(&self) -> String {
        hex::encode(&self.0)
    }
}

impl fmt::Debug for SessionToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SessionToken")
            .field("bytes", &"[REDACTED]")
            .field("length", &self.0.len())
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedCapturePaths {
    pub(super) demo: PathBuf,
    pub(super) managed_output_root: PathBuf,
    pub(super) output_directory: PathBuf,
}

impl ValidatedCapturePaths {
    /// Binds canonical existing paths to one managed capture session.
    ///
    /// # Errors
    ///
    /// Returns an error for missing or wrong-kind paths, a non-demo file, or
    /// an output directory outside the managed root.
    pub fn verify(
        demo: impl AsRef<Path>,
        managed_output_root: impl AsRef<Path>,
        output_directory: impl AsRef<Path>,
    ) -> Result<Self, HlaeSessionProtocolError> {
        let demo = canonical_file(demo.as_ref(), "demo")?;
        if !demo
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("dem"))
        {
            return Err(HlaeSessionProtocolError::InvalidPath(
                "demo must use the .dem extension".into(),
            ));
        }
        let managed_output_root = canonical_directory(managed_output_root.as_ref(), "root")?;
        let output_directory = canonical_directory(output_directory.as_ref(), "output")?;
        if output_directory == managed_output_root
            || !output_directory.starts_with(&managed_output_root)
        {
            return Err(HlaeSessionProtocolError::InvalidPath(
                "output directory must be a strict descendant of the managed root".into(),
            ));
        }
        Ok(Self {
            demo,
            managed_output_root,
            output_directory,
        })
    }
}

/// Host-verified demo and capture timing limits shared by the session and the
/// generated fixed bridge. The bridge reports observations; this contract is
/// the authority that accepts or rejects them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureTickContract {
    verified_total_ticks: u32,
    seek_target_tick: u32,
    capture_start_tick: u32,
    capture_end_tick: u32,
    max_start_overshoot_ticks: u32,
    max_end_overshoot_ticks: u32,
}

/// Parser-backed identity expected throughout a player-POV capture. The bridge
/// independently reads the active observer target from the HLAE entity API
/// before capture and again when capture stops; it never derives this value
/// from a player name or slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureObserverContract {
    steam_id64: u64,
    spectator_slot: u8,
}

impl CaptureObserverContract {
    /// Binds one canonical 17-digit `SteamID64` and parser-backed CS2
    /// spectator slot as the required POV target.
    ///
    /// # Errors
    ///
    /// Returns an error for a non-canonical or zero identifier, or for a slot
    /// outside the CS2 player-controller range.
    pub fn try_new(steam_id64: &str, spectator_slot: u8) -> Result<Self, HlaeSessionProtocolError> {
        if steam_id64.len() != 17 || !steam_id64.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(HlaeSessionProtocolError::InvalidObserverEvidence);
        }
        let steam_id64 = steam_id64
            .parse::<u64>()
            .map_err(|_| HlaeSessionProtocolError::InvalidObserverEvidence)?;
        if steam_id64 == 0 || !(1..=64).contains(&spectator_slot) {
            return Err(HlaeSessionProtocolError::InvalidObserverEvidence);
        }
        Ok(Self {
            steam_id64,
            spectator_slot,
        })
    }

    #[must_use]
    pub const fn steam_id64(self) -> u64 {
        self.steam_id64
    }

    #[must_use]
    pub const fn spectator_slot(self) -> u8 {
        self.spectator_slot
    }
}

/// HLAE entity evidence captured before recording and revalidated when the
/// bounded capture stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObservedPlayerPov {
    pub(super) steam_id64: u64,
    pub(super) observer_mode: u8,
    pub(super) verified_before_capture_tick: u32,
    pub(super) verified_at_capture_stop_tick: Option<u32>,
}

impl ObservedPlayerPov {
    #[must_use]
    pub const fn steam_id64(self) -> u64 {
        self.steam_id64
    }

    /// Raw Source 2 observer mode reported by HLAE. Player-POV sessions accept
    /// only [`super::CS2_OBSERVER_MODE_IN_EYE`].
    #[must_use]
    pub const fn observer_mode(self) -> u8 {
        self.observer_mode
    }

    #[must_use]
    pub const fn verified_before_capture_tick(self) -> u32 {
        self.verified_before_capture_tick
    }

    #[must_use]
    pub const fn verified_at_capture_stop_tick(self) -> Option<u32> {
        self.verified_at_capture_stop_tick
    }
}

impl CaptureTickContract {
    /// Creates a bounded contract. Overshoot windows must themselves remain
    /// inside the parser-verified demo range.
    ///
    /// # Errors
    ///
    /// Returns an error for reversed, overflowing, or out-of-demo tick ranges.
    pub fn try_new(
        verified_total_ticks: u32,
        seek_target_tick: u32,
        capture_start_tick: u32,
        capture_end_tick: u32,
        max_start_overshoot_ticks: u32,
        max_end_overshoot_ticks: u32,
    ) -> Result<Self, HlaeSessionProtocolError> {
        let start_limit = capture_start_tick.checked_add(max_start_overshoot_ticks);
        let end_limit = capture_end_tick.checked_add(max_end_overshoot_ticks);
        if verified_total_ticks == 0
            || verified_total_ticks > HLAE_SESSION_MAX_TICK
            || seek_target_tick > capture_start_tick
            || capture_start_tick >= capture_end_tick
            || capture_end_tick > verified_total_ticks
            || start_limit.is_none_or(|limit| limit > verified_total_ticks)
            || end_limit.is_none_or(|limit| limit > verified_total_ticks)
        {
            return Err(HlaeSessionProtocolError::InvalidTickContract);
        }
        Ok(Self {
            verified_total_ticks,
            seek_target_tick,
            capture_start_tick,
            capture_end_tick,
            max_start_overshoot_ticks,
            max_end_overshoot_ticks,
        })
    }

    #[must_use]
    pub const fn verified_total_ticks(self) -> u32 {
        self.verified_total_ticks
    }

    #[must_use]
    pub const fn seek_target_tick(self) -> u32 {
        self.seek_target_tick
    }

    #[must_use]
    pub const fn capture_start_tick(self) -> u32 {
        self.capture_start_tick
    }

    #[must_use]
    pub const fn capture_end_tick(self) -> u32 {
        self.capture_end_tick
    }

    #[must_use]
    pub const fn max_start_overshoot_ticks(self) -> u32 {
        self.max_start_overshoot_ticks
    }

    #[must_use]
    pub const fn max_end_overshoot_ticks(self) -> u32 {
        self.max_end_overshoot_ticks
    }

    pub(super) fn seek_completion_is_bounded(self, tick: u32) -> bool {
        tick >= self.seek_target_tick
            && tick <= self.seek_target_tick + self.max_start_overshoot_ticks
    }

    pub(super) fn capture_start_is_bounded(self, tick: u32) -> bool {
        tick >= self.capture_start_tick
            && tick <= self.capture_start_tick + self.max_start_overshoot_ticks
    }

    pub(super) fn capture_end_is_bounded(self, tick: u32) -> bool {
        tick >= self.capture_end_tick
            && tick <= self.capture_end_tick + self.max_end_overshoot_ticks
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObservedCaptureSpan {
    pub(super) start_tick: u32,
    pub(super) end_tick: u32,
}

impl ObservedCaptureSpan {
    #[must_use]
    pub const fn start_tick(self) -> u32 {
        self.start_tick
    }

    #[must_use]
    pub const fn end_tick(self) -> u32 {
        self.end_tick
    }
}
