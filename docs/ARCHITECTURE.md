# Architecture

Vibe CS is a native, local-first desktop application. Tauri owns the process boundary: React sends
IPC commands to managed Rust state, receives large binary results as raw IPC bytes, and reads media
through a private application protocol (`vibe-cs-media`). No product HTTP server or loopback API
origin exists.

The React webview and Rust host are one desktop process. Product UI assumes the Tauri IPC seam is
available for the lifetime of the window: it does not poll a health route, display connected or
disconnected chrome, or disable commands behind a connection gate. A rejected IPC command is
reported by the operation that issued it. Browser development uses the in-process mock bridge.

## Dependency direction

```text
apps/desktop ─────> agent + application + renderer + runtime + source-assets + storage

agent ────────────> Rig + bounded request-local Demo/editor/audio evidence (10 orthogonal tools)

renderer ─────────> wgpu + source-assets + demo + domain

runtime ──────────> application + cosmetics + demo + domain + hlae + integrations
                  + media + platform-windows + source-assets + storage

application ──────> demo + domain + storage
storage ──────────> domain
demo ─────────────> domain + source2-demo + pinned demoparser worker backend
cosmetics ────────> domain + source2-demo
media ────────────> domain
integrations ─────> domain
hlae ─────────────> typed plans + verified bundled runtime + launch contracts
platform-windows ─> Windows process, input and Media Foundation primitives
source-assets ────> bounded codecs + VPK reader

apps/demo-worker ─> demo + domain
apps/web ── Tauri invoke/raw IPC/private media protocol ──> apps/desktop
```

## Editor module ownership

The Project workspace follows the same durable separation visible in mature non-linear editors,
without copying their framework-specific command hierarchies:

- `domain/editing/ProjectTimeline.tsx` renders the Timeline and owns the lifecycle of an active
  direct-manipulation gesture. It does not own another Editing Document or revision history.
- `domain/editing/timelineSelection.ts` derives Human Selection facts from the current Editing
  Document and selected clip identities. Track-select tools, locked-track filtering, link/group
  eligibility and contiguous Story selection use this one Interface.
- `domain/editing/timelineEditing.ts` and `timelineInteraction.ts` own frame-snapped edit semantics.
  They return candidate Timeline Clips and Tracks; they do not persist pointer-move intermediates.
- `domain/editing/humanTrackEdit.ts` completes the shared Human Edit: it expands Sync Lock,
  applies sequence-marker ripple and selects Project Patch scope for Timeline gestures, Source
  insertion and cross-track movement. These callers submit their direct track changes without
  independently choosing which ripple side effects to include.
- `design/timeline` is the only time geometry. Ruler, playhead, zoom, scroll and gesture calculations
  consume it rather than introducing percentages or page-private coordinate systems.
- `TimelineProgramMonitor.tsx` consumes Timeline Transport and materialization. It does not own
  playback position, selection or media source switching policy.
- `ProjectWorkspacePage.tsx` composes the panels and translates one completed Human Edit into one
  revision-bound Project Patch. It does not reimplement edit geometry.

### Timeline navigation and transition contract

- Wheel input belongs to the whole Timeline panel (including ruler and track headers): horizontal
  scroll is the Windows default, `Ctrl` temporarily scrolls tracks vertically without falling
  through to the other axis, `Alt`+wheel zooms around the pointer, `Page Up`/`Page Down` pans one
  page, `+`/`=`/`-` zoom, `\` fits the sequence, and the bottom zoom bar pans from its centre and
  zooms from either edge without moving the playhead.
- Playback uses page-scroll when the playhead leaves the visible page; paused navigation minimally
  reveals a moved playhead. Dragging the playhead is frame-aligned, and holding `Shift` temporarily
  snaps it to clip edges and markers independently of the `S` snapping toggle.
- Implemented Premiere-style shortcuts include `Left`/`Right` (1 frame) and `Shift`+`Left`/`Right`
  (5 frames), `S` (snapping), `Ctrl+K` / `Ctrl+Shift+K` (split), `Alt+Left/Right` (nudge),
  `Ctrl+Alt+Left/Right` (slip), `Alt+,`/`Alt+.` (slide), and `Ctrl+Alt+M` (delete marker).
- Transitions are selectable Timeline objects across all four canonical `TimelineClip.transitions`
  channels whose rendered width equals their duration; dragging an edge previews live and commits
  one Project Patch on release. FlexLayout owns only personal workspace geometry and never contains
  Project Head or Timeline content; popout windows are disabled so media and transport authorities
  remain in one WebView. Portable packages use `.vcep` (`vibe-cs-editor`).

The reference comparison is source-based rather than visual analogy:

- [Kdenlive TimelineModel](https://github.com/KDE/kdenlive/blob/0afbdde30921cc1e01ae6a55e83cdb7a55e78d74/src/timeline2/model/timelinemodel.hpp)
  is the single modification entry point, while
  [TimelineController](https://github.com/KDE/kdenlive/blob/0afbdde30921cc1e01ae6a55e83cdb7a55e78d74/src/timeline2/view/timelinecontroller.h)
  owns selection and view state and `monitor/` remains separate.
- [Olive](https://github.com/olive-editor/olive/tree/7e0e94abf6610026aebb9ddce8564c39522fac6e/app)
  separates project nodes, Timeline panels, coordinate logic and undo operations.
- [Shotcut](https://github.com/mltframework/shotcut/tree/3cfd48ba16967d524e75d1197d103a246377a1a8/src)
  separates multitrack models, Timeline commands and the dock/view host.
- [LosslessCut useTimelineScroll](https://github.com/mifi/lossless-cut/blob/5af02818fbf0738782e5ac13a4407218b80cc504/src/renderer/src/hooks/useTimelineScroll.ts)
  confirms that wheel policy can leave the visual Timeline, but its wide callback Interface is not a
  template to copy. Vibe CS extracts a viewport Module only when scroll, zoom and ruler policy can sit
  behind one smaller Interface while retaining `design/timeline` as the sole geometry.
- [OpenCut's current native Timeline](https://github.com/OpenCut-app/OpenCut/blob/400f097becba5db0fbc305d5a65348cb81c20356/apps/desktop/src/panels/timeline.rs)
  is still a placeholder and is not used as an architecture authority.

Kdenlive, Olive and Shotcut use local undo command structures because their mutable editor models
need them. Vibe CS does not add a parallel command-class or undo hierarchy: Project Patch, Project
Head and Change Group already form the one edit and undo authority.

- `domain` contains serializable records, validation and errors and performs no I/O. The current
  evidence-annotation contract binds editable user text, free-form tags and open/resolved state to
  one immutable `demo_id/evidence_id/round/tick` locator. The separate review-metadata contract
  models the CS Demo Manager-style Comment/Tags surfaces for Demo, canonical Player Steam64 and
  exact current-source Round identities; it is not an alias for Evidence Annotation.
- `storage` owns the current SQLite schema, explicit transactions, project snapshots, jobs, library
  records, durable analysis attempts and their bounded events, evidence and player-match projections,
  canonical evidence annotations, the shared review-tag catalog and Demo/Player/Round review metadata,
  and the Activity query over its four authoritative sources. Activity summary,
  filtered total and page rows come from one SQLite transaction; there is no materialized Activity
  table or compatibility view. An exact Activity read resolves one canonical lowercase
  `<kind>/<uuid>` against only that kind's authoritative source and calculates retryability and result
  availability in the same transaction; malformed or retired locators are invalid and a UUID from
  another kind is not a match. Every analysis result is bound to the exact completed producer run by
  a composite foreign key. Annotation creation verifies the locator against
  `evidence_search_items`; Demo deletion cascades to annotations.
- `demo` owns safe discovery, ZIP extraction, hashing, Source 2 parsing, entity replay, insights,
  heatmaps, highlight classification and narrowly bounded malformed-demo repair planning.
- `cosmetics` inspects and rewrites a fixed set of observed Source 2 entity fields to a new demo.
- `source-assets` provides bounded read-only VPK v2 access, overview parsing and compiled radar
  texture decoding, plus localized cosmetic catalog and inventory-image extraction.
- `media` links the FFmpeg libraries through `ffmpeg-next`, owns in-process container inspection,
  audio waveform decoding, bounded RustFFT rhythm analysis and advisory beat-alignment planning,
  and executes render plans as native codec/filter graphs. It never invokes a command shell.
- `integrations` isolates Steam HTTP, Steam AppID-based installation discovery and
  OpenAI-compatible HTTP.
- `hlae` owns bounded movie plans, verified bundled HLAE runtime checks, deterministic bundle
  export, offline-only custom-loader invocation (`-insecure -afxDisableSteamStorage` with isolated
  `USRLOCALCSGO`) and the post-launch handshake protocol. It never invokes a shell and does not
  execute HLAE itself.
- `platform-windows` owns process discovery, foreground verification, typed Unicode input, direct
  process launch and Media Foundation capability/timing primitives.
- `renderer` owns the native in-process wgpu 3D preview and replay renderer, consuming `source-assets`
  directly and presenting into desktop viewports without a browser WebGL engine.
- `application` owns use-case validation, status mapping, bounded uploads and media reads,
  active-task tracking and Activity API mapping. Activity filtering, counting and
  paging stay at the storage boundary: a kind-specific query reads only that authoritative source;
  a cross-kind query filters, orders and windows each source before the final merge, ordered by
  `updated_at DESC, activity_id ASC`. Retryability and exact result availability are calculated only
  for the download, recording and analysis rows in the returned page. The aggregate result is not an
  event-history store, a materialized unified table or a general database cursor; exact analysis-run
  detail reads its separate bounded event source. A failed or cancelled persisted Steam download
  exposes retry only when it is the latest eligible attempt, the match is not downloaded, the
  current Steam ID and 32-character
  hexadecimal Web API key are syntactically valid, and the record belongs to that current account.
  Activity is private to the desktop process.
- `agent` owns one in-process Rig model/tool loop, provider URL policy, streaming limits,
  checkpoint prompt framing and **10 orthogonal tools** (`read_workspace`, `manage_demos`,
  `read_demo_evidence`, `manage_players_and_reviews`, `manage_projects`, `manage_media`,
  `replace_story_timeline`, `edit_project`, `control_workspace_ui`, `request_confirmation`). The
  loop has no product-defined total turn or tool-call ceiling; explicit cancellation and the
  desktop watchdog own liveness. There is one complete tool catalog and one prompt; no Guide/Edit/HLAE
  runtime modes. The model has no filesystem, shell or process execution tool.
- `desktop` owns Agent Context Assembly. It reads the one durable `AgentSession`, excludes the
  active user/streaming placeholder, compacts completed tool evidence and HITL decisions, and
  passes only that host-owned history to `agent`. The webview sends `sessionId`, the current
  instruction and Workspace View State; it never authors model history.
- The Desktop host owns Agent turn persistence as well as execution. One supervised turn begins its
  user entry and assistant placeholder atomically, retains bounded completed tool evidence, then
  persists terminal state in SQLite before the renderer receives completion. Concurrent human and
  Agent edits are protected by optimistic `base_revision` checks without UI-wide write locks. Cancellation, Channel loss and dropped IPC waiters leave that persistence owner alive;
  startup resolves interrupted turns. The renderer only sends intents and projects host results;
  human HITL decisions retain their append Interface.
- Project context is progressively disclosed. The Current Turn Checkpoint and
  `read_workspace(detail=summary)` use the same typed host projection: exact revision and material
  counts plus bounded, selection-prioritized track and clip inventory. Truncated marker inventory
  has revision-bound `detail=markers` pages; full-list replacement requires every page from one
  revision. The initial model request never serializes the full Editing Document. Exact editable
  fields require `detail=timeline` and may be filtered by track or clip identities. Demo evidence
  and cinematic context remain bounded targeted reads; they are not eagerly duplicated into every
  turn. This keeps the model's attention on the
  smallest high-signal context while the host retains full canonical state.
- Agent edits apply directly to the canonical Project through revision-bound `ProjectPatch` (`edit_project`) or the
  high-level atomic `replace_story_timeline` operation and produce one Change Group. External
  Executions (recording, export, isolated CS2 demo playback, cosmetic demo rewrite, destructive
  deletes) only create inline HITL requests via `request_confirmation`, and the human confirmation
  path—not the model—starts the durable operation.
- Project Media's `从 Demo 创建剪辑` action opens Demo Library with the current Project target;
  choosing an analysed Demo continues directly into Replay selection. A human marks source In and
  Out around the chosen player, then creates one Planned Timeline Clip in that Project through the
  same `ProjectPatch` path used by every other manual edit. The selected tick rate determines the
  real Timeline duration; no second clip library or pre-timeline plan is persisted.
- `runtime` composes concrete analysis, review, player, cosmetics, export, HLAE recording,
  integration, media, cache and source-asset adapters.
- `application/project_delivery` resolves Delivery Gate evidence and prepared render inputs from
  one confirmed Project snapshot. It selects the exact existing source media, including a successful
  full nested Sequence preview even when a newer attempt failed. The render Adapter consumes that
  snapshot and source selection without reopening Project Head; delivery status uses the same
  resolver. An unavailable enabled source blocks both readiness and execution.
- `application/recording_materialization` owns Take attachment while a recording runs and after it
  ends. A terminal recording releases the capture session cleanly and retries transient revision
  conflicts, and startup resumes published work after runtime job recovery. Existing fingerprints
  and receipts protect newer Capture Intent, replacement Takes and human undo. Recording and
  Activity reads have no repair side effects.
- `domain/editing/usePreviewVideoSeek` owns native video readiness and latest-target seek
  coalescing for Program media, rendered previews and Multicam angles. Each Adapter retains its
  transport authority and presented-frame policy; metadata and seek completion retry the newest
  requested frame through one Interface.
- `desktop` owns application-data resolution, Tauri managed state, IPC, the media protocol and
  process lifecycle.
- `web` keeps DTOs at the desktop command seam and uses feature-local state for analysis, queue,
  editor and settings workflows. Library query and current column-visibility state are URL-owned;
  the canonical Timeline Inspector edits Capture Intent alongside clip timing and can explicitly
  return an attachment to Planned for re-recording; terminal recording activity refetches the same
  Project Head and Project Media query rather than maintaining a second materialization cache.
  The column contract accepts only unique keys for fields present in the current DTO and exposes
  unavailable data such as file size as a capability gap instead of a placeholder column. Search,
  filter, stable sort and page selection stay at the SQLite boundary and never imply a client-side
  full-library sort. Library batch Analysis selection keeps at most twelve explicit canonical IDs in
  component state across page, page-size, sort, column and view changes; search, map or lifecycle
  changes clear it. It never means every filtered row. Before navigation, the client refetches each
  exact Demo and verifies its identity and current analyzable lifecycle; a partial rejection stops for
  explicit confirmation, while a non-404 read failure fails the whole preflight. Match History
  similarly owns one exact `q/page/page_size` URL contract; result-set changes reset the page, and an
  asynchronous response is committed only while its request still matches the current URL and has not
  been cancelled. The player directory reads a persistent SQLite player-match projection instead of
  scanning or deserializing a bounded Demo catalog in runtime memory. Analysis completion validates
  unique canonical Steam64 identities and finite non-negative ADR/K/D values, then commits
  `player_match_items`, `player_match_projection_state`, the result/evidence projections and Demo
  `ready` state in one transaction. Queries admit only a projection whose recorded analysis timestamp
  and player-row count still match the authoritative analysis; search, enum-selected stable sort,
  count and pagination remain at the SQLite boundary. Directory, profile, match-page and comparison
  responses all expose `projected_demos`, `total_analyses` and `projection_complete`. An absent exact
  player is `404` only when coverage is complete; incomplete coverage makes absence unavailable rather
  than turning a partial projection into a false not-found result. A profile returns at most 32 stored
  aliases while `aliases_total` reports the complete distinct total.
  Player match dates are read by joining the current Demo row, not copied into the projection:
  nullable `match_date`/`last_match_date` mean a trusted competition time, while required
  `cataloged_at`/`last_cataloged_at` mean local catalog time and never substitute for it. Known match
  dates sort first; catalog time is only a stable fallback among unknown dates, which the UI labels
  unavailable. The current-only comparison route requires two distinct valid Steam64 IDs, returns
  them in request order and never returns a partial pair. The strict Player URL owns
  `q/page/sort/direction/player/compare/matches_page/maps_page/heatmap_map/heatmap_kind/inspector`;
  only `inspector=1` means open. Search
  debounce and server page correction replace history, user selection/paging/sort actions push it,
  and Reload/Back restore the exact single-player, ordered-pair and compact-drawer state. The UI keeps
  at most two explicit IDs, replacing the oldest when a third is selected; exact reconciliation removes
  only identities proven absent. This is explicit selection, not select-all or a filtered-set promise.
  Evidence Search has an exact participant filter that matches an actor, target or indexed highlight
  victim by normalized player ID or name. The Player profile uses that persistent query for a first-ten
  cross-match evidence preview with total/index completeness, Round/Replay links that retain the
  inspected player, and a link to the exact full search; it is not a complete profile analytics model.
  The same profile can request one exact map-scoped cross-match heatmap. Its read model reuses the
  producer-bound Evidence Search projection: completion stores finite attacker and victim role
  coordinates, while the query admits only evidence and player projections whose producer timestamp
  and row counts still match the current Analysis. Kills use the canonical attacker coordinate and
  deaths use the canonical victim coordinate. Responses are capped at 5,000 points; an over-limit
  response reports the exact total but returns no partial point set. The renderer loads the complete
  bounded artifact once, filters kill/death visibility locally so relative fallback coordinates do not
  drift, and keeps every point bound to exact Demo/evidence/round/tick/player Round and Replay URLs.
  A verified local radar transform is preferred; otherwise the UI labels an aspect-preserving relative
  coordinate plane and does not infer visibility, paths, regions, map control or win probability.
  Evidence Search also exposes canonical
  annotation records through a global index whose URL owns bounded `q/tag/state/page` selection and
  whose rows deep-link back to Round or Replay. Canonical Highlight cards read the same records,
  distinguish unavailable annotation state from a true zero, show open/resolved summaries and reuse
  the existing annotation CRUD drawer; successful mutations refresh the card even if the drawer was
  already closed. This is not an accepted/rejected review queue. The Openings workspace is a
  deterministic projection of the loaded analysis: it
  accepts only the earliest kill by tick in each round, resolves both participants through canonical
  player IDs, and marks the round unavailable when that first event cannot be verified. Its 10-by-10
  directional matrix is row-actor/column-target; selecting a cell filters the same canonical atomic
  evidence. It never promotes a later kill or infers trades, KAST or rating.
  Match Overview, Duels and Players share `openingEvidence`: the earliest kill is selected before
  identity resolution, unique names resolve to canonical player IDs, and ambiguous or missing
  participants remain unavailable. Duels shows verified rows plus the unavailable count; exact
  team and player opening totals are unavailable when any observed opening cannot be verified.
  Man Advantage Review is a separate current-analysis projection. It requires two stable five-player
  summary rosters, one exact ten-player roster for every uniquely numbered round, one in-bounds
  canonical round-end, unique canonical event IDs and resolvable death targets. It starts each round
  from the roster and subtracts parsed death targets; deaths at one tick are one atomic transition,
  an actorless death remains attributable only to its target, and a team kill decrements the target's
  team. A repeated target or duplicate same-tick target makes that round unavailable. Its two-by-two
  matrix is first-lead Team A/B by final winner Team A/B. This is a remaining-uneliminated projection,
  not health/alive/disconnect evidence, a win probability, trade, KAST or rating.
  Objective Review is another deterministic current-analysis projection over the exact producer-bound
  Analysis document emitted by the existing pinned demoparser worker; it adds no parser field, schema or
  spatial decoder. It requires stable five-player Team A/B summary rosters, one exact ten-player roster
  for every uniquely positive-numbered source round, one canonical plant in each published plant round,
  one unique in-bounds `round_end` at or after that plant, and nonblank event IDs that are globally unique
  for every published atom. The canonical window is inclusive:
  `plant.tick <= atom.tick <= round_end.tick`. Atoms sharing a tick are one atomic group; source-ID order
  makes rendering deterministic but never claims an order within that tick. The planter must be a
  canonical T-side player, every non-null combat actor and every target must resolve through the exact
  round roster, a defuse actor must be canonical CT, and an explosion actor is either null or canonical.
  Any recognized actor, target, terminal or round-winner side alias that is present but null, invalid,
  internally conflicting or inconsistent with roster truth makes the round unavailable. A terminal
  event must be unique, inside the plant window and consistent with the verified winner; its absence is
  presented only as no canonical terminal recorded.
  Objective Review publishes canonical plant, kill, damage, defuse, explode and distinct actorless
  `round_end` atoms. Raw site metadata is accepted only as a non-negative safe-integer number or bounded
  decimal string and is labelled as a raw code, never as bombsite A/B or spatial evidence. Round, Replay,
  Watch and Production actions are rebuilt from the current source; Add requires a canonical actor, so
  the `round_end` boundary has no POV action. This projection does not infer retakes, saves, trades, KAST,
  rating, bomb position or within-tick chronology.
  The Team Round workspace is another deterministic projection. It opens only when two exact
  five-player summary rosters and every exact ten-player round roster prove stable Team A/B identity,
  teammate/opponent sides, an A/B winner and an in-bounds canonical `round_end`. Its 2-by-2 cells are
  Team A/B by T/CT and report round wins over rounds played, never a win rate. A selected cell filters
  kills plus the same canonical round-end evidence; raw T/CT summaries fail closed and no organization
  entity is inferred. Team Economy reuses that exact stable-match context. It accepts only unique,
  in-round purchase events with a canonical actor; any explicit event-side field must agree with the
  actor's roster side. Its four Team A/B by T/CT cells report rounds, accepted purchases, item counts
  and only explicitly decoded non-negative cost. Missing cost retains the purchase count while making
  spend partial and null. The detail table is bounded to 50 rows, the cell preview shows the three most
  frequent item groups plus a remainder, and evidence actions are rebuilt from the canonical source so
  a forged cost cannot create an executable action. Clutch Review is likewise a current-analysis
  projection: it accepts a highlight
  only when an exact win/attempt outcome, one unambiguous `1vN` tag, canonical player and round,
  in-range ticks and opponent relationships all agree; inconsistent candidates are rejected rather
  than coerced into a scenario. Production previews the bounded persisted Activity read model rather
  than mock progress. Outputs treats staged cleanup as an independent recovery capability, so a
  true-zero output collection can hide collection controls while retaining that action. An export row
  with a source project links to the Editor by exact project ID; an absent requested project fails
  closed to an explicit notice and blank document instead of selecting another project.
  Analysis navigation preserves an exact `run=<uuid>` identity for a started or explicitly selected
  attempt. Durable run state and `available_actions` remain Rust/SQLite authority; the renderer does
  not reconstruct a second lifecycle. A completed result is fetched through the producer-bound run
  endpoint; an already-ready Demo opened without a
  run can still use the Demo result route, whose row is producer-bound in storage. Activity uses
  `analysis:<run_id>`, displays the persisted stage, input fingerprint, error and ordered events, and
  starts retry as a new run without rewriting the failed or interrupted attempt. It never invents an
  analysis percentage. Activity selection is independently URL-owned as
  `activity=<kind:canonical-lowercase-uuid>` and is read through the exact endpoint even when the
  selected row is outside the current search, filter or page. The strict client parser binds kind,
  activity ID and job ID to the request. The exact observer retains the last good item during transient
  failures, backs off from 1.5 seconds through 15 seconds, treats 404 as unavailable without selecting
  another row, and aborts stale requests on context change or unmount. Production's recent rows use
  the same exact deep link. Action responses may select a newly created durable task, but a late
  response cannot hijack a changed or unmounted selection, and a queued action receipt is dismissed
  once that exact task advances to a different persisted status or stage.

Platform commands and process spawning do not appear in route handlers or domain records.

## Runtime data

The desktop host uses Tauri's per-user application-data resolver. The resulting tree is created lazily:

```text
<data-dir>/
  vibe-cs.db
  worker-tasks/
  uploads/
    demos/
    assets/
  downloads/steam/
  exports/
  recordings/
  cosmetics/
  proxies/
  packages/
  package-uploads/
  portable-assets/
  playback-cache/
  replay-cache/
  avatar-cache/
  runtimes/
    hlae/
      v2.193.2/
  recovery/
  cleanup/editor-projects/
  .output-trash/
```

Configuration, projects, jobs, cosmetic plans and library metadata live in SQLite. External source demos and media
files are read-only; browser uploads and imported portable-package assets become managed files.
Temporary files are created in the target filesystem and become visible only after validation and
an atomic or no-clobber publication step. Replay and avatar caches have entry and byte ceilings;
proxy ownership and cleanup are persisted explicitly.

Analysis attempts live in current-only `analysis_runs` rows. A run carries one required nullable
SHA-256/size pair, exact status and stage, a required nullable terminal error, and created/updated
timestamps. `analysis_run_events` is ordered from sequence zero, permits at most 32 rows per run and
bounds event detail and terminal error to 2,000 characters. Its message-code/stage pairs are fixed to
`input_validation_started`, `input_verified`, `parser_started`,
`projection_started`, `completed`, `failed`, `interrupted` and `cancelled`.
`analyses.producer_run_id` and its completed producer status bind a result to that exact attempt;
Demo ID alone is not sufficient provenance for the run-result endpoint.

Player-match projection state is also current-only SQLite data. A zero-valid-player analysis still
writes its projection-state row, so completeness is not inferred from the existence of player rows.
Replacing or deleting an Analysis removes its player projection through the same transactional or
foreign-key boundary; no startup scan of serialized Analysis documents is the normal query path.

Evidence annotations also live in SQLite as current-schema records. Their body, tags and review
state can change without changing the canonical locator. They survive a normal desktop restart,
are page-queryable with bounded `q`, tag, review-state, Demo and evidence-ID filters, and are removed
with their owning Demo. The server query contract is implemented and tested, and the global
annotation-index UI exposes `q/tag/state/page`, pagination and Round/Replay links. In the fresh
`app.vibecs.currentaudit-workflows` product check, one canonical M1 Highlight annotation was created,
its card summary refreshed to one open review, and the exact body and tags were read back after a full
application restart. That check does not establish a non-empty or multi-page global-index gate, and
the close-during-pending race remains a deterministic test rather than a visual observation.
Annotations are not aliases for the older Demo remark field, an algorithmic highlight tag, or an
Agent thread; Agent, Round, Editor, Library and Player-profile review surfaces still do not all
consume them.

CS Demo Manager-style Comment/Tags use a separate current-only SQLite model. `review_tags` is the
shared catalog. Demo assignments remain attached to the Demo catalog identity; Player metadata is
keyed by one canonical Steam64 and therefore survives Analysis replacement; Round metadata is keyed
by `demo_id/source_sha256/round` and is readable or writable only when the current completed producer,
Demo fingerprint and unique round all agree. A same-ID content replacement therefore cannot carry an
old Round comment onto different bytes. The renderer uses one strict, abortable editor for Player and
Round subjects, while Library retains the Demo editor. Evidence Annotation continues to bind one
canonical evidence locator and open/resolved state; it is a Vibe-native review workflow and is not
counted as CS Demo Manager Comment/Tags parity.

## Command and task flow

The application dispatcher validates identity and command shape before calling a narrow port. A concrete runtime port
loads persistent state, performs filesystem/network/process work through a bounded adapter and
persists the resulting domain record. The React client never chooses an arbitrary executable,
remote avatar origin or LLM evidence document at request time.

Analysis uses one current-only durable attempt contract:

```text
validating_input -> parser_queued -> parser_running
  -> projecting -> completed
          |             |
          +-------------+-> failed
          +-------------+-> interrupted on startup recovery
          +-------------+-> cancelled after owner cleanup
```

`POST /api/demos/{demo_id}/analysis-runs` atomically creates the run, its sequence-zero event and the
Demo `analyzing` lifecycle, then returns `202` after a background owner has accepted the claim. A
duplicate start returns the already-active run and does not start a second parser. The owner validates
and binds the source-path SHA-256/size before parser admission, records `parser_started` only after the
parser task/process starts, checks source metadata before projection, then atomically commits the
completed run/event, producer-bound analysis and evidence projection, and Demo `ready` state. Exact
state is read through `GET /api/demos/{demo_id}/analysis-runs/active`,
`GET /api/analysis-runs/{run_id}` and `GET /api/analysis-runs/{run_id}/result`; the last endpoint never
returns a result produced by a different attempt.

`POST /api/analysis-runs/{run_id}/cancel` addresses one exact active run. The process-local owner
registry moves that owner from Running to Cancelling, signals validation/parser/sidecar work and waits
until those futures/processes have stopped and request/response/repair artifacts have been reaped.
Only then does SQLite atomically persist terminal `cancelled`, the reserved terminal event and a
truthful Demo lifecycle; an owner already in Committing rejects late cancellation with `409`. Concurrent
requests against the live owner share its terminal result; a later request for an already-cancelled exact
run idempotently returns the persisted detail without requiring an owner. Other terminal states and an
active run without its exact owner return `409`. Cleanup debt, an owner panic or permanent persistence
failure returns a non-success response and is reconciled as failure where storage remains writable;
it is never reported as a successful cancellation. A latest cancelled attempt is retryable as a new
run, leaving the cancelled run and its events unchanged. Activity exposes cancelled as its own summary,
filter, row and Inspector state rather than grouping it with failure.

On startup, queued/running analysis attempts become `interrupted` with a durable terminal event. A
Demo moves to `failed` only if it is still owned by that attempt's `analyzing` lifecycle; a concurrent
`missing`, newly discovered fingerprint or ready result is not overwritten. Ownerless indexing or
analyzing Demo lifecycle is also terminalized. If either durable recovery read/write fails, runtime
composition fails and the desktop does not begin serving an unrecovered active attempt.

Analysis still has no heartbeat/lease or synthetic percentage, and cancellation is not generalized to
other job kinds by this contract. A hard host crash can still leave an OS worker process or
request/response/repair artifacts in `worker-tasks/`; startup run recovery does not prove those
physical artifacts were reaped.

Recording, export and Steam-download records are persisted and queried through Tauri commands. Cancellation is
cooperative and job-scoped. A normal lifecycle is:

```text
queued -> preparing -> running -> completed
                         |
                         +-> cancelling -> cancelled
                         +-> failed
```

Exports, recordings and Steam downloads left active by a stopped host are reconciled to a terminal
state on the next startup; capture and downloads are not resumed from an ambiguous point.
Background render/capture progress is read from persistent job records. The runtime state exposes
the durable active recording job ID separately from the richer job document, so the renderer can
still address cancellation while status hydration is pending or temporarily unavailable. Startup
recovery verifies job-scoped staging/publication evidence: a provably published output may complete,
while ambiguous running/cancelling work is terminalized. This is fail-safe reconciliation, not
continuation from an assumed capture tick.
Project recording starts through one stateless endpoint `POST /api/projects/{project_id}/record`
bound to `expected_revision` (optionally scoped to `clip_ids` and an `auto_export` chain), avoiding
intermediate server-side recording plan leases.
Creating a download retry is a new durable job transition, not mutation or continuation of the
terminal job. The old record remains available for diagnosis while the new queued job owns any later
progress. Before persisting that new job, the runtime revalidates the syntactic Steam ID/Web API key
requirements and exact account ownership. Missing configuration or a previous account's record is
rejected without creating a job or mutating the match record; this does not prove that the key is
accepted by Steam or that a later network request will succeed.

Demo content identity is current-schema, content-addressed truth: every non-null SHA-256 has one
catalog owner. Upload, local import, Watch discovery and Steam import validate bytes outside the
SQLite writer transaction, then atomically claim, merge or recover that identity. Replacing bytes for
one Demo invalidates its Analysis and dependent projections in the same transaction; a same-hash
duplicate cannot create a second owner. A Steam download claim creates the active job and moves its
match record to `downloading` in one immediate transaction while capturing any linked Demo identity.
Import and completion compare that claim-time identity and the verified path/hash/size again, so a
stale worker cannot overwrite a concurrently restored Demo or its completed Analysis. Job/record
terminal state commits together, cancellation wins over stale completion, progress is monotonic,
worker panic is supervised, transient terminal writes remain owned and retry with capped backoff, and
startup atomically terminalizes orphaned active downloads or fails composition.

Steam match time has a separate trust boundary. The current share-code synchronization supplies
`played_at=None` and never derives it from sync time, Demo catalog time or download time. Merge keeps
an existing trusted value and rejects conflicting known values; only an explicitly trusted
`played_at=Some(...)` may populate a Demo's nullable `match_date`.

Release demo parsing runs in a single globally-admitted, integrity-pinned worker process;
the desktop locks the worker and its parent across process creation, and the worker enforces parser
thread, segment, decompression and aggregate-event budgets. Development without a generated worker
manifest uses only the cooperative Source 2 parser in-process. Upstream demoparser already uses
Rayon; multithreading is therefore not a reason to carry a local copy. The worker defaults to the
audited vendored fork because the current release contract additionally requires deterministic
offline-generated inputs, hard resource limits, checked decode, `spectator_slot`/exact-roster and
identity output, and the reviewed performance envelope. A bare upstream Git revision cannot supply
that contract. The worker follows its event pass with a bounded selected-tick pass for exact round
rosters. `VIBE_CS_DEMO_BACKEND=cooperative` is the only explicit worker diagnostic override; Fast
parser errors are returned without retrying the cooperative parser. The in-process `DemoEngine`
default stays on the cooperative parser so cancellation never depends on interrupting an in-process
parallel parse. Fast statistics do not embed dense entity snapshots; replay and heatmap use
positioned events as their explicit sparse fallback.

Exact selected-round replay is a separate producer-bound operation rather than an implicit upgrade
of that sparse fallback. `GET /api/analysis-runs/{run_id}/replay/rounds/{round}/replay.bin` binds the
completed run, current Analysis and Demo SHA-256/size before the worker reopens that source and
samples the verified ten-player roster every 16 ticks plus canonical event ticks. Every frame must
contain exactly the same ten Steam64 identities with finite position/yaw and bounded health, armor,
life-state and economy values; weapon is explicitly nullable. Its cache key includes the source
fingerprint, producer run, round and sampling contract, and corrupt or provenance-mismatched entries
are rejected and regenerated. These are exact samples without interpolation; they do not prove
shots, visibility, audio, inventory or continuous movement between samples.
Agent cinematic context and non-POV HLAE camera planning consume this same selected-round artifact;
the Agent host reports the available sample count and rejects an unexecutable camera before the
Story Track is committed. Series-scoped `demo_id:highlight_id` tool identities are reduced to the
Demo's canonical highlight ID at that boundary, so later recording can recover the authoritative
round and clamp capture handles without a second ID interpretation.

The desktop, worker binary and worker manifest form one current release contract. They must be built
from the same source. A worker response missing a current required field is rejected; the unreleased
product does not add versioned response shells or fallback decoding for stale sidecars.

Movie capture is moving to an offline deterministic pipeline:

```text
confirmed edit evidence
  -> immutable HLAE bundle and launch profile
  -> verified managed HLAE + a newly created `-insecure` CS2 process
  -> authenticated in-game handshake
  -> bounded TGA frame sequence + game WAV in a job staging directory
  -> Windows Media Foundation H.264/AAC Sink Writer
  -> atomic MP4 publication
```

For an immutable same-Demo POV suffix, the runtime retains that authenticated process/socket/state
machine across Takes. The first Take uses the fixed compiled command schedule; after its publication
lease is acknowledged by storage, the host sends typed `advance_take` ticks/observer evidence and
the bridge executes only compiler-owned POV setup/start/stop commands. The final ACK sends
`finish_session` and closes the process once. Normal loader exit code 0 does not invalidate the live
CS2 session; a non-zero exit, observer drift or malformed control still fails the session closed.
Raw capture/config state is removed on finish or abort, while already published MP4s remain.

The managed HLAE runtime (`v2.193.2`) is prepared during desktop builds via `scripts/bootstrap-hlae.mjs`
and bundled as a Tauri resource under `runtimes/hlae/v2.193.2/`. Its pinned archive size and SHA-256
and every extracted file are revalidated before discovery or launch. The reviewed release signature
fingerprint is recorded as provenance; runtime PGP verification is not claimed. HLAE loader exit
success is only a transition to `HookHandshaking`; it never proves that the hook, demo, seek, or
capture succeeded. Those claims require typed messages from the job-scoped, loopback-only session
protocol.

The fixed CS2 launch profile also selects `-worldwide`. On China-region Steam installations an
unattended launch otherwise blocks inside engine2's Perfect World / Worldwide modal before any
`mirv_*` command can run; the host would then report a misleading bridge accept timeout. The flag
does not broaden capture beyond the existing `-insecure`, offline-Demo process boundary.

Local playback and recording share an atomic runtime-session state. Playback moves from a unique
launching token to an active token and then an exclusive stopping token without a guessed timeout;
recording owns the state for the persisted job lifetime. A verified stop is bound to that token and
exact child-process handle, and releases only the matching session after that process has
stopped. A stale completion therefore cannot stop or clear a newer playback.

Editor saves use an optimistic revision in an immediate SQLite transaction. The current document
and its bounded snapshot are written together. Proxy and package workflows keep generating/staging
state separate from ready state so a crash cannot make a partial media file look complete. Editor
URL selection is exact-current-only: `project=<id>` selects that project or reports that exact ID as
missing and initializes a blank document; it never falls back to the first available project.

## Safety boundaries

- IPC commands are registered explicitly, media paths stay inside the private protocol namespace,
  and upload targets are allowlisted before bytes are parsed.
- Multipart and archive names are reduced to safe relative components. Request, file, entry,
  expansion, compression-ratio and total sizes are bounded, and partial batches are rolled back.
- Secrets are accepted on write, redacted from responses and debug output, and preserved when a
  client sends a recognized empty placeholder.
- Steam profile/avatar and remote AI clients use constrained URL policies, redirects are disabled,
  time and response sizes are bounded, and response structure/MIME is validated before use.
- Recording, export, isolated CS2 demo playback, cosmetic demo rewrite, and output deletion use
  explicit human confirmation.
- HLAE always starts a new verified CS2 process with `-insecure -afxDisableSteamStorage` and a
  dedicated `USRLOCALCSGO` copy so CS2 never mutates global Steam configuration. It never attaches
  to an existing process, joins a network server, accepts arbitrary console text from the UI/agent,
  or treats a loader exit code as a capture handshake.
- Executables receive structured program/argument vectors. User values are not interpolated into
  a command shell or FFmpeg command string.
- External files are never deleted by a record-only action. Physical delete and rename are limited
  to canonical managed roots, reject symbolic links, and use staging/rollback where database and
  filesystem state must change together.
- Security-sensitive cache publication and editor quarantine/recovery keep operations relative to
  already-opened directory capabilities. Validation is not followed by a fresh ambient path lookup
  that could be redirected through a concurrently replaced junction or symbolic link.
- Multi-row writes, snapshot restore and conditional revision changes use explicit transactions.
- SQLite has one exact schema fingerprint for the current unreleased product. A non-empty database
  that does not match it is rejected with an instruction to use a fresh data directory; the runtime
  does not import, rewrite or upgrade earlier experimental data.
  Analysis terminalization retries only errors classified as transient. A permanent database-health
  failure stops cancellation/failure persistence at an explicit health boundary; there is no current
  quarantine mechanism that can guarantee removal of an active/no-owner row from a permanently
  corrupted database.
  Product audits that must preserve an earlier default data tree use a separate build-time Tauri
  identifier and fresh application-data directory. That isolation is not a migration or compatibility
  path.
