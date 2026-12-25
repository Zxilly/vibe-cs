import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { Raycaster, Texture, Vector3 } from 'three/webgpu';
import { exteriorPanels } from '../src/renderer/exteriorPanels.ts';
import { FloorGeometry } from '../src/renderer/floorGeometry.ts';

function building(id) {
  const gltf = JSON.parse(readFileSync(new URL('../public/maps/' + id + '/scene.gltf', import.meta.url)));
  const textures = gltf.textures.map(() => new Texture());
  const panels = exteriorPanels(id, textures, gltf.materials.length);
  for (const panel of panels) {
    const texture = textures.indexOf(panel.material.map);
    const { base, material, cells } = panel.material.userData.panelSlots;
    assert.equal(base, texture);
    assert.ok(material >= gltf.materials.length);
    assert.ok(cells.some(([x, y, z, radius, area, tile, slot]) =>
      panel.geometry.boundingSphere.center.equals(new Vector3(x, y, z))
      && radius > 0 && area > 0 && tile > 0 && slot === material));
    assert.ok(gltf.materials.some(m => m.pbrMetallicRoughness.baseColorTexture?.index === texture),
      panel.name + ' must reuse a shipped albedo');
    const { attributes } = panel.geometry;
    for (const channel of ['normal', 'color', 'uv', '_vlight']) {
      assert.equal(attributes[channel].count, attributes.position.count);
    }
  }
  return panels;
}

function height(panels, x, y) {
  const ray = new Raycaster(new Vector3(x, y, 5000), new Vector3(0, 0, -1));
  return ray.intersectObjects(panels)[0]?.point.z;
}

test('Nuke west annex meets the fan feet and leaves the service notch open', () => {
  const panels = building('de_nuke');
  assert.equal(height(panels, -2600, -1600), 232);
  assert.equal(height(panels, -3040, -2300), 232);
  assert.equal(height(panels, -3040, -1600), undefined);
  const floors = new FloorGeometry(-495);
  floors.add(panels[0]);
  floors.setRange(-Infinity, -495);
  assert.equal(panels[0].visible, false);
  floors.setRange(-Infinity, Infinity);
  assert.equal(panels[0].visible, true);
});

test('Mirage roofs step down at the palace and stop before the eastern alley', () => {
  const panels = building('de_mirage');
  assert.equal(height(panels, 1000, -1500), 556);
  assert.equal(height(panels, 520, -2000), 392);
  assert.equal(height(panels, 1040, -2048), 240);
  assert.equal(height(panels, 1320, -1500), undefined);
  assert.equal(height(panels, 720, -1400), undefined);
});

test('Mirage west wall closes the outside face but stops at the CT arch', () => {
  const meshes = building('de_mirage');
  const ray = new Raycaster(new Vector3(-2250, -1737, -156), new Vector3(1, 0, 0), 0, 256);
  assert.equal(ray.intersectObjects(meshes)[0]?.point.x, -2112);
  ray.ray.origin.y = -1904;
  assert.equal(ray.intersectObjects(meshes).length, 0);
  ray.ray.origin.z = -100;
  assert.equal(ray.intersectObjects(meshes)[0]?.point.x, -2112);
  ray.ray.origin.set(-2250, -1812, -156);
  assert.equal(ray.intersectObjects(meshes)[0]?.point.x, -2112);
});

test('Cache end bays meet the existing high roof without covering it twice', () => {
  const panels = building('de_cache');
  assert.equal(height(panels, 0, -1440), 2390);
  assert.equal(height(panels, 0, -512), 2390);
  assert.equal(height(panels, 0, -800), undefined);
  const ray = new Raycaster(new Vector3(0, -2000, 1800), new Vector3(0, 1, 0));
  assert.equal(ray.intersectObjects(panels)[0]?.point.y, -1810);
  assert.deepEqual(exteriorPanels('de_dust2', []), []);
});
