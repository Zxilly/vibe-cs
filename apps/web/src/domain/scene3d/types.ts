import type {
  CameraPoseDiagnostic,
  CameraSample,
  ReplayBulletTrace,
  ReplayFrameRecord,
  ReplayHeDetonation,
} from '../../shared/desktop/dto';
import type { ReplayDynamicProp } from '../../shared/desktop/generated/ReplayDynamicProp';
import type { TickRange } from '../map/replayModel';

export type Scene3DMode = 'free' | 'follow' | 'camera';

export interface PlayerReplayEvents {
  readonly hurtEvents?: readonly unknown[] | undefined;
  readonly deathEvents?: readonly unknown[] | undefined;
  readonly grenadeThrowEvents?: readonly unknown[] | undefined;
}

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
  readonly playing?: boolean;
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
  readonly strictPresentation?: boolean;
}
