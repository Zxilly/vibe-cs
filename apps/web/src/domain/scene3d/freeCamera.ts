import type { CameraSample } from '../../shared/desktop/dto';
import { quaternionToSourceYawPitch } from './scene3dView/cameraMath';

export interface FreeCameraKey {
  tick: number;
  x: number;
  y: number;
  z: number;
  yaw: number;
  pitch: number;
  roll: number;
  fov: number;
}

export interface FreeCameraControl {
  pose: FreeCameraKey;
  /** Only a draft overrides the native path. The idle inspector rounds the tick to place keys. */
  previewing: boolean;
  onPreview: (pose: FreeCameraKey | null) => void;
  onCommit: (pose: FreeCameraKey) => void;
}

const radians = Math.PI / 180;

export function poseFromSample(sample: CameraSample): FreeCameraKey {
  const [x, y, z, w] = sample.quaternion;
  const roll = Math.atan2(2 * (w * x + y * z), 1 - 2 * (x * x + y * y)) / radians;
  return { tick: sample.tick, ...sample.position, ...quaternionToSourceYawPitch(sample.quaternion), roll, fov: sample.fov };
}

// Source QAngle uses Z yaw, Y pitch, X roll. Keep roll in the quaternion for native rendering.
export function sampleFromPose(pose: FreeCameraKey, timeSeconds: number): CameraSample {
  const { x, y, z, tick, fov } = pose;
  const yaw = pose.yaw * radians / 2;
  const pitch = pose.pitch * radians / 2;
  const roll = pose.roll * radians / 2;
  const cy = Math.cos(yaw), sy = Math.sin(yaw);
  const cp = Math.cos(pitch), sp = Math.sin(pitch);
  const cr = Math.cos(roll), sr = Math.sin(roll);
  return { position: { x, y, z }, tick, fov, timeSeconds, quaternion: [
    cy * cp * sr - sy * sp * cr,
    cy * sp * cr + sy * cp * sr,
    sy * cp * cr - cy * sp * sr,
    cy * cp * cr + sy * sp * sr,
  ] };
}

export function translateCamera(pose: FreeCameraKey, forward: number, right: number, up: number): FreeCameraKey {
  const yaw = pose.yaw * radians;
  const pitch = pose.pitch * radians;
  return {
    ...pose,
    x: pose.x + forward * Math.cos(yaw) * Math.cos(pitch) + right * Math.sin(yaw),
    y: pose.y + forward * Math.sin(yaw) * Math.cos(pitch) - right * Math.cos(yaw),
    z: pose.z - forward * Math.sin(pitch) + up,
  };
}
