# Vibe CS Editing

Vibe CS turns CS2 Demo evidence into one durable video project. The Project owns a single revisioned editing document that both a person and the Agent can change.

## Language

**Project**:
A durable creative work with exactly one **Editing Document**, plus its evidence, recording progress, and delivered outputs.
_Avoid_: treating Agent Plan, Montage Project, or Editor Project as separate project kinds

**Project Head**:
The single persisted row that owns a Project identity, current revision, timestamps, and complete **Editing Document**. Conditional writes replace this document at one revision; no other document is an editing authority.
_Avoid_: separate plan, montage, or editor heads

**Editing Document**:
The authoritative revisioned multitrack timeline state of a **Project**. It is multitrack-capable from creation; human edits and Agent edits change this same document directly.
_Avoid_: Agent Plan, quick-edit copy, multitrack copy

**Editing Lens**:
A presentation of the same **Editing Document** with a particular level of editing detail. A lens controls visibility, not edit authority; changing lens never creates another Project or another editing document.
_Avoid_: mode conversion, project copy, unsynchronized mode

**Project Timeline**:
The unified design-system view that renders and directly manipulates every visible Timeline Track, Timeline Placement, marker, event, playhead, and Materialization from one Editing Document. It owns one frame-snapped geometry for ruler, scroll, zoom, seek, move, trim, keyboard nudge, and media resolution; one completed gesture submits one Human Edit and never creates a second editable timeline model.
_Avoid_: page-private timeline, duplicate percentage geometry, hidden track asserted only for tests

**Timeline Transport**:
The Project Timeline's single playhead, playback state, and seek command stream. The Program Monitor samples this transport and never exposes a second media progress bar or an independent time authority.
_Avoid_: deriving the playhead from a native video control, resetting to source time zero on clip selection

**Preview Media Pool**:
Stable clip-keyed media elements and decoded radar images retained around the Timeline Transport. Seeks coalesce to the latest requested source time, the previous presented frame remains visible until the target is ready, and changing Timeline Clip identity never rewrites the visible media element's source.
Readiness belongs to a mounted media element and its current decoded frame, not merely a completed render job. Revisiting a rendered range requires readiness from the newly mounted element.
_Avoid_: selected clip directly replacing video src, loading fallback tearing down the prior map, React reconciliation at frame rate

**Ripple Edit**:
A Story Track move, trim, split, or delete that preserves clip order and closes downstream gaps in the same Human Edit. Free-position tracks do not inherit ripple semantics merely because Story does.
Explicitly Sync Locked tracks and enabled sequence-marker ripple share one cumulative Story time mapping, including multiple edit points and a return to zero offset after local changes.
_Avoid_: overlapping Story clips after drag, deleting without closing the narrative gap, applying ripple to every track kind

**Agent Panel & Global Agent Drawer**:
The conversation surfaces for Agent instructions, tool progress, External Execution confirmations, one-click Change Group undo, and Agent Cursor state. They operate across the whole app and beside every Editing Lens without owning a separate timeline or Project document.
_Avoid_: Agent-only project kind, separate Agent runtime

**Agent Session**:
The durable conversation record stored in SQLite (`agent_sessions` and `agent_session_entries`) combining user prompts, assistant replies, structured tool call receipts, and human HITL confirmation decisions. The Rust host atomically begins each turn and persists terminal state even if the renderer disconnects; startup marks interrupted turns as cancelled.
_Avoid_: synthetic post-edit delivery decisions, web-authored model history, a second chat runtime

**Agent**:
A first-class collaborator with full tool parity across Demo library, Match Analysis, Player stats, Media/Audio intelligence, Projects, **Editing Documents**, and live UI navigation. Reversible Project edits apply directly as undoable **Change Groups** protected by optimistic `base_revision` checks, without locking human UI controls; **Cross-Lens Changes** remain disclosed, revealable, and undoable in one click.
_Avoid_: distributed edit leases, mandatory accept/return review ceremonies, hidden edits

**Project Patch**:
A structured batch of identity-based Editing Document changes bound to a Project, `base_revision`, and declared scope. Storage validates the complete result in an immediate SQLite transaction, rejects stale `base_revision` conflicts, allocates new identities, and commits one **Change Group**.
_Avoid_: opaque full-document replacement, model-authored database identity

**Human Edit**:
A precise direct manipulation made through the unified editing interface, such as trimming, moving, keyframing, or mixing. Human Edits and Agent edits share document validation, `base_revision` optimistic concurrency, revision history, and undo semantics.
_Avoid_: locking out human controls while the Agent thinks

**Cross-Lens Change**:
An Agent edit to content or settings not visible in the current **Editing Lens** (for example, multitrack overlays or keyframes while in the simplified Quick lens). The interface discloses the change, offers a shortcut to switch to the Pro lens, and supports one-click undo.
_Avoid_: silent hidden mutation, treating lens as permission

**External Execution**:
An operation outside reversible document editing, including CS2/HLAE recording, final MP4 export, isolated CS2 playback, cosmetic Demo file generation, or destructive deletion. External Execution always pauses at `awaiting_confirmation` and requires explicit human approval.
_Avoid_: auto-starting external processes or destructive deletes without confirmation

**Change Group**:
One atomic, reversible set of edits appended to the **Editing Document** revision history, authored by a person, an Agent tool call, or system Take attachment. Undoing a Change Group appends an inverse Change Group and rejects conflicting overwrites cleanly via revision and field checks.
_Avoid_: actor-specific history, destructive revision rollback

**Human Selection**:
The clip, track, time range, and **Editing Lens** a person is inspecting. Agent background work never steals it.
_Avoid_: Agent-owned selection, selection stolen by background work

**Agent Cursor**:
The Project location the Agent is currently reading or changing. It is distinct from **Human Selection** and remains visible as progress even when the person is inspecting elsewhere.
_Avoid_: hidden operation location, reusing Human Selection

**Follow Agent**:
A view preference that scrolls and changes Editing Lens to reveal the **Agent Cursor**. Disabling it changes only the person's viewport, never the Agent's edit authority or progress.
_Avoid_: mandatory focus stealing, pausing the Agent when the user looks elsewhere

**Workspace View State**:
Personal presentation state for one Project workspace, including Editing Lens, Human Selection, playhead, zoom, scroll, expanded tracks, panel layout, Agent Panel visibility, and Follow Agent. It may be restored locally but never advances the Project Head revision.
_Avoid_: storing view state in the Editing Document, shared selection

**Timeline Clip**:
An ordered editing intention in the **Editing Document** with separate **Capture Intent** and **Timeline Placement**. Its identity survives recording, Take selection, lens changes, and accepted Agent edits.
_Avoid_: using separate shot, montage clip, and editor clip identities for the same intention

**Capture Intent**:
The Demo evidence, tick range, target identity, camera, POV, and presentation settings that define what must be recorded for a **Timeline Clip**. Its fingerprint determines Take compatibility.
_Avoid_: timeline position, trim, transition, effect, or mix settings

**Timeline Placement**:
How a **Timeline Clip** uses material inside the Editing Document, including track, timeline position, source range, speed, transitions, effects, keyframes, mix, and enabled state. Placement edits do not change Take compatibility unless they require media outside the Take's real coverage.
_Avoid_: recording specification, Demo evidence identity

**Compatible Take**:
A Take whose capture fingerprint satisfies the current **Capture Intent** and whose media coverage contains the requested **Timeline Placement** source range.
_Avoid_: stale Take fallback, synthetic frame extension

**Story Track**:
The default primary video track that carries the Project's narrative sequence. The Quick lens and Agent Panel emphasize it; the multitrack lens reveals it alongside every other track.
_Avoid_: quick-edit timeline, Agent-only shot list

**Take**:
A recorded media result that can materialize one **Timeline Clip**. A Take is media evidence, not a second timeline entry unless a person explicitly inserts it.
_Avoid_: recorded flag, replacement project

**Materialization**:
The derived relationship between a **Timeline Clip** and usable media, such as unrecorded, recording, recorded, stale, or failed.
The application owns Take attachment from publication through completion and restart. It attaches published outputs while capture is still running, retries revision contention cleanly, and uses existing receipts to preserve manual undo and prevent repeated attachment. Reading recording or Activity state never mutates Project Head.
_Avoid_: persisted recorded boolean

**Delivery Gate**:
The completeness rule for final export. Every enabled **Timeline Clip** must have compatible materialization; draft preview may show placeholders, but final export never omits or substitutes unresolved clips.
The gate resolves the confirmed Project snapshot and its exact media into one prepared render input. Delivery status and execution share that resolution, including nested Sequence previews; the render Adapter does not reread Project Head after confirmation.
_Avoid_: best-effort export, silent skip, stale Take fallback

**Project Projection**:
Derived, rebuildable Project data used for search, lists, activity, materialization, or delivery status. A projection never accepts edits and never becomes a second editing truth.
_Avoid_: client-side project aggregation, editable read model

**Opening Evidence**:
The shared Match Analysis projection used by Overview, Duels and Players. It selects each round's earliest kill before resolving both participants to canonical player IDs. Missing or ambiguous identities make that opening unavailable; verified rows remain inspectable, while exact totals require complete evidence.
_Avoid_: promoting a later kill to opening, treating unavailable evidence as zero, view-specific opening selection

## Flagged ambiguities

- “剪辑单” currently means both an Agent Plan document and the visible timeline. Going forward it names the visible editing document or its review state, never a separate project kind.
- “快速剪辑 / 多轨精剪” currently names persisted project kinds. Going forward they are **Editing Lenses** over one Project; “Agent 辅助” becomes the **Agent Panel**, not a lens or project kind.
- “Agent 操作界面” means Agent Operations change the same visible Editing Document and report progress there. It does not require mechanically translating every Agent capability into a sequence of Human Edits or DOM actions.
- Existing pre-release Agent Plan, Montage Project, and Editor Project data is intentionally outside the new model. The product is unreleased, so the unified Editing Document replaces those roots without migration or compatibility behavior; see `AGENTS.md` release status.
- The rewrite includes every current editing action plus recording and export. “Avoid over-design” rejects speculative frameworks and redundant internal guards; it does not defer real existing product capabilities.
- The repository retains one implementation per capability. Legacy Plan, Montage, and Editor code is deleted when its callers move; no adapter or compatibility path remains in the product.
- CopilotKit / AG-UI is not a presentation dependency for the local workbench because it would duplicate the Rust Agent loop, Tauri stream, AgentSession, and HITL lifecycle.

## Example dialogue

> **Editor:** Put the Mirage one-tap before the Inferno defuse, then ask the Agent to tighten the opening.
>
> **Developer:** The reorder changes the Project's Editing Document. The Agent reads that same revision and proposes edits against those Timeline Clip identities.
>
> **Editor:** Lower the background music while I am in the quick lens.
>
> **Developer:** The Agent may change the hidden audio track directly, then reports a Cross-Lens Change with a link to reveal it in the multitrack lens and an undo action.
>
> **Editor:** Did opening the Agent create a different editing mode?
>
> **Developer:** No. The Agent Panel opened beside the current Editing Lens and continues to operate the same Editing Document.
>
> **Editor:** I cannot manually rebalance the entire story with one command. Can the Agent?
>
> **Developer:** Yes. Replanning the timeline is one Agent Operation that expands into many validated changes and one undoable Change Group; it need not exist as one Human Edit.
>
> **Editor:** Can the Agent start recording after fixing the timeline?
>
> **Developer:** No. The timeline fix applies directly as an undoable Change Group, while recording is External Execution and requires explicit confirmation.
>
> **Editor:** Do I need to convert the Project before adding graphics and layered audio?
>
> **Developer:** No. The Editing Document was multitrack-capable from creation; changing Editing Lens only reveals the additional tracks and controls.
>
> **Editor:** Can I keep inspecting or adjusting clips while the Agent is thinking or reading evidence?
>
> **Developer:** Yes. There is no UI-wide edit lease lock; concurrent writes are protected at commit time by `base_revision` optimistic concurrency.
>
> **Editor:** I want to inspect the opening while the Agent edits the ending.
>
> **Developer:** Turn off Follow Agent. Your Human Selection stays on the opening, while the Agent Cursor continues to report changes at the ending.
>
> **Editor:** I switched to the multitrack lens and moved the playhead. Did that create a revision?
>
> **Developer:** No. Those are Workspace View State. Only editing content advances the Project Head.
>
> **Editor:** The sixth clip failed to record. Will retry duplicate the first five?
>
> **Developer:** No. Their Materialization is already recorded, so the recording adapter schedules only Timeline Clips without a compatible Take.
>
> **Editor:** Can I preview before the retry finishes?
>
> **Developer:** Yes, with a visible placeholder. The Delivery Gate blocks final export until every enabled Timeline Clip has compatible media.
>
> **Editor:** Which document is saved when I change the timeline?
>
> **Developer:** The conditional write advances the Project Head and replaces its Editing Document. Search and status views update as Project Projections.
>
> **Editor:** I trimmed a recorded clip from seven seconds to four. Must I record again?
>
> **Developer:** No. That changes Timeline Placement inside the Compatible Take. Changing its Demo ticks, POV, or capture presentation would change Capture Intent and make the Take stale.
