import type { ReplayPlayerRecord } from '../../../shared/desktop/dto';

export function packetEye(player: ReplayPlayerRecord, offset: number) {
  if (offset !== 0) return player.view?.eyes.find((eye) => eye.offset === offset);
  const eye = player.motion?.eye_offset_z;
  return eye == null ? undefined : { position: player.position, eye_z: eye, pitch: player.pitch, yaw: player.yaw };
}
