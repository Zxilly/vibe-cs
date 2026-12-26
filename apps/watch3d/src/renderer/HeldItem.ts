import {
  AdditiveBlending, BoxGeometry, BufferGeometry, Color, CylinderGeometry, Float32BufferAttribute,
  Group, Mesh, MeshStandardMaterial, Sprite, SpriteMaterial,
} from 'three';
import { mergeGeometries } from 'three/addons/utils/BufferGeometryUtils.js';
import type { ActorAssets } from './Operator';
import type { WorldModel } from './viewmodel/worldMesh.ts';
import { radialTexture } from './resources';
import { ACTOR_SHADOW_LAYER } from './quality';
import { category, itemKey, type Item } from './itemKey.ts';

// Small, original silhouettes for the replay overlay. Local +X is forward.
function silhouette(item: Item) {
  const parts: BufferGeometry[] = [];
  const steel = 0x38424b, dark = 0x20252d, wood = 0xb36b36;
  function part(geometry: BufferGeometry, hex: number, x: number, y: number, z = 0) {
    const color = new Color(hex);
    const colors = new Float32BufferAttribute(new Float32Array(geometry.attributes.position.count * 3), 3);
    for (let i = 0; i < colors.count; i++) colors.setXYZ(i, color.r, color.g, color.b);
    parts.push(geometry.setAttribute('color', colors).translate(x, y, z));
  }
  function rod(length: number, radius: number, x: number, y: number, color = dark) {
    part(new CylinderGeometry(radius, radius, length, 10).rotateZ(-Math.PI / 2), color, x, y);
  }
  let tip = 0;
  switch (item) {
    case 'throwable':
      part(new CylinderGeometry(1.8, 2, 6, 8), 0x637359, 13, -2);
      break;
    case 'c4':
      part(new BoxGeometry(6, 11, 9), 0x847352, 15, -2);
      part(new BoxGeometry(3, 7, 6), dark, 18, -1);
      part(new BoxGeometry(1, 2, 4), 0xa5ce70, 19.5, 1);
      break;
    case 'knife':
      rod(7, 1.15, 13, 0);
      part(new BoxGeometry(1, 4, 1.5), steel, 16, 0);
      part(new CylinderGeometry(.05, 1.7, 10, 4).rotateZ(-Math.PI / 2).scale(1, 1, .3), 0xc2ccce, 21, 0);
      break;
    case 'pistol':
      part(new BoxGeometry(11, 2.6, 2.4), steel, 18, 0);
      part(new BoxGeometry(3, 6, 2.4).rotateZ(-.25), dark, 14, -3);
      tip = 23.5;
      break;
    default: {
      const sniper = item === 'sniper', ak = item === 'ak';
      const trim = sniper ? 0x75834b : ak ? wood : dark;
      part(new BoxGeometry(11, 4, 3), trim, 5, -1);
      part(new BoxGeometry(14, 4, 3.4), steel, 16, 0);
      part(new BoxGeometry(9, 3, 3.2), trim, 26, 0);
      part(new BoxGeometry(3, 6, 2.4).rotateZ(-.26), dark, 12, -4);
      part(new BoxGeometry(4, sniper ? 4 : 8, 2.6).rotateZ(ak ? .42 : .1), dark, 20, -5);
      if (ak) part(new BoxGeometry(4, 4, 2.6).rotateZ(.82), dark, 22.6, -9);
      tip = sniper ? 48 : item === 'm4' ? 40 : 36;
      rod(tip - 30, .9, (tip + 30) / 2, 0);
      if (sniper) {
        part(new BoxGeometry(5, 3, 2), dark, 16, 3);
        rod(15, 1.7, 16, 5);
        rod(4, 2.4, 23, 5);
        rod(.3, 1.9, 25, 5, 0x60879a);
      } else if (item === 'm4') {
        part(new BoxGeometry(7, 2, 2), dark, 16, 3);
        rod(8, 1.4, 36, 0, steel);
      }
    }
  }
  const mesh = new Mesh(mergeGeometries(parts), new MeshStandardMaterial({ vertexColors: true, roughness: .52 }));
  mesh.castShadow = mesh.receiveShadow = true;
  mesh.layers.enable(ACTOR_SHADOW_LAYER);
  mesh.position.set(-13, 3, -1);
  return { mesh, tip: tip ? tip - 13 : 0 };
}

type Display = { mesh: Group | Mesh; tip: number };

export class HeldItem extends Group {
  private readonly fallback = new Map<Item, Display>();
  private readonly models = new Map<string, Display>();
  private custom?: { key: string; model: WorldModel; display: Display };
  private readonly flash = new Sprite(new SpriteMaterial({ map: radialTexture(),
    color: new Color(9, 3.5, .6), blending: AdditiveBlending, depthWrite: false }));
  private active?: Display;
  private itemName = '';
  private definition?: number;
  private key = '';
  private kind?: Item;

  get displayedMesh() { return this.active?.mesh; }

  constructor() {
    super();
    this.add(this.flash);
  }

  sync(assets: ActorAssets, name: string, shooting: boolean, time: number, definition?: number,
    customKey?: string, customModel?: WorldModel) {
    if (name !== this.itemName || definition !== this.definition) {
      this.itemName = name;
      this.definition = definition;
      this.key = itemKey(name, definition);
      this.kind = category(this.key);
    }
    const kind = this.kind;
    let next: Display | undefined;
    if (customKey && customModel && kind) {
      if (this.custom?.key !== customKey || this.custom.model !== customModel) {
        if (this.custom) this.remove(this.custom.display.mesh);
        const mesh = customModel.scene.clone();
        const [x, y, z] = customModel.hand;
        mesh.position.set(-x, -z, y);
        const flash = kind !== 'knife' && kind !== 'c4' && kind !== 'throwable';
        const display: Display = { mesh, tip: flash ? customModel.max[0] - x : 0 };
        this.custom = { key: customKey, model: customModel, display };
        this.add(mesh);
      }
      next = this.custom.display;
    } else if (this.custom) {
      if (this.active === this.custom.display) this.active = undefined;
      this.remove(this.custom.display.mesh);
      this.custom = undefined;
    }
    if (!next) {
      next = this.models.get(this.key);
      if (!next && kind) {
        const model = assets.get(this.key);
        if (model) {
          const mesh = model.scene.clone();
          const [x, y, z] = model.hand;
          mesh.position.set(-x, -z, y);
          const flash = kind !== 'knife' && kind !== 'c4' && kind !== 'throwable';
          next = { mesh, tip: flash ? model.max[0] - x : 0 };
          this.models.set(this.key, next);
          this.add(mesh);
        } else {
          next = this.fallback.get(kind);
          if (!next) {
            next = silhouette(kind);
            this.fallback.set(kind, next);
            this.add(next.mesh);
          }
        }
      }
    }
    if (this.active !== next) {
      if (this.active) this.active.mesh.visible = false;
      this.active = next;
      if (next) {
        next.mesh.visible = true;
        this.flash.position.set(next.tip + 3, next.mesh.position.y, next.mesh.position.z);
      }
    }
    this.flash.visible = shooting && !!this.active?.tip;
    if (this.flash.visible) {
      const pulse = .5 + .5 * Math.cos(time * 80);
      this.flash.scale.setScalar(12 + 14 * pulse);
      this.flash.material.opacity = .45 + .55 * pulse;
    }
  }
}
