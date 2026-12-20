/** Synthetic ARPL v18 fixture for browser development.
 * Looks use the item definitions the real demos carry: T agent 5036, CT agent
 * 5037, AK-47 7 and AWP 9 with paints. Each round throws a smoke, a molotov,
 * an HE grenade, a flashbang and a decoy, apart enough to look at each. */
import { crc32 } from '../data/compressedBinary';

interface ReplaySource {
  readonly tick_rate: number;
  readonly rounds: readonly { readonly number: number; readonly start_tick: number; readonly end_tick: number }[];
  readonly players: readonly { readonly steam_id: string; readonly name: string; readonly team: string; readonly position?: readonly [number, number, number] }[];
  readonly highlights: readonly { readonly start_tick: number; readonly end_tick: number }[];
}

const encoder = new TextEncoder();

interface MockLook { readonly side: 1 | 2; readonly character: number; readonly item: number; readonly paint: readonly [number, number, number] | null }
const lookKey = (look: MockLook): string => `${look.side}:${look.character}:${look.item}:${look.paint?.join(',') ?? '-'}`;
const AK = { item: 7, paint: [724, 512, 0.12] } as const;
const AWP = { item: 9, paint: [344, 151, 0.07] } as const;
/** Flame offsets from the molotov centre, appended one by one like `CInferno` slots. */
const FLAME_OFFSETS = Array.from({ length: 14 }, (_, index) => [Math.cos(index * 2.4) * (20 + index * 9), Math.sin(index * 2.4) * (20 + index * 9), 0] as const);
const UTILITY_KINDS = ['smoke', 'inferno', 'he', 'flash', 'decoy'] as const;
/** Flag bits of the wire: active, masks vision, effect phase. */
const FLYING = 1;
const EFFECT = 5;
const VISION_EFFECT = 7;
const HAS_SMOKE_COLOR = 8;
const HAS_ANGLES = 16;

interface MockRound { readonly number: number; readonly start_tick: number; readonly end_tick: number }
interface MockProjectile {
  readonly id: string;
  readonly kind: (typeof UTILITY_KINDS)[number];
  readonly flags: number;
  readonly position: readonly number[];
  readonly angles?: readonly [number, number, number];
  readonly radius: number;
  readonly start: number;
  readonly end: number;
  readonly flames: readonly (readonly number[])[];
  readonly smokeColor?: readonly [number, number, number];
}

/** When each throw of a round happens, from its start. */
function utilityTimes(round: MockRound, tickRate: number) {
  const at = (seconds: number) => round.start_tick + Math.round(tickRate * seconds);
  const smoke = { thrown: at(5), detonates: at(7), expires: Math.min(round.end_tick, at(7 + 18)) };
  const fire = { start: at(9), end: Math.min(round.end_tick, at(9 + 7)) };
  const he = { start: at(6), end: at(6) + Math.round(tickRate * 0.35) };
  const flash = { start: at(6.5), end: at(6.5) + Math.round(tickRate * 0.45) };
  const decoy = { start: at(7), end: Math.min(round.end_tick, at(7 + 13)) };
  return { smoke, fire, he, flash, decoy, bursts: [he.start, flash.start] };
}

/** Every projectile of the round alive at `tick`. */
function utilityAt(round: MockRound, tick: number, tickRate: number): readonly MockProjectile[] {
  const { smoke, fire, he, flash, decoy } = utilityTimes(round, tickRate);
  const live: MockProjectile[] = [];
  const within = (start: number, end: number) => tick >= start && tick <= end;
  if (within(smoke.thrown, smoke.detonates - 1)) {
    const fraction = (tick - smoke.thrown) / (smoke.detonates - smoke.thrown);
    live.push({ id: `mock-flight:${round.number}`, kind: 'smoke', flags: FLYING, radius: Number.NaN, start: smoke.thrown, end: smoke.detonates - 1, flames: [],
      angles: [-45 + 90 * fraction, 40, (720 * fraction) % 360],
      position: [-700 + 300 * fraction, -850 + 250 * fraction, 32 + Math.sin(fraction * Math.PI) * 180] });
  }
  if (within(smoke.detonates, smoke.expires)) {
    live.push({ id: `mock-smoke:${round.number}`, kind: 'smoke', flags: VISION_EFFECT, position: [-400, -600, 0], radius: 144, start: smoke.detonates, end: smoke.expires,
      flames: [], smokeColor: round.number % 2 === 1 ? [180, 129, 50] : [75, 127, 155] });
  }
  if (within(fire.start, fire.end)) {
    // Flames spread over ~1.3 s and the oldest ones die out in the last second.
    const centre = [-900, -820, 0] as const;
    const grown = Math.min(FLAME_OFFSETS.length, 1 + Math.floor((tick - fire.start) / (tickRate / 10)));
    const dead = Math.max(0, Math.floor((tick - (fire.end - tickRate)) / (tickRate / 14)));
    const flames = FLAME_OFFSETS.slice(Math.min(dead, grown - 1), grown).map((offset) => [centre[0] + offset[0], centre[1] + offset[1], centre[2]]);
    live.push({ id: `mock-inferno:${round.number}`, kind: 'inferno', flags: EFFECT, position: centre, radius: 150, start: fire.start, end: fire.end, flames });
  }
  const burst = (name: 'he' | 'flash' | 'decoy', times: { readonly start: number; readonly end: number }, position: readonly number[]) => {
    if (within(times.start, times.end)) live.push({ id: `mock-${name}:${round.number}`, kind: name, flags: EFFECT, position, radius: Number.NaN, ...times, flames: [] });
  };
  burst('he', he, [-150, -420, 24]);
  burst('flash', flash, [-650, -380, 110]);
  burst('decoy', decoy, [-250, -820, 0]);
  return live;
}

class Writer {
  private buffer = new Uint8Array(4096);
  private view = new DataView(this.buffer.buffer);
  private offset = 0;
  private take(length: number): number {
    const offset = this.offset;
    if (offset + length > this.buffer.length) {
      const next = new Uint8Array(Math.max(this.buffer.length * 2, offset + length));
      next.set(this.buffer); this.buffer = next; this.view = new DataView(next.buffer);
    }
    this.offset += length; return offset;
  }
  bytes(bytes: Uint8Array): void { const at = this.take(bytes.length); this.buffer.set(bytes, at); }
  u8(value: number): void { const at = this.take(1); this.view.setUint8(at, value); }
  u16(value: number): void { const at = this.take(2); this.view.setUint16(at, value, true); }
  i16(value: number): void { const at = this.take(2); this.view.setInt16(at, value, true); }
  u32(value: number): void { const at = this.take(4); this.view.setUint32(at, value, true); }
  f32(value: number): void { const at = this.take(4); this.view.setFloat32(at, value, true); }
  text(value: string): void { const bytes = encoder.encode(value); this.u16(bytes.length); this.bytes(bytes); }
  json(value: unknown): void { const bytes = encoder.encode(JSON.stringify(value)); this.u32(bytes.length); this.bytes(bytes); }
  position(point: readonly number[], previous: number[]): void {
    point.forEach((value, axis) => {
      const quantized = Math.round(value * 16);
      const delta = quantized - previous[axis]!; previous[axis] = quantized;
      let encoded = delta >= 0 ? delta * 2 : -delta * 2 - 1;
      while (encoded >= 128) { this.u8((encoded & 127) | 128); encoded = Math.floor(encoded / 128); }
      this.u8(encoded);
    });
  }
  angle(value: number): void { this.i16(Math.round((((value + 180) % 360 + 360) % 360 - 180) * 128)); }
  finish(): Uint8Array<ArrayBuffer> { return this.buffer.slice(0, this.offset); }
}

export async function mockReplayBinary(source: ReplaySource): Promise<ArrayBuffer> {
  const tickSet = new Set<number>();
  for (const round of source.rounds) {
    for (let tick = round.start_tick; tick < round.end_tick; tick += 16) tickSet.add(tick);
    tickSet.add(round.end_tick);
    // Like the parser, a frame at every detonation, so a short burst is sampled.
    for (const tick of utilityTimes(round, source.tick_rate).bursts) if (tick < round.end_tick) tickSet.add(tick);
  }
  for (const highlight of source.highlights) { for (let tick = highlight.start_tick; tick < highlight.end_tick; tick += 8) tickSet.add(tick); tickSet.add(highlight.end_tick); }
  const ticks = [...tickSet].toSorted((a, b) => a - b);
  const strings: string[] = [];
  const lookup = new Map<string, number>();
  const intern = (text: string): number => {
    let index = lookup.get(text);
    if (index === undefined) { index = strings.length; strings.push(text); lookup.set(text, index); }
    return index;
  };
  source.players.forEach((player) => { intern(player.steam_id); intern(player.name); });
  ['awp', 'ak47', 'planted', ...UTILITY_KINDS].forEach(intern);
  source.rounds.forEach((round) => ['flight', 'smoke', 'inferno', 'he', 'flash', 'decoy'].forEach((name) => intern(`mock-${name}:${round.number}`)));
  // Team A plays T for the first twelve rounds, then CT, like a real half swap.
  const lookOf = (team: string, roundNumber: number, index: number): MockLook => {
    const side = (team === 'A') === (roundNumber <= 12) ? 1 : 2;
    const weapon = index % 5 === 0 ? AWP : AK;
    return { side, character: side === 1 ? 5036 : 5037, item: weapon.item, paint: weapon.paint };
  };
  const looks: MockLook[] = [];
  const lookIndex = new Map<string, number>();
  for (const round of [{ number: 0 }, ...source.rounds]) {
    source.players.forEach((player, index) => {
      const look = lookOf(player.team, round.number, index);
      if (!lookIndex.has(lookKey(look))) { lookIndex.set(lookKey(look), looks.length); looks.push(look); }
    });
  }
  const writer = new Writer();
  writer.json({ state: 'generated', key: null, bytes: 0, generated_at: null, repaired: false, reason: null });
  writer.json({ mode: 'hybrid', tick_rate: source.tick_rate, frame_count: ticks.length, positioned_event_count: source.rounds.length, start_tick: ticks[0] ?? 0, end_tick: ticks.at(-1) ?? 0 });
  writer.u16(strings.length); strings.forEach((text) => writer.text(text));
  writer.u16(source.players.length);
  source.players.forEach((player) => {
    if (player.team !== 'A' && player.team !== 'B') throw new Error('Mock replay requires Team A/B identities');
    writer.u16(intern(player.steam_id)); writer.u16(intern(player.name)); writer.u8(player.team === 'B' ? 1 : 0);
  });
  writer.u16(looks.length);
  looks.forEach((look) => {
    writer.u8(look.side); writer.u16(look.character); writer.u16(look.item); writer.u8(look.paint === null ? 0 : 1);
    if (look.paint !== null) { writer.u32(look.paint[0]); writer.u32(look.paint[1]); writer.f32(look.paint[2]); }
    writer.json(null);
  });
  writer.u32(ticks.length);
  const playerPositions = source.players.map(() => [0, 0, 0]);
  const projectilePositions = new Map<number, number[]>();
  const bombPosition = [0, 0, 0];
  for (const tick of ticks) {
    const round = source.rounds.find((round) => tick >= round.start_tick && tick <= round.end_tick);
    writer.u32(tick); writer.u8(source.players.length);
    source.players.forEach((player, index) => {
      const seconds = tick / source.tick_rate; const phase = index * 0.9; const side = player.team === 'A' ? -1 : 1;
      writer.u8(index);
      writer.position(player.position ?? [-670 + side * 700 + Math.cos(seconds * 0.35 + phase) * 650, -850 + Math.sin(seconds * 0.27 + phase * 1.3) * 900, 0], playerPositions[index]!);
      writer.angle(seconds * 40 + index * 36); writer.angle(Math.sin(seconds * 0.6 + phase) * 25);
      writer.u8(100); writer.u8(100); writer.u8(1); writer.u16(intern(index % 5 === 0 ? 'awp' : 'ak47')); writer.u16(0xffff);
      // Crouch in bursts: 0 most of the time, ramps through partial amounts to 1.
      const duck = Math.max(0, Math.min(1, Math.sin(seconds * 0.8 + phase) * 2.5 - 1.5));
      writer.u16(lookIndex.get(lookKey(lookOf(player.team, round?.number ?? 0, index)))!); writer.u8(Math.round(duck * 255));
      writer.u8(0); // Motion record absent.
      writer.u8(0); // Recorded pose absent.
      writer.u8(0); // No intervening spectator samples.
    });
    const live = round === undefined || source.players.length === 0 ? [] : utilityAt(round, tick, source.tick_rate);
    writer.u16(live.length);
    for (const projectile of live) {
      const id = intern(projectile.id);
      const previous = projectilePositions.get(id) ?? [0, 0, 0]; projectilePositions.set(id, previous);
      writer.u16(id); writer.u16(intern(projectile.kind)); writer.u16(intern(source.players[0]!.steam_id));
      writer.u8(projectile.flags | (projectile.smokeColor === undefined ? 0 : HAS_SMOKE_COLOR)
        | (projectile.angles === undefined ? 0 : HAS_ANGLES));
      projectile.smokeColor?.forEach((channel) => writer.u8(channel));
      writer.position(projectile.position, previous);
      projectile.angles?.forEach((angle) => writer.angle(angle));
      writer.f32(projectile.radius); writer.u32(projectile.start); writer.u32(projectile.end);
      writer.u8(projectile.flames.length);
      const chain = [...previous];
      projectile.flames.forEach((flame) => writer.position(flame, chain));
      writer.u16(0xffff);
    }
    const planted = round !== undefined && tick >= round.start_tick + Math.round(source.tick_rate * 12);
    writer.u8(planted ? 1 : 0);
    if (planted) { writer.position([-700, -780, 0], bombPosition); writer.u16(intern('planted')); writer.u16(0xffff); }
  }
  writer.u32(0); // Weapon fires.
  writer.u32(0); // HE detonations.
  writer.u32(0); // Recorded bullet traces.
  writer.u32(0); // Hurt events.
  writer.u32(0); // Death events.
  writer.u32(0); // Grenade throws.
  writer.u16(0); // Dynamic map props.
  const payload = writer.finish();
  const stream = new ReadableStream<Uint8Array<ArrayBuffer>>({ start(controller) { controller.enqueue(payload); controller.close(); } });
  const compressed = new Uint8Array(await new Response(stream.pipeThrough(new CompressionStream('deflate'))).arrayBuffer());
  const output = new Uint8Array(16 + compressed.length);
  output.set(encoder.encode('ARPL')); const header = new DataView(output.buffer);
  header.setUint16(4, 18, true); header.setUint16(6, 1, true); header.setUint32(8, payload.length, true); header.setUint32(12, crc32(payload), true);
  output.set(compressed, 16); return output.buffer;
}
