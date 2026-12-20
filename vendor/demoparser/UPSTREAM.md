# LaihoE/demoparser upstream record

This directory is a source-pinned vendor snapshot. It is not generated from the
current upstream branch during a Vibe CS build.

- Repository: <https://github.com/LaihoE/demoparser>
- Audited commit: `0f587c692e781d9aa4244660025c62d70e86d045` (2026-11-29)
- Audit date: 2026-12-06
- Latest published Python package: `demoparser2` 0.42.2 (2026-11-12). This source
  snapshot includes twelve subsequent upstream commits; it is not a newer
  published package release.
- Vendored Rust package versions: `parser` 0.1.1 and `csgoproto` 0.1.5
- License: MIT; see `LICENSE`. The upstream license text at the pinned commit
  retains placeholder copyright fields, so release/legal review is still
  required before redistribution.

The upstream update adds `fixed8` encoder decoding (CS2 build 14197), 64-bit
`ResourceId_t` decoding, trailer-offset framing for cut-off recordings,
persistent string-table tracking and entry decoding across FullPackets,
post-FullPacket UserCmd delta-chain preservation, needed-props entity decoding
(removing the `bitter` crate), dictionary-encoded string columns (`StrDict`),
respawn/sparse-tick velocity fixes, `stamina` / `duck_override` / viewmodel
mappings, `parse_weapons`, and opt-in `vector_props_as_lists`. Existing local
resource guards, fail-closed bit/skip checks, `EntityNames` string-table
tracking, and replay patches from the previous
`45ca85aeac8fb0de9d385124d2c7fe0e7b8ff0c8` snapshot were reapplied.

## Local replay flash capture

The opt-in `replay_flash` event exposes writes to the pawn's
`m_flFlashDuration` at the Demo packet tick along with its resulting
`m_flFlashMaxAlpha`. Baseline and full-packet hydration do not emit writes.
The existing game-event budget bounds the output. This lets selected-tick
replay consumers reconstruct flash epochs without sampling every player
property on every packet.

## Included and excluded content

Only the Rust `src/parser` and `src/csgoproto` package sources, their Cargo/build
files, README/rustfmt files, generated Rust protocol tables, and the repository
license are included. Bindings, `.git`, lockfiles, build output, the 60 MiB test
demo, the protocol update helper, and the unpinned `GameTracking-CS2` checkout
are excluded.

## Local packaging patches

The following narrow changes are permitted in this snapshot:

1. Both package manifests have an empty `[workspace]` table so each crate can be
   checked independently while remaining outside the Vibe CS root workspace.
2. `csgoproto/build.rs` consumes the generated `src/protobuf.rs` committed at the
   audited revision instead of cloning mutable `GameTracking-CS2` data at build
   time. The now-unused `prost-build` build dependency is removed.
3. `parser/build.rs` watches the committed generated protocol/map modules instead
   of invoking the `csgoproto` generator during compilation.
4. `parser::parse_demo` owns an explicit local Rayon pool. The public resource
   options default to at most eight threads, reject thread counts outside
   `1..=16`, and bound full-packet fan-out, aggregate game-event retention, and
   decompressed frame/message/string-table sizes before untrusted input can drive
   allocation. Snappy output lengths are checked before allocating their buffers.
5. The parser validates the complete 17-bit Huffman lookup table at construction,
   uses checked and tail-padded Huffman lookups with checked consumption, bounds
   entity identifiers, and returns typed resource-limit errors. Bit and byte reads
   fail closed at end-of-input before allocation; frame and message ranges use
   checked arithmetic instead of wrapping attacker-controlled sizes.
6. The optional mmap helper is now `unsafe` with an explicit stability contract;
   application code is expected to parse an owned byte buffer for untrusted demos.
7. Multi-threaded segments share one atomic event budget, so the configured limit
   applies to the whole parse rather than once per segment. String-table Snappy
   output is bounded before allocation and retained string-table bytes share one
   aggregate parser budget, including embedded full-packet baseline copies.
   Large first-pass baselines/string tables/player maps are shared by `Arc`; each
   segment keeps only its full-packet baseline delta instead of cloning the seed.
8. Purchase/sell-back correlation groups and sorts relevant events instead of
   repeatedly scanning the full event set, reducing the post-process from
   quadratic to `O(n log n)` while tolerating incomplete malformed events.
9. `parser/src/bin/parse_bench.rs` accepts an explicit Rayon thread count and emits
   a deterministic output checksum for real-demo resource/performance matrices.
10. The upstream 60 MiB `test_demo.dem` fixture is intentionally excluded. Default
   `cargo test --lib` runs the self-contained resource and malformed-input tests;
   the original upstream suite is gated by `--features upstream-fixture-tests`
   and may only be enabled after restoring the exact fixture from audited commit
   `266a831f08b0264dd722b017a5c05d765206a7ed` and verifying its provenance/hash.
11. Voice retention is explicit opt-in (off by default) and shares an aggregate
    encoded-byte budget across parallel segments. Inventory skins/item drops are
    skipped unless inventory was explicitly requested; requested inventory also
    shares an aggregate encoded-byte budget. End-of-match player identity remains
    available when inventory retention is disabled and is covered by that same
    retained-message budget.
12. Every collected player/dataframe row claims from a parser-wide atomic budget
    before any columns are appended. The configurable limit may be zero for
    event-only passes, is shared by all parallel segments, and prevents a demo
    with many fabricated player controllers from multiplying selected ticks into
    unbounded column storage.
13. First-pass `CMsgPlayerInfo.userid` evidence is retained by SteamID using the
    protocol's low byte. Conflicting observations remain explicitly unavailable
    instead of guessing a spectator slot; the application converts only unique,
    bounded evidence into CS2 `spec_player` input.

14. Projectile/grenade dataframe collection claims the same parser-wide row
    budget as player collection before appending any columns. Its typed limit
    error propagates through `collect_entities`; `parse_projectiles` no longer
    bypasses the retained-row bound during dense replay extraction.
15. Projectile dataframe rows expose `grenade_entity_serial` from the entity
    create message. Deletion retires the serial with the entity slot, allowing
    replay trajectories to distinguish reused slots without timing heuristics.
16. `FrameParser::packet_ticks` exposes a bounded header-only index of actual
    packet ticks using the existing frame reader. Dense replay aligns nominal
    sample ticks to this index rather than inventing missing HLTV frames.
17. UserCmd reconstruction bounds sparse list declarations to 1,024 entries,
    encoded commands and deltas to 64 KiB, and player slots to `0..256`.
    Overflowing 64-bit varints are rejected. Each segment retains at most 2 MiB
    of baseline storage, accounting for generated inline nested fields, vector
    capacities, and string/byte data. Replacement releases the old contribution;
    exceeding the bound returns a typed resource-limit error. The existing
    sixteen-thread hard limit therefore caps concurrent baseline retention at
    32 MiB. Malformed deltas leave their previous baseline unchanged. Tests cover
    sparse inheritance, explicit empty lists, slot/count/varint boundaries, and
    aggregate retention with replacement. Wire-type-seven resets explicitly
    clear repeated baselines and restore nested interpolation/vector defaults;
    merging an empty protobuf message would otherwise retain the old values.
18. Direct dependency requirements were updated to the stable crates.io versions
    available on the audit date. Unused `bit_reverse`, `bitter`, `bytes`,
    `derive_more`, `libc`, `proc-macro2`, and `rand` parser dependencies were
    removed. Atomic budget operations use the Rust 1.99 `try_update` name.
    `Bitreader::skip`, `Bitreader::skip_varint`, and `parse_paths_bounded`
    enforce checked end-of-input bounds without `unsafe`, and needed-props
    `compute_needed` includes local replay equipment, planting, flash, map-prop,
    smoke-journal, and inferno fields. `StringTable` tracking also retains
    `EntityNames` under the shared aggregate string-table budget.
19. Velocity history retains only the identities sampled in the current player
    set. Replaced and disconnected identities are retired, so filtered event
    passes cannot accumulate a new cache entry for every historical SteamID.
20. `CInferno` flame arrays are flattened like the econ attribute arrays:
    `m_firePositions[i]` and `m_bFireIsBurning[i]` (i < 64) get one prop id per
    element and `m_fireCount` a fixed id, instead of every element overwriting
    one shared prop. Live `CInferno` entities are tracked by slot (a reused slot
    forgets them), and projectile mode emits one `grenade_type = "CInferno"` row
    per burning flame (`i < m_fireCount`) with the entity id, serial, tick and
    world `x/y/z`, each claiming the shared row budget. Replay attaches these
    rows to the matching `inferno_startburn` effect. Ground-fire rows populate the
    existing incendiary column from `CInferno.m_nInfernoType` (0 for Molotov,
    1 for incendiary). Missing and unrecognized values leave the column empty.
21. Replay equipment snapshots pair each economy definition index with its raw
    value in the same array slot. Weapon handles select equipped item entities.
    Snapshots include the active handle, glove definition, and 64-bit mesh
    group mask. The active C4's arming field supplies the planting state.
22. The projectile collector emits `m_bIsIncGrenade` and the smoke detonation
    origin. Sparse `m_VoxelFrameData` byte updates accumulate in a bounded
    journal on the entity. Projectile mode emits `SmokeJournalUpdate` records
    before the selected-tick filter, with the demo tick, server tick, entity id,
    serial, detonation origin, byte offset, and newly available valid bytes.
    Each update claims from the shared row budget. The byte offset resets when
    the serial or origin changes or the valid length shrinks. Both sequential
    and parallel parses return these updates in `DemoOutput.smoke_updates`.
23. The final selected-tick filter uses hashed membership and keeps the
    original columns when all rows already match. Sparse outputs still
    filter in encounter order.
24. Projectile rows expose the active smoke entity's `m_vSmokeColor` RGB
    vector once `m_nSmokeEffectTickBegin` is positive. Color evidence is
    independent of voxel journal availability.
25. `Parser::run_on_pool` lets replay reconstruction run its parallel smoke
    lifetime decoding on the parser's existing bounded Rayon pool.
26. Network message 400 is decoded as `TE_EffectDispatchId`. On explicit
    request, effects with the bullet damage bit and distinct finite `start`
    and `origin` vectors emit `bullet_trace` events. Fire-bullets messages can
    independently emit a finite `bullet_trace_origin` with the pawn handle,
    weapon item, firing angles, seed, inaccuracy and spread. Replay extraction
    uses these to reconstruct the flight direction for tracers and smoke.
    Both event types claim from the shared event budget.
27. Explicit requests for `replay_map_prop` assign property IDs to supported
    map prop serializers and emit packet-tick create, update and true delete
    observations with slot and wire serial. Leave-PVS does not emit a delete.
    The observations use the parser's existing precise QAngle decoder, retain
    only spawn/lifecycle fields, and claim from the shared event budget.
28. Replay animation graph (`replay_anim_graph` in `wanted_events`, exact name only): the first pass keeps `AnimTaskTypes` keys by index and the `AnimAssetData` value for `animation/graphs/worldmodel/worldmodel.vnmgraph`; player pawns give the AG2 pose-recipe topology (raw CUtlBinaryBlock bytes, per slot, max 64 slots / 4 KiB), dynamic uint8 vector (max 4 KiB, kept across deltas), active slot and version their own const ids so they are decoded only when requested. Each collected row of a living pawn with recipe version 2 adds a sample to `DemoOutput.anim_graph` (identical topologies share one `Arc`). Vector-count preallocation is capped. Each sample also carries `velocity`, the pawn's networked `m_vecVelocity` (Source units per second, as decoded, no differencing); it is `None` unless all three axes are present and finite. The flattened velocity axes share the name `CCSPlayerPawn.m_vecX/Y/Z` with `m_vecViewOffset`, so the field's send node (`m_vecVelocity`) tags them and, only when `replay_anim_graph` is requested, they get their own const ids instead of the shared name id.


29. A byte-aligned 64-bit skip exhausts the bit reader cache. Use a zero-filling shift so that consuming the full word is defined in debug and optimized builds. Covered by the full-cache skip test and the Cologne Mirage replay.
30. Econ attribute vectors are bounded by their live element count. The weapon entity's and the
    pawn gloves' `m_NetworkedDynamicAttributes.m_Attributes` (a top-level flattened vector of
    `CEconItemAttribute` structs, identified by send node and var name) keep their length update
    under `ECON_WEAPON_ATTRIBUTE_COUNT` / `ECON_GLOVE_ATTRIBUTE_COUNT` instead of dropping it. A
    shrinking count removes the definition/raw-value props of the slots past it, and replay
    equipment emits only slots below the count (no count: no attributes; a live slot without a
    networked raw value reads as 0). Without this, an item with fewer attributes than the class
    baseline or the previous item kept that item's tail (duplicate definitions such as 287 and
    290-294 after the real attributes). Covered by the count-path and shrink tests.

Replay extraction can collect entity snapshots at explicitly requested ticks alongside game events. Event-only requests continue to skip entity snapshots.

These parser hardening and resource-control changes are intentionally local and
covered by focused tests plus the ignored real-demo benchmark report. Future
functional patches must be isolated, tested, and documented here. Upstream
updates require a new full commit hash, provenance review, and mechanical
re-import; never merge an unreviewed moving branch into this directory.
