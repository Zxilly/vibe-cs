# Agent and human collaboration

Vibe CS has one editing product model: a revisioned `Project` whose
`EditingDocument` owns every track and clip. Quick and Multitrack are UI lenses
over that document. The Agent is a panel in the same workspace, not a separate
plan, montage, editor, or conversion pipeline.

## Editing contract

- Human controls and Agent tools both commit `ProjectPatch` values protected by
  optimistic `base_revision` concurrency and produce linear, undoable Change
  Groups. Human editing controls stay interactive while the Agent thinks; stale
  concurrent writes fail cleanly at commit time.
- Human controls expose small timeline actions. The Agent additionally has the
  high-level `replace_story_timeline` operation, which stages and validates a
  complete Story Track before one atomic commit.
- The Agent may directly apply reversible edits. Each completed tool call and
  Change Group is shown in the panel; no separate proposal document exists.
- The Agent panel and Global Agent Drawer present one chronological conversation
  stream. Human messages, Agent text, live and completed tool calls, inline HITL
  requests, and final delivery actions stay in that stream rather than opening
  separate workflow or review pages.
- Every tool invocation receives one request-scoped stable ID before execution.
  The Channel projects `started` and exactly one terminal state (`completed`,
  `failed`, or `awaiting_confirmation`) under that identity. Terminal calls are
  persisted in the assistant turn; the live projection is handed to that
  durable turn before a background refetch, so the UI never flashes a stale
  “running” card after completion.
- HITL decisions are structured conversation entries bound to the originating
  `tool_call_id`. Unrelated human text cannot approve, reject, or dismiss a
  pending recording/export request, and reload preserves the decision link.
- Video playback and the tactical diagram share one docked left/right preview
  region. Their divider changes the width ratio; neither side is a floating
  window or a separate editing surface.
- Recording and final export are external executions. They always require an
  explicit human confirmation; reversible timeline edits apply directly and
  remain undoable.
- Capture Intent and Timeline Placement are separate. Placement-only edits keep
  a Take compatible; changing capture-producing fields makes it stale.
- Final export is fail-closed until every enabled clip has compatible media.
  Draft preview may show planned-media placeholders.

## Current Agent tools

Vibe CS exposes **10 orthogonal tools** with full app parity across Demo library,
Match Analysis, Players/Reviews, Projects, Media/Audio, Editing Documents, live
UI navigation, and External Execution confirmations:

1. `read_workspace`: reads live Project context, delivery readiness (`read_project_delivery`),
   editing references, markers, or targeted timeline slices with progressive disclosure.
   Its default `summary` response carries the exact revision, workspace lens,
   selection, track/clip inventory, markers and bounded material counts. A second
   read in the same Agent turn sees the Head produced by an earlier edit tool.
2. `manage_demos`: lists, searches, scans, imports, analyzes, tags, or inspects
   Demo records and analysis runs in the local library.
3. `read_demo_evidence`: queries authoritative persisted Demo analysis, highlights,
   round events, spatial/cinematic context, and camera feasibility.
4. `manage_players_and_reviews`: queries player directory/profiles/comparisons,
   manages review tags/metadata, and reads or updates canonical evidence annotations.
5. `manage_projects`: lists, creates, duplicates, or inspects Projects, Change
   Groups, and outputs.
6. `manage_media`: lists, imports, relinks, extracts audio, analyzes BGM beats,
   or computes advisory clip beat-alignment for project media assets.
7. `replace_story_timeline`: performs one Agent-only whole-story replan. It
   canonicalizes series-scoped highlight IDs before persistence and validates
   camera feasibility against the same replay/geometry contract used by recording.
   Compatible recorded Takes are consumed once by Capture Intent fingerprint;
   their clip identity and editor-only properties survive reordering, and any
   real-media duration shrink ripples through the replanned Story.
8. `edit_project`: applies revision-bound `ProjectPatch` operations (tracks, clips,
   markers, settings, effects, keyframes) or reverts a specific Change Group.
9. `control_workspace_ui`: navigates routes, switches Editing Lenses, seeks the
   Timeline Transport, or focuses clips/views in the active workspace without
   mutating Project Head.
10. `request_confirmation`: creates an inline HITL confirmation request for
    External Execution (CS2/HLAE recording, final MP4 export, isolated CS2 demo
    playback, cosmetic demo rewrite, or destructive deletion); it never launches
    external processes or destructive operations directly.

The Rig multi-turn tool loop has no fixed turn or wall-clock ceiling. Explicit
cancellation and a 90-second no-progress watchdog bound liveness. Text,
provider stream items, and tool lifecycle events all reset the watchdog;
useful long tool sequences are therefore not capped. Provider keys never cross
into the webview or tool output.

## Context assembly

- The durable `AgentSession` is the only conversation truth. The webview first
  persists the current user entry and streaming Assistant placeholder, then
  sends only `sessionId`, the current instruction and Workspace View State to
  the Desktop host. It never uploads a client-built model history.
- Tool lifecycle events remain in memory for the live Tool UI. The Assistant
  entry is written once when the turn completes, fails or is cancelled; the
  local Tauri stream is not treated as a reconnectable remote transport.
- The Desktop host builds model history from completed durable entries before
  the active turn. Assistant prose is bounded conversational context; completed
  tool calls and HITL decisions are compact host-owned evidence. Pending and
  streaming placeholders are excluded.
- Every turn begins with a bounded Current Turn Checkpoint containing the exact
  Project revision and a lightweight clip inventory. Full placement, effects,
  keyframes and other editable fields are loaded just in time through targeted
  tools, not replayed in every message.
- The host logs `model_history_messages`, `model_history_bytes` and the larger
  in-process `host_context_bytes` separately so input-token changes can be
  evaluated instead of inferred.
- Vibe CS keeps one single-agent Rig loop with 10 distinct orthogonal tools,
  avoiding a generic Tool Search dispatcher that would discard provider-side
  schemas and create a second validation surface.

This follows the smallest-high-signal-context rule and just-in-time retrieval
described in Anthropic's [context engineering guidance](https://www.anthropic.com/engineering/effective-context-engineering-for-ai-agents),
the targeted tool/output guidance in [Writing effective tools for agents](https://www.anthropic.com/engineering/writing-tools-for-agents),
and OpenAI's recommendation to maximize a single agent before adding orchestration
in [A practical guide to building agents](https://openai.com/business/guides-and-resources/a-practical-guide-to-building-ai-agents/).

## Model configuration

Kimi Code exposes both OpenAI- and Anthropic-compatible transports. Vibe CS
uses the existing OpenAI-compatible runtime so K3 shares the same tool loop,
stream events, cancellation, and error handling as other configured models:

```text
provider = kimi-for-coding
model = k3
base URL = https://api.kimi.com/coding/v1
parameter style = OpenAI
```

The API key is read by the desktop host from Vibe CS configuration or, in a
debug build, `VIBE_CS_AGENT_API_KEY`. Never put the key in browser code, command
arguments, logs, screenshots, generated bindings, or documentation.

## Tauri CDP development workflow

Debug Tauri must be started with a loopback CDP port so `agent-browser` can
inspect and operate the actual WebView2 UI:

```powershell
$env:VIBE_CS_CDP_PORT = '9341'
pnpm desktop:dev
```

`VIBE_CS_CDP_PORT` must be an unprivileged numeric port (`1024..65535`). Debug
builds append:

```text
--remote-debugging-address=127.0.0.1
--remote-debugging-port=<VIBE_CS_CDP_PORT>
```

Release builds ignore this development surface. Do not bind CDP to a non-loopback
address.

After the desktop window opens, connect `agent-browser` to that CDP endpoint and
test the real Tauri page. A valid UI gate includes:

1. page load and route identity;
2. browser console and page errors;
3. Project revision and optimistic `base_revision` conflict behavior;
4. Agent tool progress and direct timeline updates;
5. explicit recording/export confirmation;
6. final cleanup: close the desktop and verify the desktop, worker, CS2/HLAE,
   FFmpeg, and CDP listener are no longer running.

Browser mock mode is useful for layout work but is not evidence for Tauri IPC,
recording, export, or an end-to-end Demo-to-MP4 result.
