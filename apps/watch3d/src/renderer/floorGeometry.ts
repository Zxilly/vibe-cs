import { NoBlending, NormalBlending, type Mesh } from 'three/webgpu';

interface FloorMesh {
  mesh: Mesh;
  min: number;
  max: number;
  split?: { upperStart: number; lowerEnd: number };
}

/** Static glTF map primitives and the shader both use Source Z, before the table transform. */
export class FloorGeometry {
  private readonly boundary?: number;
  private readonly meshes: FloorMesh[] = [];
  private scratch = new Uint32Array(0);
  private minZ = -Infinity;
  private maxZ = Infinity;

  constructor(boundary?: number) {
    this.boundary = boundary;
  }

  add(mesh: Mesh) {
    const { geometry } = mesh;
    if (!geometry.boundingBox) geometry.computeBoundingBox();
    const box = geometry.boundingBox!;
    const entry: FloorMesh = { mesh, min: box.min.z, max: box.max.z };
    const z = this.boundary;
    if (z !== undefined && entry.min < z && entry.max >= z) {
      entry.split = this.partition(mesh, z);
    }
    this.meshes.push(entry);
    this.apply(entry);
  }

  setRange(minZ: number, maxZ: number) {
    if (this.minZ === minZ && this.maxZ === maxZ) return;
    this.minZ = minZ;
    this.maxZ = maxZ;
    for (const entry of this.meshes) this.apply(entry);
  }

  private apply({ mesh, min, max, split }: FloorMesh) {
    mesh.visible = this.minZ < this.maxZ && max >= this.minZ && min < this.maxZ;
    if (!split || !mesh.visible) return;
    const start = this.minZ >= this.boundary! ? split.upperStart : 0;
    const end = this.maxZ <= this.boundary! ? split.lowerEnd : mesh.geometry.index!.count;
    mesh.geometry.setDrawRange(start, end - start);
  }

  private partition({ material, geometry }: Mesh, boundary: number) {
    const { index, drawRange, groups } = geometry;
    // Preserve draw order for blending, decals and grouped materials.
    if (!index || groups.length || drawRange.start || drawRange.count < index.count
      || Array.isArray(material) || material.transparent || !material.depthWrite
      || (material.blending !== NormalBlending && material.blending !== NoBlending)) return;

    // Stable [lower | crossing | upper] order lets either floor draw a contiguous
    // range, with the shader clipping the crossing triangles in both views.
    const { count, array } = index;
    const position = geometry.attributes.position;
    const size = count + count / 3;
    if (this.scratch.length < size) this.scratch = new Uint32Array(size);
    const sorted = this.scratch.subarray(0, count);
    const sides = this.scratch.subarray(count);
    const sizes = [0, 0, 0];
    for (let i = 0; i < count; i += 3) {
      const a = position.getZ(array[i]);
      const b = position.getZ(array[i + 1]);
      const c = position.getZ(array[i + 2]);
      const side = Math.max(a, b, c) < boundary ? 0 : Math.min(a, b, c) >= boundary ? 2 : 1;
      sides[i / 3] = side;
      sizes[side] += 3;
    }
    const upperStart = sizes[0];
    const lowerEnd = upperStart + sizes[1];
    const next = [0, upperStart, lowerEnd];
    for (let i = 0; i < count; i += 3) {
      const side = sides[i / 3];
      const dst = next[side];
      sorted[dst] = array[i];
      sorted[dst + 1] = array[i + 1];
      sorted[dst + 2] = array[i + 2];
      next[side] += 3;
    }
    array.set(sorted);
    index.needsUpdate = true;
    return { upperStart, lowerEnd };
  }
}
