import type { PerspectiveCamera } from 'three';
import type { ViewmodelProfile, WeaponView } from '../../types/sandbox';

// The grip in the supplied meshes was framed against the classic profile.
// Source measures horizontal FOV at 4:3 and offsets in right/forward/up inches.
const classic: ViewmodelProfile = { left: false, x: 2.5, y: 0, z: -1.5, fov: 68 };
const minFov = 54;
const minHalfWidth = Math.tan(Math.PI * minFov / 360);

export function setWeaponCamera(camera: PerspectiveCamera, aspect: number,
  view: Exclude<WeaponView, 'hidden'>, profile = classic) {
  const mirror = (view === 'player' ? profile.left : view === 'left') ? -1 : 1;
  const { x, y, z, fov } = profile;
  const horizontal = fov >= minFov && fov <= 68 ? fov : classic.fov;
  // Protect the grip from cropping on portrait and narrow video splits.
  const half = Math.max(.75 * Math.tan(Math.PI * horizontal / 360), minHalfWidth / aspect);
  const vertical = 360 / Math.PI * Math.atan(half);
  if (camera.aspect !== aspect || camera.fov !== vertical) {
    camera.aspect = aspect;
    camera.fov = vertical;
    camera.updateProjectionMatrix();
  }
  if (Math.abs(x) <= 2.5 && Math.abs(y) <= 2 && Math.abs(z) <= 2) {
    camera.position.set(mirror * (classic.x - x), classic.z - z, y - classic.y).multiplyScalar(.0254);
  } else camera.position.set(0, 0, 0);
  return mirror;
}
