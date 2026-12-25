import assert from 'node:assert/strict';
import test from 'node:test';
import {
  Mesh, NodeMaterial, PerspectiveCamera, PlaneGeometry, Scene, WebGPURenderer, WGSLNodeBuilder,
} from 'three/webgpu';
import { pass, uniform } from 'three/tsl';
import { contactVisibility } from '../src/renderer/contactVisibility.ts';
import { createCS2VPost } from '../src/renderer/shaders/vpost.ts';

// Inspect the generated VPOST graph without creating a device or compiling shaders.
for (const samples of [0, 4]) {
  test(`contact reads only the current scene depth at ${samples}x MSAA and adds no pass`, () => {
    const renderer = new WebGPURenderer({ canvas: { width: 128, height: 128 } });
    renderer.hasFeature = renderer.hasCompatibility = () => false;
    renderer._bindings = { getSharedBindGroup: group => group };
    const camera = new PerspectiveCamera(42, 1, 0.04, 180);
    const world = pass(new Scene(), camera, { samples });
    const actors = pass(new Scene(), camera, { samples: 0 });
    const contact = contactVisibility(world.getTextureNode('depth'), camera, uniform(0.003));
    const post = createCS2VPost(world.getTextureNode(), actors.getTextureNode(), contact);
    const graph = () => {
      const material = new NodeMaterial();
      material.fragmentNode = post.outputNode;
      const builder = new WGSLNodeBuilder(new Mesh(new PlaneGeometry(), material), renderer);
      builder.scene = new Scene();
      builder.camera = camera;
      builder.context.material = material;
      return builder.build();
    };
    const lit = graph();
    assert.equal(lit.updateBeforeNodes.length, 2); // Scene and bloom
    assert.ok(lit.updateBeforeNodes.includes(world));
    const depth = samples ? 'texture_depth_multisampled_2d' : 'texture_depth_2d';
    assert.ok(lit.fragmentShader.includes(depth));
    assert.equal(lit.fragmentShader.match(/textureLoad\(/g)?.length, 9); // Center + eight taps
    post.setQuality('low');
    const low = graph();
    assert.deepEqual(low.updateBeforeNodes, [world]);
    assert.doesNotMatch(low.fragmentShader, /texture_depth/);
    post.dispose();
    actors.dispose();
    world.dispose();
  });
}
