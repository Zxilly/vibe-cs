import CameraControls from 'camera-controls';
import {
  Box3, BufferAttribute, BufferGeometry, CameraHelper, Color, LineSegments,
  Matrix4, PerspectiveCamera, Quaternion, Raycaster, type Scene, Sphere, Spherical,
  Vector2, Vector3, Vector4,
} from 'three';
import { LineBasicNodeMaterial } from 'three/webgpu';

import type { CameraPoseDiagnostic, CameraSample, ReplayPlayerRecord } from '../../shared/desktop/dto';
import { frameIndexAtTick, replayPlayerPov } from '../map/replayModel';
import {
  POV_WEAPON_ZOOM,
  povZoomFov,
  replayPovFlash,
  solvePovCameraAngles,
  solvePovEyeHeight,
  solveViewmodelBobAndSway,
  type PovScreenOverlay,
} from './povOptics';
import {
  ARROW_PAN_DIRECTION,
  CAMERA_CONFIG,
  VIEWPORT_CONFIG,
  type ArrowPanKey,
} from './scene3dConstants';
import {
  cameraPathSegments,
  cameraPoseHasIssue,
  cameraSampleAtTick,
  cameraView,
  playerDirection,
  sourcePoint,
  verticalFov,
} from './sceneMath';
import type { Scene3DThemeColors } from './SceneViewportHost';
import type { Scene3DState } from './types';

CameraControls.install({
  THREE: {
    Vector2,
    Vector3,
    Vector4,
    Quaternion,
    Matrix4,
    Spherical,
    Box3,
    Sphere,
    Raycaster,
  },
});

export interface PovSwaySample {
  readonly speed: number;
  readonly x: number;
  readonly y: number;
  readonly z: number;
  readonly pitch: number;
  readonly yaw: number;
  readonly roll: number;
}

export interface CameraUpdateResult {
  readonly active: boolean;
  readonly controlsMoved: boolean;
  readonly povPlayer: ReplayPlayerRecord | null;
  readonly povOverlay: PovScreenOverlay | null;
  readonly povSway: PovSwaySample | null;
}

function isArrowPanKey(key: string): key is ArrowPanKey {
  return key in ARROW_PAN_DIRECTION;
}

/** Owns cameras, camera-controls orbit/damping/keyboard pan, planned frustum/path, POV optics, and exposure cut detection. */
export class SceneCameraRig {
  readonly camera = new PerspectiveCamera(CAMERA_CONFIG.defaultFov, 1, CAMERA_CONFIG.near, CAMERA_CONFIG.far);
  readonly skyCamera = new PerspectiveCamera(CAMERA_CONFIG.defaultFov, 1, CAMERA_CONFIG.near, CAMERA_CONFIG.skyboxFar);
  readonly skyViewport = new Vector4();
  readonly plannedCamera = new PerspectiveCamera(CAMERA_CONFIG.defaultFov, 1, CAMERA_CONFIG.near, CAMERA_CONFIG.plannedFrustumFar);
  readonly frustum = new CameraHelper(this.plannedCamera);
  readonly controls: CameraControls;

  private readonly pathMaterial = new LineBasicNodeMaterial({ vertexColors: true });
  private readonly pathColor = new Color();
  private readonly issueColor = new Color();
  private path: LineSegments<BufferGeometry, LineBasicNodeMaterial> | null = null;
  private pathProblems: readonly boolean[] = [];

  private readonly position = new Vector3();
  private readonly direction = new Vector3();
  private readonly following = new Vector3();
  private readonly controlPosition = new Vector3();
  private readonly controlTarget = new Vector3();
  private readonly resetTarget = new Vector3();

  private exposureTick = NaN;
  private readonly exposurePosition = new Vector3();
  private readonly exposureRotation = new Quaternion();
  private exposureFov = 0;

  private followedPlayer: string | null = null;
  private framed = false;

  constructor(
    private readonly canvas: HTMLCanvasElement,
    private readonly scene: Scene,
    private readonly onInvalidate: () => void,
  ) {
    this.frustum.visible = false;
    this.scene.add(this.frustum);

    this.camera.position.set(...CAMERA_CONFIG.initialPosition);
    this.controls = new CameraControls(this.camera, canvas);
    this.controls.smoothTime = CAMERA_CONFIG.controls.smoothTime;
    this.controls.draggingSmoothTime = CAMERA_CONFIG.controls.draggingSmoothTime;
    this.controls.minDistance = CAMERA_CONFIG.controls.minDistance;
    this.controls.maxDistance = CAMERA_CONFIG.controls.maxDistance;
    this.controls.mouseButtons.left = CameraControls.ACTION.ROTATE;
    this.controls.mouseButtons.right = CameraControls.ACTION.TRUCK;
    this.controls.mouseButtons.middle = CameraControls.ACTION.DOLLY;
    this.controls.mouseButtons.wheel = CameraControls.ACTION.DOLLY;
    this.controls.addEventListener('controlstart', this.onInvalidate);
    this.controls.addEventListener('control', this.onInvalidate);
    this.controls.addEventListener('transitionstart', this.onInvalidate);
    canvas.addEventListener('keydown', this.handleKeyDown);
  }

  get isFramed(): boolean {
    return this.framed;
  }

  get hasPath(): boolean {
    return this.path !== null;
  }

  setAspect(aspect: number): void {
    if (this.camera.aspect === aspect) return;
    this.camera.aspect = aspect;
    this.camera.updateProjectionMatrix();
  }

  applyTheme(theme: Scene3DThemeColors): void {
    this.pathColor.copy(theme.path);
    this.issueColor.copy(theme.issue);
    this.updatePathColors();
  }

  resetExposure(): void {
    this.exposureTick = NaN;
  }

  invalidateFraming(): void {
    this.framed = false;
  }

  onModeOrSelectionChanged(previousMode: Scene3DState['mode'] | undefined): void {
    this.followedPlayer = null;
    if (previousMode === 'camera') {
      this.camera.up.set(0, 1, 0);
      this.controls.updateCameraUp();
      this.framed = false;
    }
    this.camera.fov = CAMERA_CONFIG.defaultFov;
    this.camera.updateProjectionMatrix();
  }

  setCameraPath(
    samples: readonly CameraSample[] | null,
    diagnostics: readonly CameraPoseDiagnostic[] | null,
  ): void {
    if (this.path !== null) {
      this.scene.remove(this.path);
      this.path.geometry.dispose();
      this.path = null;
    }
    this.pathProblems = [];
    if (samples !== null && samples.length > 1) {
      const { positions, problems } = cameraPathSegments(samples, diagnostics ?? []);
      this.pathProblems = problems;
      const geometry = new BufferGeometry()
        .setAttribute('position', new BufferAttribute(positions, 3))
        .setAttribute('color', new BufferAttribute(new Float32Array(positions.length), 3));
      this.path = new LineSegments(geometry, this.pathMaterial);
      this.updatePathColors();
      this.scene.add(this.path);
    }
  }

  resetView(
    selectedPlayer: ReplayPlayerRecord | undefined,
    cameraSamples: readonly CameraSample[] | null | undefined,
    mapBounds: Box3 | null,
    smooth = true,
  ): void {
    this.exposureTick = NaN;
    this.camera.up.set(0, 1, 0);
    this.controls.updateCameraUp();
    const target = this.resetTarget;
    let fitMap = false;
    if (selectedPlayer !== undefined) {
      target.fromArray(sourcePoint(selectedPlayer.position));
      target.y += CAMERA_CONFIG.playerTargetHeight;
    } else if (cameraSamples?.[0] !== undefined) {
      const first = cameraSamples[0];
      target.fromArray(sourcePoint([first.position.x, first.position.y, first.position.z]));
    } else if (mapBounds !== null && !mapBounds.isEmpty()) {
      mapBounds.getCenter(target);
      fitMap = true;
    } else {
      target.set(0, 0, 0);
    }
    const [offsetX, offsetY, offsetZ] = CAMERA_CONFIG.resetOffset;
    void this.controls.setLookAt(
      target.x + offsetX,
      target.y + offsetY,
      target.z + offsetZ,
      target.x,
      target.y,
      target.z,
      smooth,
    );
    if (fitMap && mapBounds !== null) {
      const padding = CAMERA_CONFIG.fitPadding;
      void this.controls.fitToBox(mapBounds, smooth, {
        paddingLeft: padding,
        paddingRight: padding,
        paddingTop: padding,
        paddingBottom: padding,
      });
    }
    if (!smooth) this.controls.update(0);
    this.followedPlayer = null;
    this.framed = true;
    this.onInvalidate();
  }

  updateCamera(
    state: Scene3DState,
    tick: number,
    deltaSeconds: number,
    selectedPlayer: ReplayPlayerRecord | undefined,
    dirty: boolean,
  ): CameraUpdateResult {
    const interactive = state.mode !== 'camera';
    this.controls.enabled = interactive;
    if (this.path !== null) this.path.visible = interactive;

    const sample = cameraSampleAtTick(state.cameraSamples ?? [], tick);
    this.frustum.visible = interactive && state.cameraAspectRatio !== null && (sample !== null || selectedPlayer !== undefined);
    if (this.frustum.visible && dirty) {
      this.updatePlannedFrustum(state, sample, selectedPlayer);
    }

    if (state.mode === 'camera') {
      this.controls.stop();
      let povPlayer: ReplayPlayerRecord | null = null;
      let povOverlay: PovScreenOverlay | null = null;
      let povSway: PovSwaySample | null = null;
      if (sample !== null) {
        const view = cameraView(sample);
        this.camera.position.fromArray(view.position);
        this.camera.up.fromArray(view.up);
        this.direction.fromArray(view.forward);
        this.camera.fov = view.fov;
      } else if (state.cameraSamples === null && selectedPlayer !== undefined) {
        const pov = replayPlayerPov(selectedPlayer);
        const item = selectedPlayer.weapon_item ?? 0;
        const optics = POV_WEAPON_ZOOM[item];
        const zoom = pov.zoomLevel || (pov.scoped ? 1 : 0);
        const scoped = optics?.hideViewModelWhenZoomed === true && zoom > 0;
        const scopeTransition = optics === undefined ? undefined : this.povZoomTransition(state, selectedPlayer, tick, item, zoom);
        const rifleScope = optics?.hideViewModelWhenZoomed === false && (zoom > 0 || scopeTransition !== undefined)
          ? { item, zoomLevel: zoom }
          : undefined;
        const angles = solvePovCameraAngles(selectedPlayer.yaw, selectedPlayer.pitch, pov.aimPunchPitch, pov.aimPunchYaw);
        this.camera.position.fromArray(sourcePoint(selectedPlayer.position));
        this.camera.position.y += solvePovEyeHeight(selectedPlayer.duck, pov.eyeOffsetZ);
        this.camera.up.set(0, 1, 0);
        this.direction.fromArray(playerDirection(angles.yaw, angles.pitch));
        const targetFov = povZoomFov(item, zoom);
        this.camera.fov = verticalFov(
          pov.fovOverride !== null && pov.fovOverride !== targetFov
            ? pov.fovOverride
            : povZoomFov(item, zoom, scopeTransition),
        );
        povPlayer = selectedPlayer;
        povSway = this.samplePovSway(state, selectedPlayer, tick);
        povOverlay = {
          hideViewModelWhenZoomed: scoped,
          scopeAlpha: scoped ? 1 : 0,
          ...(scopeTransition === undefined ? {} : { scopeTransition }),
          ...(rifleScope === undefined ? {} : { rifleScope }),
          ...replayPovFlash(state.frames, selectedPlayer, tick, state.tickRate),
          scopeInaccuracy: selectedPlayer.motion?.airborne ? 1 : 0,
          movement: Math.min(1, povSway.speed / VIEWPORT_CONFIG.povMaxSpeedUnitsPerSec),
        };
      } else {
        return { active: false, controlsMoved: false, povPlayer: null, povOverlay: null, povSway: null };
      }
      this.camera.lookAt(this.position.copy(this.camera.position).add(this.direction));
      this.camera.updateProjectionMatrix();
      return { active: true, controlsMoved: false, povPlayer, povOverlay, povSway };
    }

    if (state.mode === 'follow' && selectedPlayer !== undefined) {
      this.position.fromArray(sourcePoint(selectedPlayer.position));
      this.position.y += CAMERA_CONFIG.followTargetHeight;
      if (this.followedPlayer !== selectedPlayer.id) {
        this.direction.fromArray(playerDirection(selectedPlayer.yaw, 0)).multiplyScalar(-CAMERA_CONFIG.followBackDistance);
        const smoothTransition = this.framed;
        void this.controls.setLookAt(
          this.position.x + this.direction.x,
          this.position.y + this.direction.y + CAMERA_CONFIG.followHeightOffset,
          this.position.z + this.direction.z,
          this.position.x,
          this.position.y,
          this.position.z,
          smoothTransition,
        );
      } else {
        this.direction.copy(this.position).sub(this.following);
        if (this.direction.lengthSq() > 0) {
          this.controls.getPosition(this.controlPosition, true);
          this.controls.getTarget(this.controlTarget, true);
          void this.controls.setLookAt(
            this.controlPosition.x + this.direction.x,
            this.controlPosition.y + this.direction.y,
            this.controlPosition.z + this.direction.z,
            this.controlTarget.x + this.direction.x,
            this.controlTarget.y + this.direction.y,
            this.controlTarget.z + this.direction.z,
            false,
          );
        }
      }
      this.following.copy(this.position);
      this.followedPlayer = selectedPlayer.id;
    }

    const controlsMoved = this.controls.update(deltaSeconds);
    return { active: true, controlsMoved, povPlayer: null, povOverlay: null, povSway: null };
  }

  samplePovSway(state: Scene3DState, player: ReplayPlayerRecord, tick: number): PovSwaySample {
    const index = frameIndexAtTick(state.frames, tick);
    const from = state.frames[index];
    const to = state.frames[index + 1];
    const before = from?.players.find((entry) => entry.id === player.id);
    const after = to?.players.find((entry) => entry.id === player.id);
    const seconds = from === undefined || to === undefined ? 0 : (to.tick - from.tick) / state.tickRate;
    let speed = 0;
    let vertical = 0;
    let yaw = 0;
    let pitch = 0;
    if (
      before?.alive && after?.alive
      && seconds > 0 && seconds <= VIEWPORT_CONFIG.povSwayMaxDeltaSeconds
      && before.motion?.pawn_entity === after.motion?.pawn_entity
    ) {
      speed = Math.hypot(after.position[0] - before.position[0], after.position[1] - before.position[1]) / seconds;
      vertical = (after.position[2] - before.position[2]) / seconds;
      yaw = (((after.yaw - before.yaw + 180) % 360 + 360) % 360 - 180) / seconds;
      pitch = (after.pitch - before.pitch) / seconds;
    }
    const sway = solveViewmodelBobAndSway(speed, vertical, player.motion?.airborne === true, player.duck, yaw, pitch, tick / state.tickRate);
    return { speed, ...sway };
  }

  exposureStep(state: Scene3DState, tick: number): number | null {
    const { position, quaternion, fov } = this.camera;
    const distance = position.distanceToSquared(this.exposurePosition);
    const rotation = Math.abs(quaternion.dot(this.exposureRotation));
    const fovChange = Math.abs(fov - this.exposureFov);
    const seconds = (tick - this.exposureTick) / state.tickRate;
    this.exposureTick = tick;
    this.exposurePosition.copy(position);
    this.exposureRotation.copy(quaternion);
    this.exposureFov = fov;
    const thresholds = CAMERA_CONFIG.exposureCut;
    if (seconds === 0) {
      return distance > thresholds.stationaryDistanceEpsilon
        || rotation < 1 - thresholds.stationaryRotationEpsilon
        || fovChange > thresholds.stationaryFovEpsilon
        ? null
        : 0;
    }
    // A discontinuity in either the owner clock or the sampled view starts a new shot.
    return state.playing
      && seconds > 0
      && seconds <= thresholds.maxSeconds
      && distance <= thresholds.maxDistanceSquared
      && rotation >= thresholds.minRotationDot
      && fovChange <= thresholds.maxFovDelta
      ? seconds
      : null;
  }

  dispose(): void {
    this.canvas.removeEventListener('keydown', this.handleKeyDown);
    this.controls.removeEventListener('controlstart', this.onInvalidate);
    this.controls.removeEventListener('control', this.onInvalidate);
    this.controls.removeEventListener('transitionstart', this.onInvalidate);
    this.controls.dispose();
    this.frustum.dispose();
    if (this.path !== null) {
      this.scene.remove(this.path);
      this.path.geometry.dispose();
      this.path = null;
    }
    this.pathMaterial.dispose();
  }

  private updatePlannedFrustum(
    state: Scene3DState,
    sample: CameraSample | null,
    selectedPlayer: ReplayPlayerRecord | undefined,
  ): void {
    const view = sample === null ? null : cameraView(sample);
    this.plannedCamera.position.fromArray(view?.position ?? sourcePoint(selectedPlayer!.position));
    if (view === null) {
      this.plannedCamera.position.y += solvePovEyeHeight(selectedPlayer!.duck, selectedPlayer!.motion?.eye_offset_z);
    }
    this.plannedCamera.up.fromArray(view?.up ?? [0, 1, 0]);
    this.direction.fromArray(view?.forward ?? playerDirection(selectedPlayer!.yaw, selectedPlayer!.pitch));
    this.plannedCamera.lookAt(this.position.copy(this.plannedCamera.position).add(this.direction));
    this.plannedCamera.fov = view?.fov ?? verticalFov(CAMERA_CONFIG.defaultPovHorizontalFov);
    this.plannedCamera.aspect = state.cameraAspectRatio!;
    this.plannedCamera.updateProjectionMatrix();
    this.plannedCamera.updateMatrixWorld(true);
    const index = sample === null ? -1 : state.cameraSamples!.indexOf(sample);
    const color = cameraPoseHasIssue(state.cameraDiagnostics?.[index]) ? this.issueColor : this.pathColor;
    this.frustum.setColors(color, color, color, color, color);
    this.frustum.update();
  }

  private updatePathColors(): void {
    if (this.path === null) return;
    const colors = this.path.geometry.getAttribute('color') as BufferAttribute;
    this.pathProblems.forEach((problem, index) => {
      const color = problem ? this.issueColor : this.pathColor;
      colors.setXYZ(index * 2, color.r, color.g, color.b);
      colors.setXYZ(index * 2 + 1, color.r, color.g, color.b);
    });
    colors.needsUpdate = true;
  }

  private povZoomTransition(
    state: Scene3DState,
    player: ReplayPlayerRecord,
    tick: number,
    item: number,
    toLevel: number,
  ) {
    const duration = POV_WEAPON_ZOOM[item]!.zoomTime[toLevel] ?? 0;
    const earliest = tick - duration * state.tickRate;
    for (let index = frameIndexAtTick(state.frames, tick); index > 0; index -= 1) {
      const changeTick = state.frames[index]!.tick;
      if (changeTick <= earliest) break;
      const previous = state.frames[index - 1]!;
      if (changeTick - previous.tick > duration * state.tickRate) break;
      const before = previous.players.find((entry) => entry.id === player.id);
      if (
        !before?.alive
        || before.weapon_item !== item
        || before.motion?.pawn_entity !== player.motion?.pawn_entity
        || before.motion?.active_weapon_entity !== player.motion?.active_weapon_entity
      ) {
        break;
      }
      const pov = replayPlayerPov(before);
      const fromLevel = pov.zoomLevel || (pov.scoped ? 1 : 0);
      if (fromLevel !== toLevel) {
        return { item, toLevel, fromLevel, elapsedSeconds: (tick - changeTick) / state.tickRate };
      }
    }
    return undefined;
  }

  private readonly handleKeyDown = (event: KeyboardEvent): void => {
    if (!this.controls.enabled || !isArrowPanKey(event.key)) return;
    event.preventDefault();
    const [dirX, dirY] = ARROW_PAN_DIRECTION[event.key];
    const step = Math.max(
      CAMERA_CONFIG.controls.minKeyPanStep,
      this.controls.distance * CAMERA_CONFIG.controls.keyPanDistanceScale,
    );
    void this.controls.truck(dirX * step, dirY * step, true);
    this.onInvalidate();
  };
}
