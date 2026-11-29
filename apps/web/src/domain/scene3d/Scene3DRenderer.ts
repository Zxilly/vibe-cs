/** Loaded only by the mounted 3D viewport. No React or independent playback clock. */
import {
  BoxGeometry, BufferAttribute, BufferGeometry, CameraHelper, CapsuleGeometry, CircleGeometry,
  Color, DoubleSide, Group, Line, LineBasicMaterial, LineSegments, Mesh,
  MeshBasicMaterial, PerspectiveCamera, Plane, Raycaster, Scene,
  SphereGeometry, TorusGeometry, Vector2, Vector3, WebGLRenderer,
} from 'three';
import { OrbitControls } from 'three/addons/controls/OrbitControls.js';

import type { MapScene } from '../../data/mapSceneBinary';
import type { ReplayFrameRecord, ReplayPlayerRecord } from '../../shared/desktop/dto';
import { bombPhase, interpolateReplayFrame, projectileTrails } from '../map/replayModel';
import { createMapSceneObjects, type MapSceneObjects } from './mapSceneObjects';
import { cameraPathSegments, cameraPoseHasIssue, cameraSampleAtTick, cameraView, cameraViewport, cutawayHeight, playerDirection, sourcePoint, verticalFov } from './sceneMath';
import type { Scene3DState } from './types';

const MAX_TRAIL_POINTS = 128;
const BODY_RADIUS = 12;
const BODY_HEIGHT = 64;
const BOMB_SIZE = [16, 6, 11] as const;
/** Above every map. The plane stays attached so toggling never recompiles. */
const NO_CUTAWAY = 1e7;

interface Actor {
  readonly group: Group;
  readonly body: Mesh<CapsuleGeometry, MeshBasicMaterial>;
  readonly heading: Line<BufferGeometry, LineBasicMaterial>;
  readonly ring: Mesh<TorusGeometry, MeshBasicMaterial>;
}

interface Utility {
  readonly mesh: Mesh<SphereGeometry | CircleGeometry, MeshBasicMaterial>;
  readonly phase: string;
}

export class Scene3DRenderer {
  private readonly renderer: WebGLRenderer;
  private readonly scene = new Scene();
  private readonly camera = new PerspectiveCamera(55, 1, 2, 50_000);
  // The game's own range in skybox units: twice the map's half diagonal.
  private readonly skyCamera = new PerspectiveCamera(55, 1, 2, 56_756);
  // A short display cone conveys FOV/orientation, not the renderer's far limit.
  private readonly plannedCamera = new PerspectiveCamera(55, 1, 2, 192);
  private readonly frustum = new CameraHelper(this.plannedCamera);
  private readonly controls: OrbitControls;
  private readonly bodyA = new MeshBasicMaterial();
  private readonly bodyB = new MeshBasicMaterial();
  private readonly marker = new MeshBasicMaterial();
  private readonly flying = new MeshBasicMaterial();
  private readonly smoke = new MeshBasicMaterial({ transparent: true, opacity: 0.2, depthWrite: false });
  private readonly fire = new MeshBasicMaterial({ transparent: true, opacity: 0.4, depthWrite: false, side: DoubleSide });
  private readonly bombMaterials = { planted: new MeshBasicMaterial(), defused: new MeshBasicMaterial(), exploded: new MeshBasicMaterial() };
  private readonly headingMaterial = new LineBasicMaterial({ transparent: true, opacity: 0.8 });
  private readonly trailMaterial = new LineBasicMaterial({ transparent: true, opacity: 0.8 });
  private readonly pathMaterial = new LineBasicMaterial({ vertexColors: true });
  private readonly pathColor = new Color();
  private readonly issueColor = new Color();
  private readonly mediaColor = new Color();
  private readonly skyColor = new Color();
  private readonly background = new Color();
  private readonly capsule = new CapsuleGeometry(BODY_RADIUS, BODY_HEIGHT - BODY_RADIUS * 2, 4, 8);
  private readonly ringGeometry = new TorusGeometry(18, 1.8, 4, 24);
  private readonly sphere = new SphereGeometry(1, 16, 10);
  private readonly disc = new CircleGeometry(1, 32);
  private readonly box = new BoxGeometry(...BOMB_SIZE);
  private readonly bombBody = new Mesh(this.box, this.bombMaterials.planted);
  /** Finds the device from an overview camera; never part of the shot itself. */
  private readonly bombRing = new Mesh(this.ringGeometry, this.bombMaterials.planted);
  private readonly actors = new Map<string, Actor>();
  private readonly utilities = new Map<string, Utility>();
  private readonly trails = new Map<string, Line<BufferGeometry, LineBasicMaterial>>();
  private readonly cutPlane = new Plane(new Vector3(0, -1, 0), NO_CUTAWAY);
  private readonly mapClipping = [this.cutPlane];
  private readonly ray = new Raycaster();
  private readonly mouse = new Vector2();
  private readonly position = new Vector3();
  private readonly direction = new Vector3();
  private readonly following = new Vector3();
  private readonly resizeObserver: ResizeObserver;
  private readonly visibilityObserver: IntersectionObserver;
  private readonly themeObserver: MutationObserver;
  private readonly darkMode = matchMedia('(prefers-color-scheme: dark)');
  private map: MapSceneObjects | null = null;
  /** Height axis of the current map's position grid. */
  private heightGrid = { origin: 0, step: 1 };
  private path: LineSegments<BufferGeometry, LineBasicMaterial> | null = null;
  private pathProblems: readonly boolean[] = [];
  private state: Scene3DState | null = null;
  private frame: ReplayFrameRecord | null = null;
  private lastTick = NaN;
  private followedPlayer: string | null = null;
  private framed = false;
  private width = 0;
  private height = 0;
  private drawnWidth = 0;
  private drawnHeight = 0;
  private presentationHeld = false;
  private raf = 0;
  private stopped = false;
  private dirty = true;
  private visible = true;
  private pointerStart: [number, number] | null = null;

  constructor(
    private readonly canvas: HTMLCanvasElement,
    private readonly onSelect: (playerId: string) => void,
    private readonly onContextLost: () => void,
    private readonly onFramePresented: (tick: number) => void,
  ) {
    this.renderer = new WebGLRenderer({ canvas, antialias: true, powerPreference: 'high-performance' });
    this.renderer.setPixelRatio(Math.min(devicePixelRatio, 1.5));
    this.renderer.localClippingEnabled = true;
    // A frame is several passes over one cleared target.
    this.renderer.autoClear = false;
    this.bombRing.rotation.x = Math.PI / 2;
    this.bombRing.scale.setScalar(2.5);
    this.bombBody.visible = this.bombRing.visible = false;
    this.scene.add(this.frustum, this.bombBody, this.bombRing);
    this.frustum.visible = false;
    this.camera.position.set(800, 1_000, 800);
    this.controls = new OrbitControls(this.camera, canvas);
    this.controls.enableDamping = true;
    this.controls.dampingFactor = 0.12;
    this.controls.minDistance = 24;
    this.controls.maxDistance = 30_000;
    this.controls.listenToKeyEvents(canvas);
    this.controls.addEventListener('change', this.invalidate);
    this.resizeObserver = new ResizeObserver(([entry]) => {
      if (entry === undefined) return;
      this.width = Math.max(0, Math.floor(entry.contentRect.width));
      this.height = Math.max(0, Math.floor(entry.contentRect.height));
      if (this.width === 0 || this.height === 0) return;
      this.dirty = true;
      this.camera.aspect = this.width / this.height;
      this.camera.updateProjectionMatrix();
    });
    this.resizeObserver.observe(canvas);
    this.visibilityObserver = new IntersectionObserver(([entry]) => {
      this.visible = entry?.isIntersecting === true;
      if (this.visible) this.dirty = true;
    });
    this.visibilityObserver.observe(canvas);
    this.themeObserver = new MutationObserver(() => this.theme());
    this.themeObserver.observe(document.documentElement, { attributes: true, attributeFilter: ['class', 'style', 'data-theme'] });
    this.darkMode.addEventListener('change', this.theme);
    this.theme();
    canvas.addEventListener('pointerdown', this.pointerDown);
    canvas.addEventListener('pointerup', this.pointerUp);
    canvas.addEventListener('webglcontextlost', this.contextLost);
    this.raf = requestAnimationFrame(this.draw);
  }

  setState(state: Scene3DState): void {
    const previous = this.state;
    this.state = state;
    if (previous?.frames !== state.frames || previous.mode !== state.mode || previous.selectedPlayerId !== state.selectedPlayerId
      || previous.cutaway !== state.cutaway || previous.showPlayers !== state.showPlayers || previous.showUtilities !== state.showUtilities
      || previous.showBomb !== state.showBomb
      || previous.cameraSamples !== state.cameraSamples || previous.cameraAspectRatio !== state.cameraAspectRatio
      || previous.cameraDiagnostics !== state.cameraDiagnostics) this.dirty = true;
    if (previous?.frames !== state.frames) this.framed = false;
    if (previous?.cameraSamples !== state.cameraSamples || previous.cameraDiagnostics !== state.cameraDiagnostics) {
      if (this.path !== null) { this.scene.remove(this.path); this.path.geometry.dispose(); this.path = null; }
      if (state.cameraSamples !== null && state.cameraSamples.length > 1) {
        const { positions, problems } = cameraPathSegments(state.cameraSamples, state.cameraDiagnostics ?? []);
        this.pathProblems = problems;
        const geometry = new BufferGeometry().setAttribute('position', new BufferAttribute(positions, 3))
          .setAttribute('color', new BufferAttribute(new Float32Array(positions.length), 3));
        this.path = new LineSegments(geometry, this.pathMaterial);
        this.updatePathColors();
        this.scene.add(this.path);
      }
    }
    if (previous?.mode !== state.mode || previous.selectedPlayerId !== state.selectedPlayerId) {
      this.lastTick = NaN;
      this.followedPlayer = null;
      if (previous?.mode === 'camera') { this.camera.up.set(0, 1, 0); this.framed = false; }
      this.camera.fov = 55;
      this.camera.updateProjectionMatrix();
    }
    if (previous?.frames !== state.frames || previous.showPlayers !== state.showPlayers || previous.showUtilities !== state.showUtilities
      || previous.showBomb !== state.showBomb || previous.cameraSamples !== state.cameraSamples) this.lastTick = NaN;
  }

  /** A previously presented pool slot keeps its actual framebuffer unchanged. */
  setPresentationHeld(held: boolean): void {
    if (this.presentationHeld === held) return;
    this.presentationHeld = held;
    if (!held) this.dirty = true;
  }

  /**
   * Geometry and textures arrive together, so the next frame is complete. False
   * when this GPU cannot sample the map's textures: then it is drawn without one.
   */
  setMap(map: MapScene | null): boolean {
    this.dirty = true;
    this.lastTick = NaN;
    this.map?.dispose();
    this.map = null;
    let drawable = true;
    if (map !== null) {
      // Nothing is uploaded yet, so a scene that cannot be drawn costs nothing.
      const objects = createMapSceneObjects(map, this.mapClipping);
      drawable = [...objects.extensions].every((name) => this.renderer.extensions.has(name));
      if (drawable) {
        this.map = objects;
        this.heightGrid = { origin: map.origin[2], step: map.step[2] };
        this.scene.add(objects.root);
      } else objects.dispose();
    }
    this.updateBackground();
    return drawable;
  }

  /** Clear colour behind a map's sky; the dark media surface when only players are shown. */
  private updateBackground(): void {
    this.background.copy(this.map === null ? this.mediaColor : this.skyColor);
  }

  resetView(): void {
    this.dirty = true;
    const player = this.selectedPlayer();
    if (player !== undefined) this.controls.target.fromArray(sourcePoint(player.position)).add(new Vector3(0, 32, 0));
    else if (this.state?.cameraSamples?.[0] !== undefined) {
      const first = this.state.cameraSamples[0];
      this.controls.target.fromArray(sourcePoint([first.position.x, first.position.y, first.position.z]));
    }
    else if (this.map !== null) this.map.bounds.getCenter(this.controls.target);
    else this.controls.target.set(0, 0, 0);
    this.camera.position.copy(this.controls.target).add(new Vector3(650, 850, 650));
    this.camera.up.set(0, 1, 0);
    this.controls.update();
    this.followedPlayer = null;
    this.framed = true;
  }

  private selectedPlayer(): ReplayPlayerRecord | undefined {
    return this.frame?.players.find((player) => player.id === this.state?.selectedPlayerId);
  }

  private readonly theme = (): void => {
    this.dirty = true;
    const styles = getComputedStyle(this.canvas);
    const color = (name: string) => new Color(styles.getPropertyValue(name).trim());
    this.mediaColor.copy(color('--color-media'));
    this.skyColor.copy(color('--color-map-sky'));
    this.updateBackground();
    this.bodyA.color.copy(color('--color-accent'));
    this.bodyB.color.copy(color('--color-team-b'));
    this.marker.color.copy(color('--color-on-media'));
    this.flying.color.copy(color('--color-on-media'));
    this.bombMaterials.planted.color.copy(color('--color-fail'));
    this.bombMaterials.defused.color.copy(color('--color-ok'));
    this.bombMaterials.exploded.color.copy(color('--color-neutral-400'));
    this.smoke.color.copy(color('--color-neutral-400'));
    this.fire.color.copy(color('--color-warn'));
    this.headingMaterial.color.copy(color('--color-on-media'));
    this.trailMaterial.color.copy(color('--color-warn'));
    this.pathColor.copy(color('--color-accent-400'));
    this.issueColor.copy(color('--color-fail-text'));
    this.updatePathColors();
  };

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

  private actor(id: string): Actor {
    const existing = this.actors.get(id);
    if (existing !== undefined) return existing;
    const group = new Group();
    const body = new Mesh(this.capsule, this.bodyA);
    body.position.y = BODY_HEIGHT / 2;
    body.userData['playerId'] = id;
    const heading = new Line(new BufferGeometry().setAttribute('position', new BufferAttribute(new Float32Array(6), 3)), this.headingMaterial);
    const ring = new Mesh(this.ringGeometry, this.marker);
    ring.rotation.x = Math.PI / 2;
    ring.position.y = 2;
    group.add(body, heading, ring);
    this.scene.add(group);
    const actor = { group, body, heading, ring };
    this.actors.set(id, actor);
    return actor;
  }

  private updateActors(state: Scene3DState): void {
    for (const actor of this.actors.values()) actor.group.visible = false;
    for (const player of this.frame?.players ?? []) {
      const actor = this.actor(player.id);
      actor.group.visible = state.showPlayers && player.alive
        && !(state.mode === 'camera' && state.cameraSamples === null && player.id === state.selectedPlayerId);
      actor.group.position.fromArray(sourcePoint(player.position));
      actor.body.material = player.team === 'B' || player.team === 'T' ? this.bodyB : this.bodyA;
      const height = player.input?.crouch === true ? 48 : BODY_HEIGHT;
      actor.body.scale.y = height / BODY_HEIGHT;
      actor.body.position.y = height / 2;
      actor.ring.visible = player.id === state.selectedPlayerId;
      const direction = playerDirection(player.yaw, player.pitch);
      const points = actor.heading.geometry.getAttribute('position') as BufferAttribute;
      points.setXYZ(0, 0, height, 0);
      points.setXYZ(1, direction[0] * 96, height + direction[1] * 96, direction[2] * 96);
      points.needsUpdate = true;
      actor.heading.geometry.computeBoundingSphere();
    }
  }

  private updateUtilities(state: Scene3DState, tick: number): void {
    const live = new Set<string>();
    const visible = state.showUtilities && this.map !== null;
    for (const projectile of visible ? this.frame?.projectiles ?? [] : []) {
      if (!projectile.active) continue;
      live.add(projectile.id);
      let utility = this.utilities.get(projectile.id);
      if (utility !== undefined && utility.phase !== projectile.phase) {
        this.scene.remove(utility.mesh); this.utilities.delete(projectile.id); utility = undefined;
      }
      const burning = projectile.kind === 'molotov' || projectile.kind === 'incendiary' || projectile.kind.startsWith('inferno');
      if (utility === undefined) {
        const effect = projectile.phase !== 'flying';
        const mesh = new Mesh(effect && burning ? this.disc : this.sphere, effect ? burning ? this.fire : this.smoke : this.flying);
        if (effect && burning) mesh.rotation.x = -Math.PI / 2;
        utility = { mesh, phase: projectile.phase };
        this.utilities.set(projectile.id, utility);
        this.scene.add(mesh);
      }
      utility.mesh.position.fromArray(sourcePoint(projectile.position));
      const radius = projectile.phase === 'flying' ? 4 : projectile.radius ?? 144;
      utility.mesh.scale.setScalar(radius);
      if (projectile.phase !== 'flying') utility.mesh.position.y += burning ? 2 : radius * 0.4;
    }
    for (const [id, utility] of this.utilities) if (!live.has(id)) { this.scene.remove(utility.mesh); this.utilities.delete(id); }
    const activeTrails = new Set<string>();
    for (const trail of visible ? projectileTrails(state.frames, tick, state.tickRate) : []) {
      if (trail.points.length < 2) continue;
      activeTrails.add(trail.id);
      let line = this.trails.get(trail.id);
      if (line === undefined) {
        const geometry = new BufferGeometry().setAttribute('position', new BufferAttribute(new Float32Array(MAX_TRAIL_POINTS * 3), 3));
        line = new Line(geometry, this.trailMaterial);
        this.trails.set(trail.id, line); this.scene.add(line);
      }
      const positions = line.geometry.getAttribute('position') as BufferAttribute;
      const count = Math.min(MAX_TRAIL_POINTS, trail.points.length);
      for (let index = 0; index < count; index += 1) {
        const point = trail.points[Math.round(index * (trail.points.length - 1) / (count - 1))]!;
        positions.setXYZ(index, point.x, point.z, -point.y);
      }
      positions.needsUpdate = true;
      line.geometry.setDrawRange(0, count);
      line.geometry.computeBoundingSphere();
    }
    for (const [id, line] of this.trails) if (!activeTrails.has(id)) { this.scene.remove(line); line.geometry.dispose(); this.trails.delete(id); }
  }

  private updateBomb(state: Scene3DState): void {
    const bomb = state.showBomb ? this.frame?.bomb ?? null : null;
    this.bombBody.visible = bomb !== null;
    this.bombRing.visible = bomb !== null && state.mode !== 'camera';
    if (bomb === null) return;
    const material = this.bombMaterials[bombPhase(bomb.state)];
    this.bombBody.material = this.bombRing.material = material;
    this.bombBody.position.fromArray(sourcePoint(bomb.position));
    this.bombRing.position.copy(this.bombBody.position).y += 2;
    this.bombBody.position.y += BOMB_SIZE[1] / 2;
  }

  private updateCamera(state: Scene3DState, tick: number): boolean {
    this.controls.enabled = state.mode !== 'camera';
    if (this.path !== null) this.path.visible = state.mode !== 'camera';
    const player = this.selectedPlayer();
    const sample = cameraSampleAtTick(state.cameraSamples ?? [], tick);
    this.frustum.visible = state.mode !== 'camera' && state.cameraAspectRatio !== null && (sample !== null || player !== undefined);
    if (this.frustum.visible && this.dirty) {
      const view = sample === null ? null : cameraView(sample);
      this.plannedCamera.position.fromArray(view?.position ?? sourcePoint(player!.position));
      if (view === null) this.plannedCamera.position.y += player!.input?.crouch === true ? 46 : 64;
      this.plannedCamera.up.fromArray(view?.up ?? [0, 1, 0]);
      this.direction.fromArray(view?.forward ?? playerDirection(player!.yaw, player!.pitch));
      this.plannedCamera.lookAt(this.position.copy(this.plannedCamera.position).add(this.direction));
      this.plannedCamera.fov = view?.fov ?? verticalFov(90);
      this.plannedCamera.aspect = state.cameraAspectRatio!;
      this.plannedCamera.updateProjectionMatrix();
      this.plannedCamera.updateMatrixWorld(true);
      const index = sample === null ? -1 : state.cameraSamples!.indexOf(sample);
      const color = cameraPoseHasIssue(state.cameraDiagnostics?.[index]) ? this.issueColor : this.pathColor;
      this.frustum.setColors(color, color, color, color, color);
      this.frustum.update();
    }
    if (state.mode === 'camera') {
      if (sample !== null) {
        const view = cameraView(sample);
        this.camera.position.fromArray(view.position);
        this.camera.up.fromArray(view.up);
        this.direction.fromArray(view.forward);
        this.camera.fov = view.fov;
      } else if (player !== undefined) {
        this.camera.position.fromArray(sourcePoint(player.position));
        this.camera.position.y += player.input?.crouch === true ? 46 : 64;
        this.camera.up.set(0, 1, 0);
        this.direction.fromArray(playerDirection(player.yaw, player.pitch));
        this.camera.fov = verticalFov(90);
      } else return false;
      this.camera.lookAt(this.position.copy(this.camera.position).add(this.direction));
      this.camera.updateProjectionMatrix();
    } else if (state.mode === 'follow' && player !== undefined) {
      this.position.fromArray(sourcePoint(player.position)).add(new Vector3(0, 48, 0));
      if (this.followedPlayer !== player.id) {
        this.direction.fromArray(playerDirection(player.yaw, 0)).multiplyScalar(-260);
        this.camera.position.copy(this.position).add(this.direction);
        this.camera.position.y += 160;
      } else this.camera.position.add(this.direction.copy(this.position).sub(this.following));
      this.controls.target.copy(this.position);
      this.following.copy(this.position);
      this.followedPlayer = player.id;
    }
    if (state.mode !== 'camera') this.controls.update();
    this.cutPlane.constant = state.cutaway && state.mode !== 'camera' && player !== undefined
      ? cutawayHeight(player.position[2], player.input?.crouch === true ? 48 : BODY_HEIGHT, this.heightGrid.origin, this.heightGrid.step)
      : NO_CUTAWAY;
    return true;
  }

  private readonly draw = (): void => {
    if (this.stopped) return;
    this.raf = requestAnimationFrame(this.draw);
    const state = this.state;
    if (state === null || this.width === 0 || this.height === 0 || !this.visible || this.presentationHeld || document.hidden) return;
    const tick = state.readTick?.() ?? state.tick;
    if (tick !== this.lastTick) {
      this.dirty = true;
      this.lastTick = tick;
      this.frame = interpolateReplayFrame(state.frames, tick, state.tickRate);
      this.updateActors(state);
      this.updateUtilities(state, tick);
      this.updateBomb(state);
      // The owner's clock is the only one: a paused replay holds its water.
      this.map?.setTime(tick / state.tickRate);
    }
    if (!this.framed && (this.frame !== null || this.path !== null || this.map !== null)) this.resetView();
    if (!this.updateCamera(state, tick)) return;
    if (this.dirty) {
      // Resizing clears a canvas. Keep held buffers intact and resize only in
      // the same animation frame that submits their replacement image.
      if (this.drawnWidth !== this.width || this.drawnHeight !== this.height) {
        this.renderer.setSize(this.width, this.height, false);
        this.drawnWidth = this.width; this.drawnHeight = this.height;
      }
      const viewport = cameraViewport(this.width, this.height, state.mode === 'camera' ? state.cameraAspectRatio : null);
      const aspect = viewport.width / viewport.height;
      if (this.camera.aspect !== aspect) {
        this.camera.aspect = aspect;
        this.camera.updateProjectionMatrix();
      }
      // Clear the entire canvas first so resizing/mode changes cannot leave a
      // previous image in the letterbox. Scissor limits the later clears too.
      this.renderer.setScissorTest(false);
      // The letterbox is outside the recording aperture, so it stays media.
      if (viewport.width !== this.width || viewport.height !== this.height) {
        this.renderer.setClearColor(this.mediaColor);
        this.renderer.clear();
      }
      this.renderer.setViewport(viewport.x, viewport.y, viewport.width, viewport.height);
      this.renderer.setScissor(viewport.x, viewport.y, viewport.width, viewport.height);
      this.renderer.setScissorTest(true);
      this.renderer.setClearColor(this.background);
      this.renderer.clear();
      const behind = this.map?.background ?? null;
      if (behind !== null) {
        behind.aim(this.camera, this.skyCamera);
        this.renderer.render(behind.scene, this.skyCamera);
        // The skybox is scaled down: only depth says it is behind the map.
        this.renderer.clearDepth();
      }
      this.renderer.render(this.scene, this.camera);
      this.dirty = false;
      this.onFramePresented(tick);
    }
  };

  private readonly invalidate = (): void => { this.dirty = true; };

  private readonly pointerDown = (event: PointerEvent): void => { this.pointerStart = [event.clientX, event.clientY]; };
  private readonly pointerUp = (event: PointerEvent): void => {
    const start = this.pointerStart;
    this.pointerStart = null;
    if (event.button !== 0 || start === null || Math.hypot(event.clientX - start[0], event.clientY - start[1]) > 4) return;
    const box = this.canvas.getBoundingClientRect();
    const viewport = cameraViewport(box.width, box.height, this.state?.mode === 'camera' ? this.state.cameraAspectRatio : null);
    const x = event.clientX - box.left - viewport.x;
    const y = event.clientY - box.top - viewport.y;
    if (x < 0 || y < 0 || x > viewport.width || y > viewport.height) return;
    this.mouse.set(x / viewport.width * 2 - 1, -y / viewport.height * 2 + 1);
    this.ray.setFromCamera(this.mouse, this.camera);
    const bodies = [...this.actors.values()].filter((actor) => actor.group.visible).map((actor) => actor.body);
    const hit = this.ray.intersectObjects(bodies, false)[0];
    if (hit !== undefined) this.onSelect(String(hit.object.userData['playerId']));
  };

  private readonly contextLost = (event: Event): void => { event.preventDefault(); this.stopped = true; cancelAnimationFrame(this.raf); this.onContextLost(); };

  dispose(): void {
    this.stopped = true; cancelAnimationFrame(this.raf);
    this.resizeObserver.disconnect(); this.visibilityObserver.disconnect(); this.themeObserver.disconnect();
    this.darkMode.removeEventListener('change', this.theme);
    this.canvas.removeEventListener('pointerdown', this.pointerDown);
    this.canvas.removeEventListener('pointerup', this.pointerUp);
    this.canvas.removeEventListener('webglcontextlost', this.contextLost);
    this.controls.removeEventListener('change', this.invalidate);
    this.controls.dispose();
    this.frustum.dispose();
    this.map?.dispose(); this.map = null; this.path?.geometry.dispose();
    for (const actor of this.actors.values()) actor.heading.geometry.dispose();
    for (const trail of this.trails.values()) trail.geometry.dispose();
    for (const geometry of [this.capsule, this.ringGeometry, this.sphere, this.disc, this.box]) geometry.dispose();
    for (const material of [this.bodyA, this.bodyB, this.marker, this.flying, this.smoke, this.fire, this.headingMaterial, this.trailMaterial, this.pathMaterial, ...Object.values(this.bombMaterials)]) material.dispose();
    this.scene.clear(); this.actors.clear(); this.utilities.clear(); this.trails.clear();
    this.renderer.dispose(); this.renderer.forceContextLoss();
  }
}
