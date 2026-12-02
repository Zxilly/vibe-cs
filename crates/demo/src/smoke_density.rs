// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Temporal smoke density derived from the cs2parser client simulation.
//! Reference revision: <https://github.com/osztenkurden/cs2parser/blob/2d40cee057b2e4211fa45e0c68df9cf27a8a97b4/src/helpers/smokeDensity.ts>.
//! Each journal sequence advances the simulation once, including heartbeats.

use std::sync::OnceLock;

const EDGE: usize = 32;
const CELLS: usize = EDGE * EDGE * EDGE;
type Mask = [u64; CELLS / 64];

#[derive(Clone, Copy)]
pub(crate) struct Seed {
    pub position: [u8; 3],
    pub age: f32,
}

struct Grid {
    position: Vec<[u8; 3]>,
    neighbours: Vec<[usize; 6]>,
    #[cfg(test)]
    row_to_morton: Vec<usize>,
}

fn morton([x, y, z]: [u8; 3]) -> usize {
    let mut index = 0;
    for bit in 0..5 {
        for (axis, value) in [x, y, z].into_iter().enumerate() {
            index |= usize::from((value >> bit) & 1) << (3 * bit + axis);
        }
    }
    index
}

fn grid() -> &'static Grid {
    static GRID: OnceLock<Grid> = OnceLock::new();
    GRID.get_or_init(|| {
        let mut position = vec![[0; 3]; CELLS];
        #[cfg(test)]
        let mut row_to_morton = Vec::with_capacity(CELLS);
        for z in 0..32 {
            for y in 0..32 {
                for x in 0..32 {
                    let xyz = [x, y, z];
                    let index = morton(xyz);
                    position[index] = xyz;
                    #[cfg(test)]
                    row_to_morton.push(index);
                }
            }
        }
        let neighbours = position
            .iter()
            .map(|&xyz| {
                std::array::from_fn(|direction| {
                    let mut adjacent = xyz;
                    let axis = direction / 2;
                    let delta = if direction % 2 == 0 { -1 } else { 1 };
                    match adjacent[axis].checked_add_signed(delta) {
                        Some(value) if value < 32 => {
                            adjacent[axis] = value;
                            morton(adjacent)
                        }
                        _ => CELLS,
                    }
                })
            })
            .collect();
        Grid {
            position,
            neighbours,
            #[cfg(test)]
            row_to_morton,
        }
    })
}

fn is_marked(bits: &Mask, index: usize) -> bool {
    bits[index / 64] & (1 << (index % 64)) != 0
}
fn mark(bits: &mut Mask, index: usize) {
    bits[index / 64] |= 1 << (index % 64);
}

fn members(word: usize, mut bits: u64) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        if bits == 0 {
            return None;
        }
        let index = word * 64 + bits.trailing_zeros() as usize;
        bits &= bits - 1;
        Some(index)
    })
}

#[derive(Clone, Copy, Default)]
struct Cell {
    density: f32,
    horizontal: [f32; 2],
}

pub(crate) struct SmokeDensity {
    origin: [f32; 3],
    next_sequence: u32,
    current: Vec<Cell>,
    next: Vec<Cell>,
    active: Mask,
    blocked: Mask,
    seeds: Vec<(usize, f32)>,
}

impl SmokeDensity {
    pub(crate) fn new(origin: [f32; 3]) -> Self {
        Self {
            origin,
            next_sequence: 0,
            current: vec![Cell::default(); CELLS],
            next: vec![Cell::default(); CELLS],
            active: [0; 512],
            blocked: [0; 512],
            seeds: Vec::new(),
        }
    }

    /// Apply one complete record. A rejected record leaves the state unchanged.
    pub(crate) fn step(
        &mut self,
        sequence: u16,
        stop_seeding: bool,
        seeds: Option<&[Seed]>,
        masks: &[(u16, u64)],
    ) -> Result<(), &'static str> {
        if u32::from(sequence) != self.next_sequence {
            return Err("noncontiguous smoke density sequence");
        }
        if masks
            .iter()
            .any(|&(word, _)| usize::from(word) >= self.blocked.len())
        {
            return Err("smoke density mask outside grid");
        }
        if let Some(seeds) = seeds {
            if seeds.len() > usize::from(u8::MAX) {
                return Err("too many smoke density seeds");
            }
            if seeds
                .iter()
                .any(|seed| !seed.age.is_finite() || seed.position.iter().any(|&axis| axis >= 32))
            {
                return Err("invalid smoke density seed");
            }
            self.seeds.clear();
            self.seeds
                .extend(seeds.iter().map(|seed| (morton(seed.position), seed.age)));
        }
        for &(word, mask) in masks {
            self.blocked[usize::from(word)] = mask;
        }
        let grid = grid();
        if sequence == 0 {
            self.bootstrap(grid);
        } else {
            self.replenish(grid, stop_seeding);
        }
        if stop_seeding {
            self.seeds.clear();
        }
        self.propagate(grid, stop_seeding);
        self.next_sequence += 1;
        Ok(())
    }

    /// The native upload puts collision-constrained density in BA and extends RG
    /// one face into solid geometry. The lowest active Morton neighbour owns a
    /// solid cell even when that neighbour currently has zero density.
    pub(crate) fn encode_cells(&self) -> Vec<u8> {
        let grid = grid();
        let mut values = vec![0u16; CELLS];
        let mut filled = [0u64; CELLS / 64];
        let mut written = [0u64; CELLS / 64];
        for (word, &bits) in self.active.iter().enumerate() {
            for index in members(word, bits & !self.blocked[word]) {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let value = (self.current[index].density * (255.0 / 50.0)) as u8;
                let store = |i: usize, expanded: bool, values: &mut [u16], written: &mut Mask| {
                    let [x, y, z] = grid.position[i].map(usize::from);
                    let row = x + EDGE * (y + EDGE * z);
                    if value != 0 {
                        values[row] = u16::from(value) | (u16::from(expanded) << 8);
                        mark(written, row);
                    }
                };
                store(index, false, &mut values, &mut written);
                for &j in &grid.neighbours[index] {
                    if j != CELLS && is_marked(&self.blocked, j) && !is_marked(&filled, j) {
                        mark(&mut filled, j);
                        store(j, true, &mut values, &mut written);
                    }
                }
            }
        }
        let mut cells = Vec::new();
        let mut previous = None;
        let mut span = 0;
        let mut length = 0u16;
        for (word, &bits) in written.iter().enumerate() {
            for row in members(word, bits) {
                let [density, expanded] = values[row].to_le_bytes();
                if previous != Some((row, expanded)) || row % EDGE == 0 {
                    let start = u16::try_from(row).expect("32 cubed grid fits 15 bits")
                        | (u16::from(expanded) << 15);
                    cells.extend_from_slice(&start.to_le_bytes());
                    span = cells.len();
                    cells.extend_from_slice(&0u16.to_le_bytes());
                    length = 0;
                }
                length += 1;
                cells[span..span + 2].copy_from_slice(&length.to_le_bytes());
                cells.push(density);
                previous = Some((row + 1, expanded));
            }
        }
        cells
    }

    #[cfg(test)]
    pub(crate) fn iter_active_row_major(&self) -> impl Iterator<Item = (usize, f32)> + '_ {
        let grid = grid();
        // Propagation uses Morton order. Publication only needs cells that
        // propagation has reached, in the row-major wire order.
        let mut rows = [0; CELLS / 64];
        for (word, &bits) in self.active.iter().enumerate() {
            for index in members(word, bits) {
                let [x, y, z] = grid.position[index].map(usize::from);
                mark(&mut rows, x + EDGE * (y + EDGE * z));
            }
        }
        rows.into_iter()
            .enumerate()
            .flat_map(|(word, bits)| members(word, bits))
            .map(move |row| (row, self.current[grid.row_to_morton[row]].density))
    }

    fn bootstrap(&mut self, grid: &Grid) {
        for &(seed, _) in &self.seeds {
            let [x, y, z] = grid.position[seed];
            for dz in -1..=1 {
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        if [dx, dy, dz] == [0; 3] {
                            continue;
                        }
                        let (Some(x), Some(y), Some(z)) = (
                            x.checked_add_signed(dx),
                            y.checked_add_signed(dy),
                            z.checked_add_signed(dz),
                        ) else {
                            continue;
                        };
                        if x >= 32 || y >= 32 || z >= 32 {
                            continue;
                        }
                        let index = morton([x, y, z]);
                        if is_marked(&self.active, index) || is_marked(&self.blocked, index) {
                            continue;
                        }
                        self.current[index].density += 30.0;
                        self.next[index] = self.current[index];
                        mark(&mut self.active, index);
                    }
                }
            }
            mark(&mut self.active, seed);
        }
    }

    fn replenish(&mut self, grid: &Grid, stop: bool) {
        let fresh = self.seeds.iter().filter(|(_, age)| *age < 0.01).count();
        let cap = 50.0
            * ((1.0
                - f32::from(u8::try_from(fresh).expect("journal seed count is a byte")) / 40.0)
                * 3.5)
                .max(1.0);
        for (index, age) in &mut self.seeds {
            let index = *index;
            if stop {
                self.current[index].density = 0.0;
            } else {
                // Match the rounding of the client's world-space cell centres.
                let [x, y, z] = std::array::from_fn(|a| {
                    ((f32::from(grid.position[index][a]) - 16.0) * 20.0 + self.origin[a] + 10.0)
                        - self.origin[a]
                });
                if (z * z + y * y + x * x).sqrt() <= 80.0 {
                    *age *= 0.8;
                } else {
                    let support: f32 = grid.neighbours[index]
                        .iter()
                        .filter(|&&j| j < CELLS && is_marked(&self.active, j))
                        .map(|&j| (self.current[j].density / 50.0).clamp(0.0, 1.0))
                        .sum();
                    if support / 6.0 <= 0.2 {
                        *age = 1.0;
                    } else if *age > 0.0 {
                        *age *= 0.8;
                    }
                }
                self.current[index].density =
                    cap.min(self.current[index].density + (1.0 - *age) * 60.0);
            }
            mark(&mut self.active, index);
            self.next[index] = self.current[index];
        }
    }

    fn propagate(&mut self, grid: &Grid, stop: bool) {
        // A neighbour's outflow is debited immediately. Traversal order thus
        // affects float32 results. Newly reached cells start on the next record.
        let mut reached = [0; 512];
        for (word, &bits) in self.active.iter().enumerate() {
            for index in members(word, bits) {
                if is_marked(&self.blocked, index) {
                    self.next[index].density = 0.0;
                    continue;
                }
                let saturation = (self.next[index].density / 50.0).clamp(0.0, 1.0);
                let mut incoming = 0.0;
                let mut blocked_axes = 0;
                let mut densities = [0.0; 6];
                for (k, &j) in grid.neighbours[index].iter().enumerate() {
                    if j == CELLS || is_marked(&self.blocked, j) {
                        blocked_axes |= 1 << (k / 2);
                        continue;
                    }
                    let adjacent = self.current[j];
                    densities[k] = adjacent.density;
                    let weight = match k {
                        4 => 0.79,
                        5 => 1.2,
                        _ => {
                            let sign = if k % 2 == 0 { 1.0 } else { -1.0 };
                            if sign * adjacent.horizontal[k / 2] > 0.2 {
                                1.25
                            } else {
                                0.9
                            }
                        }
                    };
                    let transfer = (1.0 - saturation) * weight * (adjacent.density / 6.0);
                    self.next[j].density = (self.next[j].density - transfer).max(0.0);
                    incoming += transfer;
                    if self.current[index].density > 5.0 {
                        mark(&mut reached, j);
                    }
                }
                let cell = &mut self.next[index];
                if grid.position[index].iter().any(|&v| v == 0 || v == 31) {
                    cell.density *= 0.3;
                } else {
                    let x = if blocked_axes & 1 == 0 {
                        densities[0] - densities[1]
                    } else {
                        0.0
                    };
                    let y = if blocked_axes & 2 == 0 {
                        densities[2] - densities[3]
                    } else {
                        0.0
                    };
                    let length = (y * y + x * x).sqrt();
                    cell.horizontal = if length == 0.0 {
                        [x, y]
                    } else {
                        let inv = 1.0 / length;
                        [x * inv, y * inv]
                    };
                    cell.density =
                        (cell.density + incoming - if stop { 0.25 } else { 0.5 }).max(0.0);
                }
            }
        }
        for (word, active) in self.active.iter_mut().enumerate() {
            for index in members(word, *active) {
                self.current[index] = self.next[index];
            }
            *active |= reached[word];
        }
        std::mem::swap(&mut self.current, &mut self.next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    // First two native-client density SHA256s in the pinned upstream "boundary"
    // fixture. The digest uses little-endian float32 values in Morton order.
    #[test]
    fn native_wall_density_uses_the_first_active_morton_neighbour() {
        let mut fluid = SmokeDensity::new([0.; 3]);
        let wall = morton([16, 16, 16]);
        mark(&mut fluid.blocked, wall);
        let mut neighbours = grid().neighbours[wall];
        neighbours.sort_unstable();
        let [first, second, ..] = neighbours;
        for i in [first, second] {
            mark(&mut fluid.active, i);
        }
        fluid.current[second].density = 50.;
        let expanded_at_wall = |fluid: &SmokeDensity| {
            let encoded = fluid.encode_cells();
            let mut bytes = encoded.as_slice();
            let target = 16 + 32 * (16 + 32 * 16);
            while !bytes.is_empty() {
                let header = u16::from_le_bytes([bytes[0], bytes[1]]);
                let count = usize::from(u16::from_le_bytes([bytes[2], bytes[3]]));
                let start = usize::from(header & 0x7fff);
                if header & 0x8000 != 0 && (start..start + count).contains(&target) {
                    return bytes[4 + target - start];
                }
                bytes = &bytes[4 + count..];
            }
            0
        };
        assert_eq!(expanded_at_wall(&fluid), 0);
        fluid.current[first].density = 8.;
        assert_eq!(expanded_at_wall(&fluid), 40);
    }

    #[test]
    fn native_boundary_densities_advance_on_heartbeat() {
        let mut sim = SmokeDensity::new([0.0; 3]);
        let seeds = [
            Seed {
                position: [0; 3],
                age: 0.0,
            },
            Seed {
                position: [31; 3],
                age: 0.0,
            },
            Seed {
                position: [1; 3],
                age: 0.0,
            },
            Seed {
                position: [30; 3],
                age: 0.5,
            },
        ];
        for (seq, expected) in [
            (
                0,
                "d19615f10375e0177cd6cef4626a32ec0cb656f2e79dd2049d9d152b87432cbc",
            ),
            (
                1,
                "f87c89787553bc3f1328e46386bdfbc89d9a4ea8c10dc565bbfad35ec63557fa",
            ),
        ] {
            assert!(sim.step(seq + 1, false, None, &[]).is_err());
            assert!(sim.step(seq, false, Some(&seeds), &[(512, 0)]).is_err());
            sim.step(seq, false, (seq == 0).then_some(&seeds[..]), &[])
                .unwrap();
            let mut hash = Sha256::new();
            for cell in &sim.current {
                hash.update(cell.density.to_le_bytes());
            }
            assert_eq!(hex::encode(hash.finalize()), expected);
            let positive_in_wire_order = grid()
                .row_to_morton
                .iter()
                .enumerate()
                .map(|(row, &index)| (row, sim.current[index].density))
                .filter(|&(_, density)| density > 0.0);
            assert!(
                sim.iter_active_row_major()
                    .filter(|&(_, density)| density > 0.0)
                    .eq(positive_in_wire_order)
            );
        }
    }
}
