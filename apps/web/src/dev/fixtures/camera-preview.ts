import type {
  CameraPoseDiagnostic,
  CameraPreview,
  CameraSample,
  ProjectCameraPreviewResponse,
} from '../../shared/desktop/dto';

const SAMPLE_TICKS = [100, 110, 120, 130, 140, 148] as const;

const SAMPLES: CameraSample[] = SAMPLE_TICKS.map((tick) => {
  const ratio = (tick - 100) / 48;
  return {
    fov: 82,
    position: {
      x: 4.8 + ratio * 144,
      y: 43.2 - ratio * 86.4,
      z: 68.8 + Math.sin(ratio * Math.PI) * 12,
    },
    quaternion: [0.041, 0.037, -0.744, 0.666],
    tick,
    timeSeconds: (tick - 100) / 64,
  };
});

function diagnosticAt(tick: number, targetInView: boolean, wallDistance: number): CameraPoseDiagnostic {
  return {
    chestOccluded: false,
    crossedSurface: false,
    headOccluded: false,
    insideSolid: false,
    nearWall: false,
    targetInView,
    tick,
    timeSeconds: (tick - 100) / 64,
    wallDistance,
  };
}

const DIAGNOSTICS: CameraPoseDiagnostic[] = SAMPLE_TICKS.map((tick) => diagnosticAt(tick, true, 70));
const ORIGINAL_DIAGNOSTICS: CameraPoseDiagnostic[] = SAMPLE_TICKS.map((tick) =>
  diagnosticAt(tick, (tick - 100) / 64 > 0.4, 72),
);

export default {
  inspection: {
    adjusted: true,
    effectiveStyle: 'flyby',
    geometryUnavailable: null,
    issues: [],
    originalIssues: [
      {
        affectedFraction: 1.0,
        endSeconds: 0.4,
        kind: 'target_out_of_view',
        startSeconds: 0.0,
      },
    ],
    requestedStyle: 'flyby',
  },
  preview: {
    aspectRatio: 16 / 9,
    captureFps: 60,
    pov: null,
    endTick: 148,
    mapName: 'synthetic',
    plan: {
      adjusted: true,
      diagnostics: DIAGNOSTICS,
      effectiveStyle: 'flyby',
      geometryUnavailable: null,
      originalDiagnostics: ORIGINAL_DIAGNOSTICS,
      requestedStyle: 'flyby',
      samples: SAMPLES,
      shot: {
        endTick: 148,
        id: 'test',
        keyframes: [
          {
            fov: 82,
            position: { x: 4.8, y: 43.2, z: 68.8 },
            rotation: { pitch: 6.3, roll: 0, yaw: -96.34 },
            tick: 100,
          },
          {
            fov: 82,
            position: { x: 52.8, y: 14.4, z: 79.19 },
            rotation: { pitch: 15.51, roll: 0, yaw: -164.74 },
            tick: 116,
          },
          {
            fov: 82,
            position: { x: 100.8, y: -14.4, z: 79.19 },
            rotation: { pitch: 8.49, roll: 0, yaw: 171.87 },
            tick: 132,
          },
          {
            fov: 82,
            position: { x: 148.8, y: -43.2, z: 68.8 },
            rotation: { pitch: 1.77, roll: 0, yaw: 163.81 },
            tick: 148,
          },
        ],
        positionInterpolation: 'cubic',
        rotationInterpolation: 'sphericalCubic',
        startTick: 100,
      },
    },
    playerId: 'target',
    replay: {
      demoId: '00000000-0000-0000-0000-000000000000',
      producerRunId: '00000000-0000-0000-0000-000000000000',
    },
    startTick: 100,
    tickRate: 64.0,
  },
} satisfies { preview: CameraPreview; inspection: NonNullable<ProjectCameraPreviewResponse['inspection']> };
