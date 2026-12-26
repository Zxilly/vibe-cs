import type { SandboxWeaponAction } from '../types/sandbox';

interface Observation {
  owner: string;
  handle: number;
  tick: number;
  rate: number;
  serverTick?: number;
  variant?: number;
  timestamp?: number;
  nextAttack?: number;
  reloading?: boolean;
}

type WeaponEvent = { kind: 'fire'; silenced: boolean } | { kind: 'reload' | 'inspect' };

interface Previous {
  owner: string;
  handle: number;
  tick: number;
  variant?: number;
  timestamp?: number;
  reloading?: boolean;
  action?: SandboxWeaponAction;
}

// m_iWeaponGameplayAnimState is also sent for TV demos which never emit
// weapon_reload or inspect_weapon. A held key alone does not start an action.
function actionKind(variant?: number): SandboxWeaponAction['kind'] | undefined {
  switch (variant) {
    case 11: return 'draw';
    case 100: case 101: // primary and alternate pistol
    case 200: case 201: case 202: // grenade pin, hold, throw
    case 500: case 501: case 502: case 503: // knife swings and stabs
      return 'fire';
    case 800: return 'reload';
    case 1000: return 'inspect';
  }
}

// Network timestamps are server seconds, not demo time. Preserve the onset
// when the first available snapshot already shows an in-flight action.
function localTick(time: number | undefined, o: Observation) {
  if (time === undefined || time <= 0 || o.serverTick === undefined) return;
  return o.tick + Math.round(time * o.rate - o.serverTick);
}

function sample(o: Observation, previous: Previous | undefined, event?: WeaponEvent): SandboxWeaponAction | undefined {
  const { variant, tick, rate } = o;
  const switched = previous && previous.handle !== o.handle;
  const prev = switched ? undefined : previous;
  const current = prev?.action;
  const changed = !prev || variant !== prev.variant || o.timestamp !== prev.timestamp;
  // Each transition creates a new value. Never rewrite an action in earlier
  // snapshots, even when several ticks share one worker message.
  if (current && !event && variant !== prev?.variant) {
    if (variant === 801 && current.kind === 'reload') return { ...current, variant, insertTick: tick };
    if (variant === 1001 && current.kind === 'inspect') return { ...current, variant, cancelTick: tick };
    if (variant === 201 && current.variant === 200) return { ...current, variant };
    if (variant === 50 && current.cancelTick === undefined &&
        (current.kind === 'inspect' || (current.kind === 'reload' && tick < (current.endTick ?? 0) - 3))) {
      return { ...current, cancelTick: tick };
    }
  }

  const state = actionKind(variant);
  const network = changed && !(variant === 201 && prev?.variant === 201) ? state : undefined;
  // On a same-tick switch a weapon_fire message can belong to the old gun.
  const kind = switched ? network ?? 'draw'
    : event?.kind ?? network ?? (o.reloading && !prev?.reloading && variant !== 801 ? 'reload' : undefined);
  if (kind) {
    const at = network === kind ? localTick(o.timestamp, o) : undefined;
    // A shot's message is on the first completed tick after its subtick.
    const startTick = at !== undefined && at < tick - 1 ? at : tick;
    const end = kind === 'draw' || kind === 'reload' ? localTick(o.nextAttack, o) : undefined;
    const endTick = end !== undefined && end > startTick ? end : undefined;
    return { kind, startTick, variant: state === kind ? variant : undefined, endTick };
  }
  // Retain the latest onset through idle to let the viewmodel complete
  // recovery, including long bolt cycles and 8+ second inspect takes.
  // A new action always replaces it.
  if (current && (variant === 201 || tick < (current.endTick ?? 0) ||
    tick - (current.cancelTick ?? current.startTick) <= rate * (current.kind === 'inspect' ? 10 : 5))) return current;
}

export class WeaponActions {
  private readonly slots = new Map<number, Previous>();
  readonly events = new Map<number, WeaponEvent>();

  clear() {
    this.slots.clear();
    this.events.clear();
  }

  startRound() {
    this.events.clear();
    // A round may start in the same packet as a shot. Keep its network
    // baseline so an unchanged snapshot cannot replay it in the new round.
    for (const prev of this.slots.values()) prev.action = undefined;
  }

  drop(slot: number) {
    this.slots.delete(slot);
    return undefined;
  }

  update(slot: number, o: Observation) {
    const prev = this.slots.get(slot);
    // Broadcast frames can skip individual ticks without interrupting a
    // weapon action. Drop history on seeks or a slot changing hands.
    const consecutive = prev && prev.owner === o.owner && o.tick > prev.tick && o.tick - prev.tick <= o.rate / 4;
    const action = sample(o, consecutive ? prev : undefined, this.events.get(slot));
    this.slots.set(slot, { owner: o.owner, handle: o.handle, tick: o.tick,
      timestamp: o.timestamp, variant: o.variant, reloading: o.reloading, action });
    return action;
  }
}
