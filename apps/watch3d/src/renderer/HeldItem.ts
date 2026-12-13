import {
  AdditiveBlending, BoxGeometry, BufferGeometry, Color, CylinderGeometry, Float32BufferAttribute,
  Group, Mesh, MeshStandardMaterial, Sprite, SpriteMaterial,
} from 'three';
import { mergeGeometries } from 'three/addons/utils/BufferGeometryUtils.js';
import type { ActorAssets } from './Operator';
import { radialTexture } from './resources';

// Small, original silhouettes for the replay overlay. Local +X is forward.
type Item = 'sniper' | 'ak' | 'm4' | 'rifle' | 'pistol' | 'knife' | 'c4' | 'throwable';

function itemKey(name: string) {
  const id = name.toLowerCase().replace(/^weapon_/, '').replace(/[^a-z0-9]/g, '');
  if (/knife|bayonet|karambit|daggers/.test(id)) return 'knife';
  switch (id) {
    case 'm4a1silencer': case 'm4a1s': return 'm4a1_silencer';
    case 'uspsilencer': case 'usps': return 'usp_silencer';
    case 'm4a4': return 'm4a1';
    case 'glock18': return 'glock';
    case 'deserteagle': return 'deagle';
    case 'incendiarygrenade': return 'incgrenade';
    default: return id;
  }
}

function category(id: string): Item | undefined {
  if (/awp|ssg08|scout|scar20|g3sg1/.test(id)) return 'sniper';
  if (id === 'knife') return 'knife';
  if (/grenade|flashbang|molotov|decoy/.test(id)) return 'throwable';
  if (/c4/.test(id)) return 'c4';
  if (/glock|usp|p2000|hkp2000|p250|fiveseven|tec9|cz75|deagle|deserteagle|elite|berettas|revolver/.test(id)) return 'pistol';
  if (id.includes('ak47')) return 'ak';
  if (id.includes('m4a')) return 'm4';
  if (/aug|famas|galil|sg55|mp[579]|mac10|p90|ump|bizon|nova|mag7|xm1014|sawedoff|negev|m249/.test(id)) return 'rifle';
}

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
  mesh.position.set(-13, 3, -1);
  return { mesh, tip: tip ? tip - 13 : 0 };
}

type Display = { mesh: Group | Mesh; tip: number };

export class HeldItem extends Group {
  private readonly fallback = new Map<Item, Display>();
  private readonly models = new Map<string, Display>();
  private readonly flash = new Sprite(new SpriteMaterial({ map: radialTexture(),
    color: new Color(9, 3.5, .6), blending: AdditiveBlending, depthWrite: false }));
  private active?: Display;
  private itemName = '';
  private key = '';
  private kind?: Item;

  constructor() {
    super();
    this.add(this.flash);
  }

  sync(assets: ActorAssets, name: string, shooting: boolean, time: number) {
    if (name !== this.itemName) {
      this.itemName = name;
      this.key = itemKey(name);
      this.kind = category(this.key);
    }
    const kind = this.kind;
    let next = this.models.get(this.key);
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
