# Current product surface

This document describes executable behavior that is wired through the Tauri desktop host and React
client, concrete runtime adapters, and persistent SQLite storage where applicable. A control is not
presented as successful when the local evidence or dependency needed to execute it is missing.

## Demo library and local playback

- Import individual `.dem` files or bounded ZIP bundles from native file selection or native
  file-drop paths. Imports validate Source 2 magic, regular-file type, size, path safety and
  SHA-256 before an atomic database batch is committed. Duplicate bytes are not stored twice.
- Add watched directories. A resident `notify` watcher debounces file events, reconciles changes
  periodically, survives a temporarily missing root, rejects symbolic-link roots and exposes
  status plus an explicit rescan action.
- Search, filter, sort, annotate, rename, remove and page library records. Missing watched files
  have an explicit state and can return to the library when the same path becomes available.
- Launch isolated local Demo playback through HLAE with `-insecure -afxDisableSteamStorage` and a
  dedicated `USRLOCALCSGO` copy so CS2 never mutates global Steam configuration. A launch revalidates
  the demo hash, bounded tick, spectator identity and timescale and uses a structured argument vector
  without a shell. Playback and recording share one atomic local-runtime session lock, and an explicit
  stop closes the exact game process started for that managed playback.
- Synchronize recent matches through configured Steam credentials, persist bounded match and
  download-job records, stream a cancellable replay download, decompress it with byte limits,
  validate the resulting demo and import it through the same content-identity rules.

## Match analysis, replay and player evidence

- Parse teams, player statistics, rounds and timeline events including kills, damage, purchases,
  objectives and grenades. Parsing runs in a bounded worker when available and otherwise through
  the same bounded Rust parser in-process.
- Select up to twelve library demos for one bounded analysis workspace. Two analyses run in
  parallel, per-demo progress remains visible, and switching the active match never substitutes
  preview data for a failed analysis.
- Detect multi-kills, one-taps, wallbangs, no-scopes, knife/taser moments, defuses, roster-backed
  clutch wins and failed clutch attempts. Highlights, rounds and ordered compilations can be
  added to the recording queue.
- Derive evidence-backed match-point, deciding-round, economy-upset, low-health, long-distance,
  moving-kill, self-damage and team-damage labels. Cross-round kill, death and repeated-opponent
  collections remain ordered collections of real intervals rather than one invented continuous clip.
- Derive purchase summaries, evidence-backed spend, utility lifecycle/damage/flash effects,
  economy observations and directional player matchups. Missing event classes remain explicitly
  unavailable instead of being estimated.
- Sample controller/pawn entities for positioned replay frames and preserve grenade and bomb
  lifecycles. Event-only evidence remains visible when a complete lifecycle cannot be paired.
  Spatial views return an explicit unavailable result when no trustworthy world coordinates exist.
- Cache replay payloads in a bounded, hash-keyed store with concurrent generation
  deduplication, integrity repair, status and explicit cleanup.
- Serve replay through the bounded ARPL binary transport for the interactive client. Player/team/event/floor heatmap dimensions and
  trustworthy smoke, fire, projectile and bomb lifecycle evidence survive both transports.
- Read overview metadata and radar resources from loose files or VPK v2. Compiled Source 2 radar
  textures are decoded in Rust with bounded dimensions and buffers; supported raw, LZ4, BC1,
  BC3 and BC7 formats are emitted as browser-safe PNG. Unsupported texture layouts are never
  presented with a false image MIME type.
- Inspect allow-listed cosmetic fields from a stored demo, validate requested edits against the
  observed field types, write a new demo through the Source 2 rewriter and import the new content
  as a separate library record. Source files are never edited in place.
- Build a localized item and paint catalog from the installed game's bounded item schema and VPK
  inventory textures. Compatible finishes have real PNG previews, and per-demo edit plans can be
  created, loaded and removed without widening the four-field rewrite allow-list.
- Generate an optional AI review only after an explicit user action. The client supplies a scope,
  not an arbitrary prompt; the runtime constructs a bounded evidence document and requires every
  returned evidence identifier to belong to that document.
- Build a player directory from persistent analyses, including aliases, aggregate statistics and
  recent matches. When a Steam Web API key is configured, public summaries and avatars are fetched
  through fixed HTTPS endpoints; avatar bytes are MIME-checked and served from a bounded local
  cache rather than exposing a remote image origin to the browser.

## Agent collaboration

- Operate through one in-process Rust Rig Agent loop and 10 orthogonal tools with full app parity
  across Demo library, Match Analysis, Players/Reviews, Projects, Media/Audio, Editing Documents,
  live UI navigation, and External Execution confirmations.
- Apply reversible Project edits directly to the canonical `EditingDocument` as undoable Change
  Groups protected by optimistic `base_revision` checks, without locking human UI controls.
- Keep External Execution (CS2/HLAE recording, final MP4 export, isolated CS2 demo playback,
  cosmetic demo rewrite, or destructive deletion) gated behind inline `request_confirmation` HITL
  cards in the conversation stream.
- Keep HLAE as an internal offline capture dependency: the model cannot supply raw console
  commands, arbitrary paths, or process arguments.

## Recording

- Start Project recording directly from canonical Planned Timeline Clips (`POST /api/projects/{id}/record`)
  using validated demos, tick ranges, per-demo tick rates, pre/post-roll, playback speed, stable
  player identities and bounded output names.
- Preflight the verified CS2 executable, bundled HLAE runtime, exact demo content, observer
  evidence, Media Foundation H.264/AAC candidates and managed output directory before capture.
- Execute a persisted, cancellable recording job through the managed HLAE backend with
  `-insecure -afxDisableSteamStorage` and an isolated `USRLOCALCSGO` copy. Each segment is bound to
  a stable player identity and spectator slot; the authenticated bridge continuously verifies the
  observer mode and identity instead of treating a console command as proof.
- Consecutive POV Takes that share one Demo, target player/spectator slot and presentation reuse one
  authenticated HLAE/CS2 process. Each Take advances only after its MP4 and database ACK, while
  mixed-Demo, non-POV or presentation-changing queues remain isolated. A later failure preserves the
  published prefix and closes/cleans the shared raw session.
- Attach each verified Take through the canonical Timeline Clip without changing placement,
  source range, speed or the positions of later clips. A file shorter than the requested source
  coverage remains visibly stale and blocks delivery; recording never silently retimes the film.
  Capture Intent defines the execution window, including handles. A window outside its round or
  valid POV lifetime is rejected before launch rather than silently shortened to a highlight.
- Edit a planned clip's capture camera, tick range and pre/post-roll in the same Timeline Inspector.
  A recorded clip with a Capture Intent can be returned to Planned for a verified re-record without
  deleting the old media file. Recording terminal state refreshes both the Project Head and Project
  Media projection, so partial queues immediately show their recorded prefix and remaining suffix.
- Apply validated camera FOV, viewmodel FOV, flash alpha, HUD/radar and voice policy for the whole
  capture. The isolated process and job-scoped configuration are torn down on success, failure or
  cancellation.
- Model only the playback speed, overlays, effects and transitions that the native capture backend
  implements, so unsupported settings cannot enter a plan or become fabricated output.
- Plan exact Media Foundation 100ns video/audio timestamps and discover registered Windows H.264/AAC
  candidates without presenting candidate enumeration as readiness. End-to-end native MP4 output is
  enabled only after a real Sink Writer session succeeds and the result is read back; publication is
  atomic and records duration, request and tick metadata.

## Unified timeline editing and export

- Edit every Project over one revisioned multitrack `EditingDocument` and one `ProjectTimeline`
  module. Quick and Pro lenses control visibility over the same document without creating separate
  project kinds or copies.
- Preview 3D match replays and unrecorded Demo clips natively through the in-process Rust wgpu
  renderer (`crates/renderer`), with automatic Take recording on export when requested.
- Analyze managed BGM through in-process libav decoding and bounded RustFFT spectral analysis
  (BPM, beat grid, onsets, energy curve, sections) and compute explainable advisory clip timing.
- Author multi-track video, audio, image, text and nested-sequence tracks with source trim,
  transform, opacity, volume, color adjustment, blur, grayscale, fades, bounded export ranges,
  keyframed supported properties (including cubic camera curves) and validated speed segments.
  Audio carried by sequential video or audio clips is positioned with sample-exact silence before
  mixing so clip audio follows Timeline placement.
- Select resolution, frame rate, quality and encoder policy, submit a persistent export, observe
  machine progress, cancel cooperatively and fall back cleanly to `libopenh264` when an
  auto-selected QSV/NVENC/AMF encoder fails.
- Edit with Change Group undo/redo, snapping, markers, Story ripple operations, source slip,
  rolling/slide/rate-stretch trim tools, multi-selection, linked movement, and dockable FlexLayout
  workspaces.
- Relink media assets, generate H.264 proxies with persisted states, detach source audio into
  linked clips, and export/import portable `.vcep` project packages with SHA-256 verification.

## Outputs, integrations and settings

- Browse recording and export outputs together, filter availability and job state, rename only
  managed files, reveal a path through the desktop shell, remove records independently of external
  files, delete managed files with rollback staging, perform bounded batch deletion and clean stale
  records or staged trash.
- Inspect detected CS2 and bundled HLAE movie-engine readiness; configure language, appearance,
  recording defaults, Steam and an OpenAI-compatible provider. Blank secret placeholders retain an
  existing saved secret and all configuration responses redact secret values.
- Inspect dependency and storage readiness, clear replay/avatar/proxy/map-geometry caches through
  ownership-aware operations, and expose recovery state without returning credentials.
- Switch the main navigation, guide, primary workflow headings/actions/empty states, editor toolbar
  and core settings between typed Simplified Chinese and English Lingui catalogs. Locale and theme
  drafts become active only after the local configuration save succeeds.
- Write daily local logs with a fourteen-file retention window, open service-owned data/log/recording/export directories through the
  desktop shell, and export a redacted diagnostic JSON snapshot. Browser mode reports its boundary
  instead of pretending it opened a local directory.

## Deliberate boundaries

- The desktop host is local-first with no cloud account, collaborative project service, or public
  network API.
- Demo bytes that are corrupt or from an unsupported format are rejected. A narrowly defined
  recovery action may create a separate copy by removing only an incomplete terminal message
  after a complete file-info message has been verified; it never changes the source or invents
  match evidence.
- Positioned replay and heatmaps depend on trustworthy entity or event coordinates. The UI states
  when only non-spatial timeline evidence is available.
- General media probing, waveform decoding, filters, encoding and muxing run in-process through
  `ffmpeg-next`/`ez-ffmpeg` and a bundled LGPL FFmpeg shared build. No media operation launches an
  FFmpeg executable or command shell. The deterministic movie path is Windows-only and targets a
  verified managed HLAE process plus Media Foundation; until its handshake and MP4 readback gates
  pass, the product must report capture as unavailable rather than falling back to an unverified
  external dependency.
- Steam public data and AI review are optional external integrations. Their absence never blocks
  local demo parsing, analysis or editing.
