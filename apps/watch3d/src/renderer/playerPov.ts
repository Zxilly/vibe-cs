import { MathUtils, type PerspectiveCamera } from 'three';
import type { FrameTimeline } from '../cstv/FrameTimeline';
import type { SandboxFrame, SandboxPlayer } from '../types/sandbox';
import type { MapTransform } from './coords';

/** Dead pawns can become spectators. Hold their last live pose in this round,
 * including when seeking directly into a death, until the pawn respawns. */
export class PlayerPov {
  readonly id: string;
  private lastLive?: SandboxPlayer;
  private round?: number;
  private through = -Infinity;

  constructor(id: string) {
    this.id = id;
  }

  sample(frame: SandboxFrame | null, timeline?: FrameTimeline) {
    if (!frame) {
      this.lastLive = this.round = undefined;
      this.through = -Infinity;
      return;
    }
    const { matchTimeSec: now, score: { roundNumber } } = frame;
    if (this.round !== roundNumber || now < this.through) {
      this.lastLive = undefined;
      this.through = -Infinity;
    }
    const player = frame.players.find(p => p.id === this.id);
    if (player?.alive) this.lastLive = player;
    else if (timeline) {
      // Search backwards in growing windows. During normal playback this
      // visits only new samples skipped between animation frames.
      const start = Math.max(this.through, (timeline.first?.matchTimeSec ?? now) - 1);
      let found: SandboxPlayer | undefined;
      let previousRound = false;
      for (let end = now, span = 1; end > start; end -= span, span *= 2) {
        timeline.forEachBetween(Math.max(start, end - span), end, f => {
          if (f.score.roundNumber !== roundNumber) { previousRound = true; return; }
          const alive = f.players.find(p => p.id === this.id && p.alive);
          if (alive) found = alive;
        });
        if (found || previousRound) break;
      }
      this.lastLive = found ?? this.lastLive;
    }
    this.round = roundNumber;
    this.through = now;
    // A FullPacket seek may begin long after the kill. Use the recorded
    // dead pawn if the buffer contains no living pose for this round.
    return this.lastLive ?? player;
  }
}

export function aimThroughEyes(camera: PerspectiveCamera, transform: MapTransform, player: SandboxPlayer) {
  transform.source2ToSandbox(player.position, camera.position);
  camera.position.y += (player.eyeHeight ?? (player.isDucking ? 46 : 64)) * transform.scale;
  // Source looks down at positive pitch, yaw zero looks along +X.
  const kick = player.cameraKick;
  const pitch = MathUtils.clamp(player.pitch + (kick?.[0] ?? 0), -89.9, 89.9);
  const yaw = player.yaw + (kick?.[1] ?? 0);
  camera.rotation.set(-MathUtils.degToRad(pitch), MathUtils.degToRad(yaw - 90),
    -MathUtils.degToRad(kick?.[2] ?? 0), 'YXZ');
  // Source records horizontal FOV at 4:3, Three uses vertical FOV.
  const fov = MathUtils.radToDeg(2 * Math.atan(Math.tan(MathUtils.degToRad((player.fov ?? 90) / 2)) * 0.75));
  const near = 3 * transform.scale;
  if (camera.fov !== fov || camera.near !== near) {
    camera.fov = fov;
    camera.near = near;
    camera.updateProjectionMatrix();
  }
}
