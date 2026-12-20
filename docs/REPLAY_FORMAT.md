# ARPL v18 · dense replay

ARPL v18 is the whole-match replay wire format. The application writer is
`crates/application/src/replay_binary/mod.rs`; the browser reader is
`apps/web/src/data/replayBinary.ts`.
`GET /api/demos/{id}/replay.bin` reads the current Demo projection;
`GET /api/analysis-runs/{id}/replay.bin` reads the exact completed producer used
by camera planning and preview. Both use the same extraction/cache and ARPL
writer/reader. The separate RRPL contract retains rich per-round Agent evidence
including economy and equipment. RRPL v4 stores a shared field dictionary and uses named MessagePack fields. Its sampling contract is version 22. Whole-match and selected-round extraction share the same motion, combat and dynamic prop types. The selected round stores the prop tracks clipped to its sampled tick range.

## Source and sampling

`ReplayRequest::from_analysis` selects canonical player identities, round and
highlight bounds, event ticks and utility events. It omits statistics and embedded
analysis projections so the isolated worker request stays small. Extraction reads
the original Demo, verifies its analyzed size, SHA-256 and header tick metadata,
then samples player entities every 8 ticks and every 4 ticks inside highlights.
Event ticks and range endpoints are also requested. Missing packet ticks align to
the nearest actual packet within the requested bounds, at most 16 ticks away;
ties choose the earlier packet and duplicates collapse. Larger holes fail explicitly.

Round sampling extends through the same capturable tail used by recording:
the next RoundStart minus one tick, or the verified Demo end for the final round.
The statistical RoundEnd often occurs at the winning kill and must not truncate
preview handles or post-kill footage. The dense replay cache namespace is `replay-cache-v27`.

Whole-match and selected-round extraction share the player snapshot reader,
including pitch. A separate bounded grenade pass is necessary because the vendored
parser's projectile collection does not also collect player rows. Flying identity
contains both entity slot and wire serial, so slot reuse cannot join two flights.
Flying samples also carry pitch, yaw and roll from the grenade entity's
`CBodyComponentBaseAnimGraph.m_angRotation` when present. In POV playback,
the native renderer samples flight on the same two-tick observer delay as remote
pawns and interpolates orientation on the shortest quaternion arc. When a
capture interval spans the spawn packet, the spawn transform replaces the
missing left endpoint at the observer's existing blend fraction. Detonations
and ground effects remain on the live Demo clock.
Effect events provide smoke/fire lifetimes and bomb state. The projectile pass
also records the detonation origin and reconstructs the networked 32³ smoke
grid from its journal. The solver applies every sequence, including heartbeats
and stop-seeding updates, in order. Each journal simulation step carries its absolute Demo tick and the quantized
density of every occupied cell, shared across the effect's sampled poses.
Density is truncated to byte space at 255 per 50 simulation units. The server tick anchors the native shader animation clock. The
renderer interpolates consecutive fields at the native 10 Hz rate. Solid cells
may carry an expanded-only value copied from an activated, unblocked face
neighbor. It contributes to trilinear filtering away from opaque surfaces.
The core density drives sunlight projection. Shadow
baking integrates the square root of trilinearly filtered density along the
light direction.

A matched entity in the active effect phase supplies optional raw RGB from
`m_vSmokeColor`, independently of voxel density. The observed lifetime is
sufficient when the expiry event falls outside the replay range. Flights use
the projectile's recorded incendiary flag.

The projectile pass also reads native Inferno ignition and expiry events and
the burning positions for each observed entity serial. When the analysis
omits the event pair, a native ignition anchors the first consecutive run
of positive samples. Expiry and entity reuse bound these observations.

The density solver is adapted from the pinned MPL-2.0 cs2parser implementation.
The desktop bundle includes the MPL notice. [Solver source and attribution](../crates/demo/src/smoke_density.rs) · [MPL-2.0 text](../crates/demo/licenses/MPL-2.0.txt)

The snapshot reader also records, per sample, the game side (`team_num` 2/3), the
agent item definition (`m_nPawnCharacterDefIndex`, null for 0/65535), the crouch
amount (`m_flDuckAmount`, required, 0–1), the active weapon's item definition and
its paint (kit, integer seed = floor of the float attribute, wear; null without a
kit). The same grenade pass emits one row per burning `CInferno` flame (vendored
parser patch 20). A ground-fire effect uses kind `molotov` or `incendiary` when
the networked `m_nInfernoType` identifies the weapon, or `inferno` when unknown.
Each ground-fire effect carries the flames of its `inferno_startburn`
entity at that frame's tick. Flame lists match source2-demo exactly on the m1/m2
real demos. The snapshot also carries inventory item IDs and definition-indexed
econ attributes, the glove item, the mesh-group mask as hexadecimal, airborne,
planting, defusing and the remaining flash duration.

## Envelope

All fixed-width numbers are little endian. The 16-byte header contains:

| Offset | Type | Value |
|---|---|---|
| 0 | 4 bytes | `ARPL` |
| 4 | u16 | version 18 |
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
   painted `u32 kit` (non-zero), `u32 seed`, `f32 wear` (0–1). Inventory then
   uses the same length-prefixed JSON framing as cache metadata. Equal looks
   share one entry.
6. Frames: u32 count, followed by the records below.

An optional string index is `0xffff` for null. Other indices must reference the
string table. Frame ticks strictly increase and match the fidelity start/end ticks.
At most 100,000 frames, 1,000,000 player records and 1,000,000 projectile records
are accepted across a stream.

### Frame

- u32 tick; u8 player count.
- For each player: u8 roster index; XYZ coordinate deltas; i16 yaw; i16 pitch;
  u8 health; u8 armor; u8 alive; u16 weapon index; u16 input mask; u16 look index;
  u8 crouch amount in 1/255 steps. A u8 motion byte follows. Zero means
  unavailable. Otherwise bit 4 is set, bits 0–1 represent airborne
  (0 unknown, 1 grounded, 2 airborne), and bits 2 and 3 are planting and
  defusing. Bits 5–6 represent the active weapon reload state (0 unavailable,
  1 idle, 2 reloading). Bit 7 indicates an active weapon inspection. A nonzero motion byte is followed
  by a u16 motion mask and the corresponding fields below.
- A u8 pose header follows the motion fields of every player record, including records without motion.
  Zero means absent. Otherwise the low five bits give the number of base animation
  samples (1–16). Each sample stores a u16 clip string index, u16 normalized phase
  and nonzero u16 normalized weight. Clip names contain 1–96 ASCII letters, digits
  or underscores. After the samples, read the optional fields in bit order.
  Bit 5 adds three i16 velocity components in 1/16 Source unit per second steps.
  Bit 6 adds the AimCS body-relative yaw and pitch (two u16 normalized
  angles over [-90, 90] degrees), weapon drop (u8 over [-10, 10] Source
  units) and crouch weight (u8 over [0, 1]). The AimCS crouch weight can
  reach one before the in-air locomotion clips finish blending.
  Bit 7 adds a nonzero u8 layer header. Its low five bits count
  model-space upper-body samples (0–16), followed by those samples in the
  same six-byte encoding. Their weights sum to at most 65535. The remainder
  keeps the base pose. A switch can blend actions from both weapons, each at
  its own phase. Bit 5 adds two full-body additive layers, first takeoff or
  landing (`jump_additive_`), then damage reactions (`flinch_`). Each layer
  starts with a u8 count (0–16) followed by that many six-byte samples.
  At least one layer is nonempty and each layer's weights sum to at most
  65535. After these samples, bit 6 of the layer header adds the
  absolute skeleton yaw as an i16 in 1/128 degree steps. This rotation
  follows the pawn pose clock and can be present without AimCS. Bit 7
  adds one final `shoot_` sample in the same six-byte encoding.
- A u8 observer header follows the pose data, even when the pose is absent.
  Zero ends the player record. Bits 0–3 count intermediate eye samples (0–15).
  Bit 4 indicates a recoil curve. Bits 5–7 must be zero.
- Each eye sample starts with a strictly increasing u8 tick offset (1–15).
  Its XYZ deltas use a private predictor initialized from the current player
  position. This leaves the next world frame's predictor unchanged. Then read
  a u16 eye height in 1/256 Source units, i16 pitch and i16 yaw.
- For a recoil curve, read a u8 count (1–128). Each knot stores a u16 time in
  1/256 tick steps (0–4096) followed by five signed deltas in 1/1024 degrees.
  Each component starts at zero for this curve. The components are unscaled
  aim pitch and yaw, then camera punch pitch, yaw and roll. Times never decrease.
  Equal times encode a discontinuity. At that instant the last knot wins.
  The browser and native renderer keep recoil and combat events on the live
  Demo clock. Continuous remote pawns use the observer clock two ticks earlier.
  For an edited shot, the start tick and capture rate determine which packets
  the observer received on successive frames. A seek uses the same packet
  interval as playback, even when a single capture frame spans two server ticks.
- u16 projectile count (at most 512 in one frame).
- For each projectile: u16 id index; u16 kind index; optional u16 owner index;
  u8 flags; three RGB bytes when bit 3 is set; XYZ deltas; three i16 angles
  (pitch, yaw, roll, in 1/128 degree units) when bit 4 is set; f32 radius; u32
  start tick; u32 end tick; u8 flame count
  (at most 64, non-zero only for ground-fire effects), then each flame's XYZ deltas
  chained from the effect's quantized position. A u16 smoke keyframe count follows.
  `0xffff` marks unavailable density and clears the reference for the projectile ID.
  `0xfffe` reuses the last field for that ID. An explicit field starts with the
  total u32 byte length of its reconstructed spans. Each keyframe contains a u32
  Demo tick, u32 server tick, u16 span count, u16 density count, one byte per
  density and the span descriptors. Demo ticks increase strictly.
  Each density byte stores the difference modulo 256 from the last explicit
  density at that cell, initially zero. Gaps keep the predictor and contain no
  smoke. An explicit field resets the predictor. Reconstructed densities must
  be nonzero.
  Each short descriptor stores a one-byte count (1–127, high bit for
  expanded-only density) and a one-byte gap from the preceding span's end.
  The first gap starts at zero. For longer spans or gaps a zero byte precedes
  the original u16 tagged start and u16 count. A reconstructed span contains
  those two u16 values followed by its density bytes. The low 15 bits of the
  start index encode `x + 32*y + 1024*z`. Bit 15 marks expanded-only density
  for a blocked cell. Other spans supply both core and expanded density.
  Spans are sorted and disjoint within the 32³ grid. A cell is 20 Source units per side,
  with its centre offset by `(cell - 15.5) * 20` from the detonation origin.
- u8 bomb-present flag. When present: XYZ deltas; u16 state index;
  optional u16 carrier index.

### Motion mask

Bits 0–3 are scoped, on ladder, needs bolt action, and pin pulled. Bits 4–5
carry zoom level (0, 1, or 2). Bits 6–7 carry silencer state (0 unavailable,
1 off, 2 on). Bits 8–15 indicate fields in this order.

| Bit | Field and encoding |
|---|---|
| 8 | u8 camera FOV in degrees (1–180) |
| 9 | u8 grenade throw strength in 1/255 steps |
| 10 | u16 active magazine ammo |
| 11 | u24 full active weapon network handle |
| 12 | two i16 aim-punch angles (pitch, yaw) in 1/128 degree steps |
| 13 | f32 flash seconds remaining, u8 max alpha, u32 onset tick (`0xffffffff` unavailable) |
| 14 | u16 eye height above the actor origin in 1/256 Source unit steps |
| 15 | u8 settings mask, detailed below |

The settings mask uses bits 0–1 for handedness (0 unavailable, 1 right, 2 left).
Bit 2 adds u16 viewmodel FOV in 1/256 degree steps. Bit 3 adds three i16 camera
view-punch angles in 1/128 degree steps. Bit 4 adds the u24 pawn handle. Handle
values include the 14-bit entity slot and 10-bit serial. Bit 5 adds the player's
viewmodel offsets X, Y and Z as three signed i16 values in 1/256 Source units.
Bit 6 appends a u16 deployment record. Bits 0–7 hold the age of the most recent
active weapon deployment in ticks from this sample. Bit 8 selects the second draw
take when the pawn's model-space animation layer plays it. Bits 9–15 must be zero.
The record requires an active handle and cannot predate tick 0.
The first sighting of a pawn has no switch, and ages over 255 are omitted.
For the same knife, a changed deployment timestamp matching the player's hand
change timestamp also restarts the draw.
Bit 7 appends a u16 cumulative gait phase in 1/65536 of a stride. The parser
integrates horizontal packet velocity relative to weapon run speed. A cut
subtracts the observer start phase, including movement during the pre-roll.
Interpolate forward through the wrap, never between different pawns.

Bit 7 of the initial motion byte appends two u16 values after all other motion
fields. The first is the age in ticks of the active inspection, measured from
the observed transition into weapon gameplay state 1000. The second is the
nonzero UNORM16 fraction of the intro completed in its first tick. Readers
require an active weapon and a start at or after tick zero and the most recent
weapon change. This lets a seek recover the inspection's take and elapsed time
from the authored intro duration, including when the button has been released.

### Sparse tables

After the frames, a u32 weapon-fire count precedes the sparse event table.
Each event consists of its exact u32 Demo tick, u8 shooter roster index,
u16 weapon item definition, and u8 flags. Bit 0 indicates a silenced discharge.
Bit 1 adds a u24 active weapon network handle when the event weapon and active
item agree. Bit 2 adds five finite f32 values in the order origin X, Y, Z,
flight pitch and yaw in degrees. The ray is matched by tick, pawn handle and
item. Extraction applies the firing packet's seeded inaccuracy and spread
in the rolled aim plane before storing the first bullet's direction.
Only the separate recorded impact table supplies exact endpoints.
Events are in nondecreasing tick order. The
browser attaches each event to the first sampled frame at or after its tick.
The limits are 100,000 fires per replay and 512 per frame.

A u32 HE detonation count and the detonation records follow the weapon fires.
Each record contains its exact u32 Demo tick, u32 entity ID, and three finite
f32 Source coordinates. Records are strictly ascending by tick and then entity
ID. With at least one frame, ticks may begin up to five seconds before the first
frame, rounded up to the next tick and clamped to zero, and end at the last
frame tick. The limit is 65,536 records. Empty replays have no events.

A u32 bullet trace count follows the HE table. Each 28-byte trace stores its
original u32 Demo tick, three f32 Source coordinates for the start and three for
the end. The parser pairs a bullet-damage impact effect's start with a recorded
weapon discharge origin on the same tick. This retains only confirmed finite
segments. Traces are ordered by tick and can include several impacts at one
tick. Both coordinates must be finite and the endpoints must differ. A window
can include one second of trace history before its first frame, rounded up to
the next tick. The upper bound is one million traces and an empty replay has
none.

Three combat tables follow bullet traces. Each begins with a u32 count bounded
to 100,000, followed by rows in nondecreasing Demo tick order within the frame
window. Each row begins with a u32 tick. Actor indices are u8 roster indices.
An attacker index of `0xff` denotes an unavailable or world attacker.

| Table | Fields after tick |
|---|---|
| Hurt | victim, attacker, u8 hitgroup, u16 health damage, u16 armor damage. Hitgroup 1 identifies a headshot. |
| Death | victim, attacker, u16 weapon item (`0` unavailable), u8 hitgroup (`0xff` unavailable), u8 penetration count and u8 flags. Bits 0–4 mark headshot, noscope, through smoke, ragdoll evidence and dropped weapons respectively. The optional ragdoll record precedes any weapon tracks. |
| Grenade throw | thrower, u8 kind and flags, optional u8 strength in 1/255 steps. Bits 0–2 identify flash, HE, smoke, molotov, decoy, or incendiary in that order. Bit 3 marks observed strength. |

The ragdoll record begins with a u16 presence mask and a required f32 XYZ
victim position. Each set bit adds a field in the order below. Vector fields
are three little-endian f32 values. Coordinates use Source world units and
retain packet precision.

| Bit | Field | Encoding |
|---|---|---|
| 0 | Attacker pawn position | XYZ |
| 1 | Ragdoll origin | XYZ |
| 2 | Ragdoll velocity | XYZ |
| 3 | Ragdoll force | XYZ |
| 4 | Impact position | XYZ |
| 5 | Force bone index | i16 |
| 6 | Death yaw in degrees | f32 |
| 7 | Death pose index | i16 |
| 8 | Death frame index | i16 |
| 9 | Force is a unit attacker-to-victim direction | No bytes |

Hurt and death ticks come directly from the event stream. Death positions and
ragdoll fields are resolved after the entity deltas at that tick. In recordings
with pawn-based ragdolls, the fields come from `m_vRagdollServerOrigin`,
`m_vRagdollDamageForce`, `m_vRagdollDamagePosition`, `m_nRagdollDamageBone`
and the yaw component of `m_qDeathEyeAngles`. The record can use the last
live pawn's velocity or the displacement between its two preceding packets.
Hitgroup remains separate from the force bone index. Origin and velocity
describe the start of a ragdoll, and the payload has no simulated bone
transforms or settled-body location.

When death flag bit 4 is set, a u8 count of 1–3 precedes the dropped weapons.
Each track starts with a u16 item definition, a u32 entity handle including
its serial, a u32 exclusive end tick and a u16 sample count of 1–4096.
Each sample stores a u32 Demo tick, three f32 world coordinates and three
f32 Source angles in pitch, yaw, roll order. Coordinates are bounded to
±16384 units and angles to ±180 degrees. The first sample is on the killing
tick. Later ticks increase strictly. All ticks are within the replay window.

The producer matches firearms, Zeus and unthrown grenades (items 43–48)
in the victim's last live inventory to entities that lose both owner and
parent on death. Repeated inventory slots for one grenade handle produce
one track. C4 stays on the bomb track. A weapon track ends
on the first tick of pickup, removal or the next round. Zero means the
recording window ended with the weapon still on the ground. A later death
can release that same handle again. A stationary interval keeps its first
sample and, if motion resumes, the last packet before motion. Without
observed release and transform data the weapon is omitted.

### Dynamic map placements

A u16 prop count follows the grenade-throw table. Each placement begins with a
unique u32 ID (the first observed network handle), a u8 kind (0 breakable,
1 rotating door), and an optional u16 name string index. Three f32 Source world
coordinates and three f32 Source pitch, yaw and roll angles give the observed
spawn transform. A u32 state count precedes the following state rows.

| Kind | State row |
|---|---|
| Breakable | u32 Demo tick and u8 intact flag. The angle remains at the spawn value. |
| Rotating door | u32 Demo tick, u8 interpolation flag, and three f32 Source angles. |

Ticks increase strictly within a placement. The limits are 4,096 placements and
one million states in aggregate, with zero placements for an empty replay. Every
placement has at least one state. A retained pre-range state seeds the first
replay tick. A door swing can also use an interpolated angle at a range boundary.
All other rows carry packet ticks. Visibility and door resets step exactly. A
set interpolation flag allows the browser to interpolate from the preceding row
through the shortest angle on each axis. The first state has no preceding row.
Before a track begins, the browser uses the intact spawn transform. Browser
consumers get the table as `fidelity.dynamic_props` or `ReplaySlice.dynamicProps`
and evaluate either seek direction with `interpolateDynamicPropState`.

Extraction uses native create, update and delete commands. It resolves the
packed skeleton position and precise `m_angRotation` with the packet decoder.
`m_iHealth` and `m_lifeState` supply breakage/restoration evidence when the server
records their transitions. Leave-PVS preserves state. Recreation at the same
spawn and model rejoins the track across a round reset, even if the slot and
serial both change. A general-purpose `CDynamicProp` or `CFuncBrush` qualifies
only when `entity_killed` and a true deletion identify its slot at the same tick.
Shard entities and ordinary physics clutter do not generate placement tracks.

Match a replay placement to the VMSC kind and nearest authored origin within
two Source units. Use a recorded target name or the spawn angles modulo 360°
to resolve ambiguous candidates. IDs are local to the replay.

The Cologne final Mirage recording and installed map agree at these placements.

| Authored model/class | Wire class | Recorded origin | Recorded yaw | Break / reset |
|---|---|---|---|---|
| `shutter_window_l_breakable.vmdl` / `prop_dynamic` | `CDynamicProp` | `[-1919, -269.84375, -72]` | `-11.499939°` | 1710 / 4361 |
| `wall_hole_cover_sheetmetal.vmdl` / `prop_dynamic` | `CDynamicProp` | `[-1336, -974, -132]` | `-90°` | 1590 / 4361 |
| `wall_hole_b_cover_sheetmetal.vmdl` / `prop_dynamic` | `CDynamicProp` | `[-1172, -432, -24]` | `-180°` | 6135 / 9781 |
| `unnamed_2_60417_4395.vmdl` / `func_breakable` | `CBreakable` | `[-863.03125, -2508.1875, -88.5]` | `-170.49991°` | 39002 / 41011 |

The origin differences from the installed map are under 0.007 Source units.
The shutter and sheet-metal covers emit `entity_killed`. The `CBreakable` uses
deletion alone and has no health or life-state field in its observed packets.
All four recreate during round restart. The recording contains
`CPropDoorRotating`, `CBreakableProp` and `CShatterGlassShardPhysics` serializers.
It contains no rotating door or glass-shard entity updates.
The four placements use 114 sparse states and 712 bytes before compression.

Player indices and projectile identities cannot repeat within one frame. Boolean
fields accept only 0 or 1. Projectile flag bits 0–4 mean active, masks vision,
effect phase, smoke RGB, and flight angles. Without bit 2 the phase is flying.
Only smoke effects may have bit 3 set. Only flying entities may have bit 4 set.
Each angle must be within ±180 degrees. Bits 5–7 are reserved and must be zero.
Radius NaN means null. Finite radii are 0–4096.

Coordinates are rounded to 1/16 Source unit, then encoded as zigzag unsigned
varints of the difference from the previous quantized coordinate. Each roster
identity and projectile identity has its own XYZ accumulator; the bomb has one.
Accumulators start at zero and persist across frames where an identity is absent.
Coordinates are bounded to +/-1,000,000 units. Varints use at most five bytes and
must have their shortest encoding. Angles normalize to [-180,180), then use
1/128-degree fixed point. Input bits 0–9 are forward, left, backward, right, jump,
crouch, walk, reload, fire and secondary fire; `0xffff` means input unavailable.

## Cache and presentation

The desktop process starts one Demo Worker per task and exchanges one MessagePack
request and response over inherited anonymous stdin and stdout pipes. The `VCMP`
magic and version byte 4 precede each document. The sender closes its request pipe
after flushing. The desktop decodes the result while polling worker exit, then
requires both a complete document and a successful exit. Requests have an 8 MiB
limit and responses have a 512 MiB limit. A timeout, cancellation, or transfer
error terminates and reaps the process.

For an isolated JSON and MessagePack comparison on the same replay artifact,
run `cargo test --release -p vibe-cs-demo-worker compare_real_replay_worker_encodings -- --ignored --nocapture`
with `VIBE_WORKER_BENCH_REPLAY` set to the output of `replay_probe`.

The runtime cache key includes the `replay-cache-v27` salt and source/analysis identity.
The disk cache streams bounded MessagePack and retains the 512 MiB total eviction budget.
The worker and disk cache share a compact frame representation. Each motion
record uses four ordered tuples for the pawn, weapon, view and impulses. These
tuples retain the original precision and avoid repeating keys for every player
in every sample. If the worker still has to thin a long match, the retained
packets carry intervening eyes and recoil steps within a 16-tick span. The
worker keeps separate anchors at gaps between requested intervals.

The `frames` object has
`smoke_fields` and `inventories` tables plus a `samples` array. Smoke effects
and players reference the corresponding zero-based table entries when that
information is available. An empty density table entry preserves a known
empty grid. An absent reference represents unavailable data. An invalid or
unsupported journal leaves the density unavailable until a complete valid
snapshot reconstructs it from sequence zero.

Replay and highlight preview share one presentation interpolation function:
linear XYZ and crouch amount, shortest-path angles, preceding-sample discrete state
(including looks, motion flags, inferno flames and smoke color). Aim punch
interpolates within an active weapon instance. View punch and eye height
interpolate within a continuous live pawn. Flash epochs open on network
duration writes and remaining time decays with Demo ticks, including fractions.
Smoke density uses its independent journal clock. Effects expire at their
recorded lifetime even when the next frame is unavailable. A shared elapsed-time
clock retains fractional ticks and requests presentation updates about every 32 ms;
published URL positions and editing boundaries remain integer ticks.

## Verification

The committed synthetic `apps/web/src/data/test/fixtures/replay-v18.bin` is written
by the production Rust encoder (`export_v18_browser_fixture` with `VIBE_ARPL_FIXTURE`).
It covers negative/delta coordinates, pitch, wraparound yaw, input masks, both
sides, a null agent and side, painted and unpainted weapons, partial crouch,
flights, effects, smoke RGB and density, inferno flames, planted bomb state, POV
motion, combat events, and fixed-tick bullet traces. Browser tests
read it and reject every truncated prefix, old versions, corruption and bad bounds.

Real files stay under ignored `artifacts/`. Opt-in tests use
`VIBE_REPLAY_V18_BIN` for browser and native decoding and `VIBE_DENSE_REPLAY_JSON`,
`VIBE_DENSE_REPLAY_BINARY` for `export_real_v18_for_browser`. The Rust test
checks Cologne Mirage's flash decay, original firearm and trace digests, event
coverage, and compressed and inflated size bounds.
`crates/demo/examples/replay_probe.rs` runs production extraction from a Demo and
normalized analysis JSON (created when absent) and prints side/agent per half,
active (item, kit) pairs, a sampled crouch transition and one inferno's flames. Runtime's `real_major_m1_whole_replay_is_dense_and_reuses_its_cache`
uses `VIBE_CS_REAL_DEMO_DIR`, `VIBE_CS_REAL_ANALYSIS_JSON`, `VIBE_CS_REAL_WORKER`;
it creates an in-memory database and temporary cache, leaving user app data intact.
