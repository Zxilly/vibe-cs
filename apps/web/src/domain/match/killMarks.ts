import type { TimelineEvent } from '../../shared/desktop/dto';
import type { KillMark } from './types';

/** The demo's own kill flags arrive in the event's free-form detail. */
function detailFlag(event: TimelineEvent, key: string): boolean {
  const detail: unknown = event.detail;
  return typeof detail === 'object' && detail !== null && (detail as Record<string, unknown>)[key] === true;
}

/** Everything a kill notice says about how a kill happened. */
export function killMarks(event: TimelineEvent): readonly KillMark[] {
  const marks: readonly (readonly [KillMark, boolean])[] = [
    ['blind', detailFlag(event, 'attackerblind')],
    ['airborne', detailFlag(event, 'attackerinair')],
    ['noscope', detailFlag(event, 'noscope')],
    ['smoke', detailFlag(event, 'thrusmoke')],
    ['wallbang', event.penetrated],
    ['headshot', event.headshot],
  ];
  return marks.filter(([, present]) => present).map(([mark]) => mark);
}
