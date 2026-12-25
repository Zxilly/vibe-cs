export interface DetailSlot { index: number; texCoord: number }
export interface DetailSlots { normalTexture?: DetailSlot; occlusionTexture?: DetailSlot }
export interface TextureView { byteOffset: number; byteLength: number; buffer: number }

interface MapTextures {
  scenes: { extras: { directional: number | null; environment: { bufferView: number } } }[];
  textures: { source: number }[];
  images: { bufferView: number }[];
  bufferViews: TextureView[];
}

// watch3d_export writes the directional atlas alongside normals, AO and the
// environment. The texture index and its image buffer view are distinct IDs.
export function detailTextures(json: MapTextures, slots: DetailSlots[]) {
  const { directional, environment } = json.scenes[0].extras;
  const buffer = json.bufferViews[environment.bufferView].buffer;
  const views = new Map<number, TextureView>();
  const add = (index: number) => {
    if (views.has(index)) return;
    const image = json.images[json.textures[index].source];
    const view = json.bufferViews[image.bufferView];
    if (view.buffer !== buffer) throw new Error(`Map texture ${index} is outside the detail buffer`);
    views.set(index, view);
  };
  if (directional !== null) add(directional);
  for (const { normalTexture, occlusionTexture } of slots) {
    if (normalTexture) add(normalTexture.index);
    if (occlusionTexture) add(occlusionTexture.index);
  }
  return { directional, views };
}
