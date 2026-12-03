import type { CameraPoseDiagnostic, CameraSample, ReplayBulletTrace, ReplayFrameRecord, ReplayHeDetonation } from '../../shared/desktop/dto';
import type { ReplayDynamicProp } from '../../shared/desktop/generated/ReplayDynamicProp';
import type { TickRange } from '../map/replayModel';
import type { PlayerReplayEvents } from './playerPose';

export type Scene3DMode = 'free' | 'follow' | 'camera';

/** The owner supplies time. Rendering may sample it, but never advance it. */
export interface Scene3DState {
  readonly frames: readonly ReplayFrameRecord[];
  readonly bulletTraces: readonly ReplayBulletTrace[];
  readonly heDetonations: readonly ReplayHeDetonation[];
  readonly dynamicProps?: readonly ReplayDynamicProp[] | undefined;
  readonly replayEvents?: PlayerReplayEvents | undefined;
  readonly rounds?: readonly TickRange[] | undefined;
  readonly tick: number;
  readonly readTick: (() => number) | null;
  /** True while the owner's clock advances continuously. */
  readonly playing?: boolean;
  /** Changes for an explicit seek, including one within a playback frame. */
  readonly seekRevision?: number;
  readonly tickRate: number;
  readonly selectedPlayerId: string | null;
  readonly mode: Scene3DMode;
  readonly cameraSamples: readonly CameraSample[] | null;
  readonly cameraAspectRatio: number | null;
  readonly cameraDiagnostics: readonly CameraPoseDiagnostic[] | null;
  readonly showPlayers: boolean;
  readonly showUtilities: boolean;
  readonly showBomb: boolean;
  readonly cutaway: boolean;
}
