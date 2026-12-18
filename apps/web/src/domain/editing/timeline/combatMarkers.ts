import type { DemoTimelineEvents, TimelineClip } from '../../../shared/desktop/dto';
import { captureStartTick, clipLocalTimeAtSourceTime } from './interactionSpeed';

export interface CombatMarker {
  readonly id: string;
  readonly kind: 'kills' | 'deaths' | 'shots';
  readonly time: number;
  readonly tick: number;
  readonly clipId: string;
  readonly name: string;
}

/** Use the same source origin as tactical playback. Exclude the outgoing edge of a split. */
export function timelineCombatMarkers(
  clips: readonly TimelineClip[],
  events: Readonly<Record<string, DemoTimelineEvents | undefined>>,
): CombatMarker[] {
  const markers: CombatMarker[] = [];
  for (const clip of clips) {
    const { capture_intent: intent, placement } = clip;
    if (!intent || !placement.enabled || placement.frame_hold_source_time !== null) continue;
    const demo = events[intent.demo_id];
    const player = demo?.players[intent.player_id];
    if (!demo || !player) continue;
    const origin = captureStartTick(intent, demo.tick_rate);
    for (const kind of ['kills', 'deaths', 'shots'] as const) {
      for (const [index, tick] of player[kind].entries()) {
        const source = (tick - origin) / demo.tick_rate;
        if (placement.reverse
          ? source <= placement.source_in || source > placement.source_out
          : source < placement.source_in || source >= placement.source_out) continue;
        const time = placement.start + clipLocalTimeAtSourceTime(clip, source);
        markers.push({ id: `${clip.id}:${kind}:${index}`, kind, time, tick, clipId: clip.id, name: clip.name });
      }
    }
  }
  return markers.toSorted((a, b) => a.time - b.time);
}
