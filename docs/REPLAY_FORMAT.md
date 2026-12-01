# ARPL v3 · dense replay

ARPL v3 is the only whole-match replay wire format. The application writer is
`crates/application/src/replay_binary.rs`; the browser reader is
`apps/web/src/data/replayBinary.ts`. Versions 1 and 2 are rejected, with no conversion path.
`GET /api/demos/{id}/replay.bin` reads the current Demo projection;
`GET /api/analysis-runs/{id}/replay.bin` reads the exact completed producer used
by camera planning and preview. Both use the same extraction/cache and ARPL
writer/reader. The separate RRPL contract retains rich per-round Agent evidence
(including economy and equipment); it is not a second viewport frame format.

## Source and sampling

`ReplayRequest::from_analysis` selects canonical player identities, round and
highlight bounds, event ticks and utility events. It omits statistics and embedded
analysis projections so the isolated worker request stays small. Extraction reads
the original Demo, verifies its analyzed size, SHA-256 and header tick metadata,
then samples player entities every 16 ticks and every 8 ticks inside highlights.
Event ticks and range endpoints are also requested. Missing packet ticks align to
the nearest actual packet within the requested bounds, at most 16 ticks away;
ties choose the earlier packet and duplicates collapse. Larger holes fail explicitly.

Round sampling extends through the same capturable tail used by recording:
the next RoundStart minus one tick, or the verified Demo end for the final round.
The statistical RoundEnd often occurs at the winning kill and must not truncate
preview handles or post-kill footage. The cache key generation is `replay-cache-v4`
(v3 added the round tails, v4 the player looks, crouch and inferno flames), so
earlier caches cannot satisfy this request.

Whole-match and selected-round extraction share the player snapshot reader,
including pitch. A separate bounded grenade pass is necessary because the vendored
parser's projectile collection does not also collect player rows. Flying identity
contains both entity slot and wire serial, so slot reuse cannot join two flights.
Effect events provide smoke/fire lifetimes and bomb state. Approximate smoke
circles are presentation aids, not reconstructed smoke volume.

The snapshot reader also records, per sample, the game side (`team_num` 2/3), the
agent item definition (`m_nPawnCharacterDefIndex`, null for 0/65535), the crouch
amount (`m_flDuckAmount`, required, 0–1), the active weapon's item definition and
its paint (kit, integer seed = floor of the float attribute, wear; null without a
kit). The same grenade pass emits one row per burning `CInferno` flame (vendored
parser patch 20); each `inferno` effect carries the flames of its `inferno_startburn`
entity at that frame's tick. Flame lists match source2-demo exactly on the m1/m2
real demos.

## Envelope

All fixed-width numbers are little endian. The 16-byte header contains:

| Offset | Type | Value |
|---|---|---|
| 0 | 4 bytes | `ARPL` |
| 4 | u16 | version 3 |
| 6 | u16 | flags 1: zlib |
| 8 | u32 | exact inflated payload length |
| 12 | u32 | CRC32 of inflated payload |

The remaining bytes are one zlib stream. Both compressed and inflated data are
bounded to 128 MiB. Readers reject truncation, trailing bytes, wrong lengths and CRC.

## Payload

1. Cache metadata: u32 JSON byte count, then UTF-8 JSON (at most 64 KiB).
2. Fidelity metadata: the same JSON framing.
3. Shared strings: u16 count, then each string as u16 byte count + UTF-8 bytes.
   At most 16,384 unique strings, each at most 512 bytes.
4. Roster: u16 count, then `(u16 id index, u16 name index, u8 team)`.
   Team 0 is A, 1 is B. At most 64 unique identities; names and teams stay stable.
5. Looks: u16 count (at most 16,384), then per look `u8 side` (0 null, 1 T, 2 CT),
   `u16 character`, `u16 weapon item` (`0xffff` null), `u8 painted`, and when
   painted `u32 kit` (non-zero), `u32 seed`, `f32 wear` (0–1). Equal looks share
   one entry.
6. Frames: u32 count, followed by the records below.

An optional string index is `0xffff` for null. Other indices must reference the
string table. Frame ticks strictly increase and match the fidelity start/end ticks.
At most 100,000 frames, 1,000,000 player records and 1,000,000 projectile records
are accepted across a stream.

### Frame

- u32 tick; u8 player count.
- For each player: u8 roster index; XYZ coordinate deltas; i16 yaw; i16 pitch;
  u8 health; u8 armor; u8 alive; u16 weapon index; u16 input mask; u16 look index;
  u8 crouch amount in 1/255 steps.
- u16 projectile count (at most 512 in one frame).
- For each projectile: u16 id index; u16 kind index; optional u16 owner index;
  u8 flags; XYZ deltas; f32 radius; u32 start tick; u32 end tick; u8 flame count
  (at most 64, non-zero only for `inferno` effects), then each flame's XYZ deltas
  chained from the effect's quantized position.
- u8 bomb-present flag. When present: XYZ deltas; u16 state index;
  optional u16 carrier index.

Player indices and projectile identities cannot repeat within one frame. Boolean
fields accept only 0 or 1. Projectile flags are active=1, masks-vision=2, effect=4;
without effect the phase is flying. Radius NaN means null; finite radii are 0–4096.

Coordinates are rounded to 1/16 Source unit, then encoded as zigzag unsigned
varints of the difference from the previous quantized coordinate. Each roster
identity and projectile identity has its own XYZ accumulator; the bomb has one.
Accumulators start at zero and persist across frames where an identity is absent.
Coordinates are bounded to +/-1,000,000 units. Varints use at most five bytes and
must have their shortest encoding. Angles normalize to [-180,180), then use
1/128-degree fixed point. Input bits 0–9 are forward, left, backward, right, jump,
crouch, walk, reload, fire and secondary fire; `0xffff` means input unavailable.

## Cache and presentation

The runtime cache key includes the `replay-cache-v4` salt and source/analysis identity.
Its bounded JSON artifact is an internal storage representation, not another wire
version. Worker response and cache artifact limits are 512 MiB; cache eviction
retains the existing 512 MiB total budget. A real dense match occupies about 79 MB
before ARPL compression, so the previous 128 MiB artifact limit was insufficient
for longer matches.

Replay and highlight preview share one presentation interpolation function:
linear XYZ and crouch amount, shortest-path angles, preceding-sample discrete state
(including the look and inferno flames), no interpolation
across respawns, death, teleports or large sample gaps. Effects expire at their
recorded lifetime even when the next frame is unavailable. A shared elapsed-time
clock retains fractional ticks and requests presentation updates about every 32 ms;
published URL positions and editing boundaries remain integer ticks.

## Verification

The committed synthetic `apps/web/src/data/test/fixtures/replay-v3.bin` is written
by the production Rust encoder (`export_v3_browser_fixture` with `VIBE_ARPL_FIXTURE`).
It covers negative/delta coordinates, pitch, wraparound yaw, input masks, both
sides, a null agent and side, painted and unpainted weapons, partial crouch,
flights, effects, inferno flames and planted bomb state. Browser tests
read it and reject every truncated prefix, old versions, corruption and bad bounds.

Real files stay under ignored `artifacts/simple-3d/`. Opt-in tests use
`VIBE_REPLAY_V3_BIN` for browser decoding and `VIBE_DENSE_REPLAY_JSON`,
`VIBE_BASELINE_OUTPUT`, `VIBE_DENSE_REPLAY_BINARY` for the native size comparison.
`crates/demo/examples/replay_probe.rs` runs production extraction from a Demo and
normalized analysis JSON (created when absent) and prints side/agent per half,
active (item, kit) pairs, a sampled crouch transition and one inferno's flames. Runtime's `real_major_m1_whole_replay_is_dense_and_reuses_its_cache`
uses `VIBE_CS_REAL_DEMO_DIR`, `VIBE_CS_REAL_ANALYSIS_JSON`, `VIBE_CS_REAL_WORKER`;
it creates an in-memory database and temporary cache, leaving user app data intact.
