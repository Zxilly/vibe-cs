import { BoxGeometry, DataTexture, Mesh, PerspectiveCamera, Vector2, Vector3, Vector4 } from 'three';
import { Fn, float, positionWorld, texture, uniform, uniformArray, uv, vec3, vec4 } from 'three/tsl';
import { MeshBasicNodeMaterial, WGSLNodeBuilder, WebGPURenderer } from 'three/webgpu';
import { describe, expect, it } from 'vitest';

import {
  createWaterOpaqueSceneUniforms, tslShadeWater, type WaterFancyUniforms, type WaterFlowUniforms,
} from './mapWaterShader';

function compileWgsl(material: MeshBasicNodeMaterial): string {
  const mesh = new Mesh(new BoxGeometry(1, 1, 1), material);
  const renderer = new WebGPURenderer({ canvas: { width: 1, height: 1, style: {} } as unknown as HTMLCanvasElement });
  (renderer as unknown as { hasFeature: () => boolean; backend: { renderer: unknown } }).hasFeature = () => true;
  (renderer as unknown as { backend: { renderer: unknown } }).backend.renderer = renderer;
  const builder = new WGSLNodeBuilder(mesh, renderer) as unknown as {
    camera: PerspectiveCamera;
    build(): void;
    fragmentShader: string;
  };
  builder.camera = new PerspectiveCamera();
  builder.build();
  mesh.geometry.dispose();
  return builder.fragmentShader;
}

describe('csgo_water_fancy 5c-2 and csgo_water flow 19-4 TSL', () => {
  it('compiles full fancy water (waves, debris, debris normals, foam, caustics, SSR, skybox fade) to WGSL', () => {
    const tex = new DataTexture(new Uint8Array([128, 128, 128, 255]), 1, 1);
    const texNode = texture(tex);
    const opaqueScene = createWaterOpaqueSceneUniforms();
    const fancy: WaterFancyUniforms = {
      kind: 'fancy',
      wavesMap: texNode,
      wavesTexture: tex,
      waterTime: uniform(1.0),
      waterColumn: uniform(new Vector4(16, 1, 1, 1)),
      waterOptics: uniform(new Vector2(0, 0.75)),
      waterBody: uniform(new Vector3(1, 1, 1)),
      fogColor: uniform(new Vector3(0.1, 0.2, 0.25)),
      waterGlint: uniform(new Vector4(0.02, 5, 64, 0.04)),
      waterRefractionLimit: uniform(0.1),
      waveOctave: uniformArray([new Vector4(1, 1, 0.5, 0), new Vector4(2, 2, 0.3, 0), new Vector4(4, 4, 0.2, 1), new Vector4(8, 8, 0.1, 1)], 'vec4'),
      waveOffset: uniformArray([new Vector2(), new Vector2(), new Vector2(), new Vector2()], 'vec2'),
      waveOffsetData: [new Vector2(), new Vector2(), new Vector2(), new Vector2()],
      waveIterations: uniform(3, 'int'),
      waveShape: uniform(new Vector4(1, 1, 0.5, 1)),
      waterRoughness: uniform(new Vector2(0.2, 0.6)),
      decayColor: uniform(new Vector3(0.4, 0.7, 0.8)),
      waterWaveOptics: uniform(new Vector4(1.5, 0.25, 0.1, 1)),
      waterSurface: uniform(new Vector4(10, 1, 1, 1)),
      waterCubeRoughness: uniform(new Vector2(0.25, 0.25)),
      waterSpecular: uniform(new Vector4(2, 0.7, 100, 0.1)),
      waterBlueNoise: texNode,
      ssr: {
        waterSSRSteps: uniform(35, 'int'),
        waterSSRTrace: uniform(new Vector4(0.1, 0.005, 2.5, 1)),
        waterSSRBoost: uniform(new Vector2(1, 0.5)),
      },
      debris: {
        debrisMap: texNode,
        debrisShape: uniform(new Vector4(0, 1, 64, 4)),
        debrisTint: uniform(new Vector3(1, 1, 1)),
      },
      debrisNormal: {
        waterDebrisNormalMap: texNode,
        waterDebrisNormalStrength: uniform(1.0),
      },
      foam: {
        waterFoamMap: texNode,
        waterFoamShape: uniform(new Vector3(100, 0.1, 1)),
        waterFoamRange: uniform(new Vector2(0, 1)),
        waterFoamColor: uniform(new Vector3(0.8, 0.85, 0.9)),
      },
      caustics: {
        waterCausticShape: uniform(new Vector4(1.2, 0.4, 1, 100)),
        waterCausticLight: uniform(new Vector2(7, 0.2)),
        waterCausticsTint: uniform(new Vector3(0.47, 0.58, 0.57)),
        waterTriplanarCaustics: uniform(false),
      },
      skyboxFade: {
        waterFadeBounds: uniform(new Vector4(0, 0, 0.001, 0.001)),
        waterFadeRange: uniform(0.2),
      },
    };

    const material = new MeshBasicNodeMaterial();
    material.fragmentNode = Fn(() => tslShadeWater({
      water: fancy,
      skyCopy: false,
      opaqueScene,
      worldPos: positionWorld,
      fragDepth: float(0.5),
      mapUv: uv(),
      paint: vec4(0.5, 0.3, 0.4, 1.0),
      bakedLighting: vec4(0.5, 0.5, 0.5, 1.0),
      shadowMapSample: vec4(0.0),
      sunDirection: vec3(0.3, 0.9, 0.2),
      sunColor: vec3(1.5, 1.4, 1.3),
      sunVisibilityFn: (b) => b,
      pointLightingFn: () => vec3(0.0),
      localLights: null,
      localReflection: null,
      fogTransferFn: null,
      tonemapFn: (c) => c,
      mapOutputLinear: uniform(false),
    }))();

    const wgsl = compileWgsl(material);
    expect(wgsl).toContain('textureSampleBias');
    expect(wgsl).toContain('discard');
    expect(wgsl).toContain('1.15');
    material.dispose();
    tex.dispose();
  });

  it('compiles flow-map water (19-4) with opaque scene refraction to WGSL', () => {
    const tex = new DataTexture(new Uint8Array([128, 128, 128, 255]), 1, 1);
    const texNode = texture(tex);
    const opaqueScene = createWaterOpaqueSceneUniforms();
    const flow: WaterFlowUniforms = {
      kind: 'flow',
      wavesMap: texNode,
      wavesTexture: tex,
      waterTime: uniform(2.0),
      waterColumn: uniform(new Vector4(16, 1, 1, 1)),
      waterOptics: uniform(new Vector2(0, 0.75)),
      waterBody: uniform(new Vector3(1, 1, 1)),
      fogColor: uniform(new Vector3(0.1, 0.2, 0.25)),
      waterGlint: uniform(new Vector4(0.02, 5, 64, 0.04)),
      waterRefractionLimit: uniform(0.1),
      waterFlowMap: texNode,
      waterNoiseMap: texNode,
      waterFlowScale: uniform(new Vector4(1, 1, 1, 1)),
      waterFlowTiming: uniform(new Vector4(1, 1, 1, 1)),
      waterFlowBump: uniform(new Vector4(1, 1, 0.05, 0)),
      waterFlowDepth: uniform(new Vector2(0, 64)),
      waterRefractionTint: uniform(new Vector3(0.8, 0.95, 1.0)),
      waterFlowReflectionDirection: uniform(new Vector3(0, 1, 0)),
      waterFlowReflection: uniform(new Vector4(1, 1, 1, 16)),
    };

    const material = new MeshBasicNodeMaterial();
    material.fragmentNode = Fn(() => tslShadeWater({
      water: flow,
      skyCopy: false,
      opaqueScene,
      worldPos: positionWorld,
      fragDepth: float(0.5),
      mapUv: uv(),
      paint: vec4(0.0),
      bakedLighting: vec4(0.5, 0.5, 0.5, 1.0),
      shadowMapSample: null,
      sunDirection: vec3(0.3, 0.9, 0.2),
      sunColor: vec3(1.5, 1.4, 1.3),
      sunVisibilityFn: (b) => b,
      pointLightingFn: () => vec3(0.0),
      localLights: null,
      localReflection: null,
      fogTransferFn: null,
      tonemapFn: (c) => c,
      mapOutputLinear: uniform(false),
    }))();

    const wgsl = compileWgsl(material);
    expect(wgsl).toContain('0.311');
    material.dispose();
    tex.dispose();
  });
});
