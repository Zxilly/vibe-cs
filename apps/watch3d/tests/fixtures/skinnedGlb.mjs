// One hand joint carrying a triangle. Each authored take translates that
// joint by a different number of centimetres over one second.
export function skinnedGlb(names = ['Armature|idle', 'custom_shoot01', 'reload', 'Draw', 'lookat02'], edit = () => {}) {
  const bin = [], views = [], accessors = [];
  let offset = 0;
  function attribute(array, count, type, bounds) {
    const bytes = Buffer.from(array.buffer);
    const bufferView = views.push({ buffer: 0, byteLength: bytes.length, byteOffset: offset }) - 1;
    bin.push(bytes);
    offset += bytes.length;
    return accessors.push({ bufferView, type, count, componentType: array instanceof Uint8Array ? 5121 : 5126,
      ...bounds }) - 1;
  }
  const attributes = {
    POSITION: attribute(new Float32Array([0, 0, -.4, .01, 0, -.4, .01, .01, -.4]), 3, 'VEC3',
      { min: [0, 0, -.4], max: [.01, .01, -.4] }),
    JOINTS_0: attribute(new Uint8Array(12), 3, 'VEC4'),
    WEIGHTS_0: attribute(new Float32Array([1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0]), 3, 'VEC4'),
  };
  const input = attribute(new Float32Array([0, 1]), 2, 'SCALAR', { min: [0], max: [1] });
  const animations = names.map((name, i) => ({
    name,
    samplers: [{ input, output: attribute(new Float32Array([0, 0, 0, .01 * (i + 1), 0, 0]), 2, 'VEC3') }],
    channels: [{ sampler: 0, target: { node: 0, path: 'translation' } }],
  }));
  const doc = {
    asset: { version: '2.0' }, scene: 0, scenes: [{ nodes: [0, 1] }],
    nodes: [{ name: 'Hand' }, { name: 'Sleeve', mesh: 0, skin: 0 }],
    skins: [{ joints: [0] }], meshes: [{ primitives: [{ attributes }] }],
    buffers: [{ byteLength: offset }], accessors, bufferViews: views, animations,
  };
  edit(doc);
  const json = Buffer.from(JSON.stringify(doc));
  const pad = Buffer.alloc((4 - json.length % 4) % 4, 32);
  const size = json.length + pad.length;
  return new File([
    new Uint32Array([0x46546c67, 2, 28 + size + offset, size, 0x4e4f534a]),
    json, pad, new Uint32Array([offset, 0x004e4942]), ...bin,
  ], 'sample.glb');
}
