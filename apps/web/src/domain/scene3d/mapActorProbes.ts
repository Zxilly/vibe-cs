import { Vector3, type Data3DTexture } from 'three';

/** Uniform objects shared by the actors and voxel smoke of one renderer. */
export function mapActorProbeUniforms() {
  return {
    actorProbes: { value: null as Data3DTexture | null },
    probeOrigin: { value: new Vector3() },
    probeInvSize: { value: new Vector3() },
    probeHalfTexel: { value: new Vector3() },
    hasActorProbes: { value: false },
  };
}

export type MapActorProbeUniforms = ReturnType<typeof mapActorProbeUniforms>;

export const MAP_ACTOR_PROBES = `
uniform highp sampler3D actorProbes;
uniform vec3 probeOrigin;
uniform vec3 probeInvSize;
uniform vec3 probeHalfTexel;
uniform bool hasActorProbes;

vec4 sampleActorProbe(vec3 world) {
  vec3 source = vec3(world.x, -world.z, world.y);
  return texture(actorProbes, (source - probeOrigin) * probeInvSize + probeHalfTexel);
}

vec3 actorProbeIrradiance(vec4 probe) {
  return probe.rgb * probe.rgb * 4.0;
}
`;
