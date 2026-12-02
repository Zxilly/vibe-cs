//! Decode the blocked cells and seeds in CS2 smoke journals. The seeded
//! reconstruction uses the obstacle masks documented by `PureSkill` CSDS telemetry:
//! <https://docs.pureskill.gg/datascience/adx/cs2/csds/spec/#smoke_voxel---telemetry>

use vibe_cs_domain::ReplaySmokeRun;

const EDGE: usize = 32;
const PLANE: usize = EDGE * EDGE;
const CORE_STEPS: usize = 6;
const CORE_DENSITY: u8 = u8::MAX;
// A light fringe extends the mature cloud toward the native Mirage shadow boundary.
const FRINGE_DENSITY: u8 = 32;

#[derive(Debug)]
pub(crate) struct SmokeVoxelFrame {
    pub sequence: u16,
    pub occupied: Vec<ReplaySmokeRun>,
}

fn take<'a>(input: &mut &'a [u8], count: usize) -> Result<&'a [u8], &'static str> {
    let (value, rest) = input
        .split_at_checked(count)
        .ok_or("truncated smoke journal")?;
    *input = rest;
    Ok(value)
}

fn word(input: &mut &[u8]) -> Result<u16, &'static str> {
    let bytes = take(input, 2)?;
    Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
}

// The low six Morton bits select one voxel in a 4³ tile. The next nine
// bits select the tile in the enclosing 8³ array.
fn position(morton: usize) -> [u8; 3] {
    std::array::from_fn(|axis| {
        (0..5).fold(0, |v, bit| {
            v | (u8::from((morton >> (3 * bit + axis)) & 1 != 0) << bit)
        })
    })
}

fn seed_fill(seeds: &[[u8; 3]], tiles: &[Option<u64>; 512]) -> Vec<ReplaySmokeRun> {
    if seeds.is_empty() {
        return Vec::new();
    }

    // One word holds the 32 X coordinates at a given Y and Z.
    let mut open = [0_u32; PLANE];
    let (mut min_y, mut max_y) = (EDGE - 1, 0);
    let (mut min_z, mut max_z) = (EDGE - 1, 0);
    for (tile, mask) in tiles.iter().enumerate() {
        let Some(mask) = mask else { continue };
        let [x, y, z] = position(tile << 6).map(usize::from);
        min_y = min_y.min(y);
        max_y = max_y.max(y + 3);
        min_z = min_z.min(z);
        max_z = max_z.max(z + 3);
        let clear = !mask;
        for local_z in 0..4 {
            let morton_z = ((local_z & 1) << 2) | ((local_z & 2) << 4);
            for local_y in 0..4 {
                let morton = morton_z | ((local_y & 1) << 1) | ((local_y & 2) << 3);
                // X occupies Morton bits zero and three. Gather the four cells in this row.
                let row = (clear >> morton) & 3 | (((clear >> (morton + 8)) & 3) << 2);
                let row = u32::try_from(row).expect("tile row is four bits");
                open[(z + local_z) * EDGE + y + local_y] |= row << x;
            }
        }
    }

    let mut initial = [0_u32; PLANE];
    for &[x, y, z] in seeds {
        let row = usize::from(z) * EDGE + usize::from(y);
        let seed = (1 << x) & open[row];
        initial[row] |= seed;
        open[row] &= !seed;
    }
    let mut dense = initial;
    let mut scratch = [0_u32; PLANE];
    let mut frontier = &mut initial;
    let mut next = &mut scratch;
    for depth in 1..=CORE_STEPS + 1 {
        for z in min_z..=max_z {
            for y in min_y..=max_y {
                let row = z * EDGE + y;
                let x = frontier[row];
                let before_y = if y > 0 { frontier[row - 1] } else { 0 };
                let after_y = if y + 1 < EDGE { frontier[row + 1] } else { 0 };
                let before_z = if z > 0 { frontier[row - EDGE] } else { 0 };
                let after_z = if z + 1 < EDGE {
                    frontier[row + EDGE]
                } else {
                    0
                };
                let reached =
                    ((x << 1) | (x >> 1) | before_y | after_y | before_z | after_z) & open[row];
                next[row] = reached;
                open[row] &= !reached;
                if depth <= CORE_STEPS {
                    dense[row] |= reached;
                }
            }
        }
        (frontier, next) = (next, frontier);
    }

    // After the seventh step the frontier contains only the light fringe.
    let mut runs: Vec<ReplaySmokeRun> = Vec::new();
    for row in min_z * EDGE..(max_z + 1) * EDGE {
        let mut occupied = dense[row] | frontier[row];
        while occupied != 0 {
            let x = occupied.trailing_zeros();
            let is_dense = dense[row] & (1 << x) != 0;
            let bits = if is_dense { dense[row] } else { frontier[row] };
            let length = (bits >> x).trailing_ones();
            let start = u16::try_from(row * EDGE + x as usize).expect("voxel index is in the grid");
            let len = u16::try_from(length).expect("a row has at most 32 voxels");
            let density = if is_dense {
                CORE_DENSITY
            } else {
                FRINGE_DENSITY
            };
            if let Some((previous_start, previous_len, previous_density)) = runs.last_mut()
                && *previous_start + *previous_len == start
                && *previous_density == density
            {
                *previous_len += len;
            } else {
                runs.push((start, len, density));
            }
            occupied &= u32::MAX.checked_shl(x + length).unwrap_or(0);
        }
    }
    runs
}

pub(crate) fn latest_smoke_frame(
    mut bytes: &[u8],
    previous_sequence: Option<u16>,
) -> Result<Option<SmokeVoxelFrame>, &'static str> {
    let mut latest = None;
    let mut tiles = [None; 512];
    let mut seeds = Vec::new();
    while !bytes.is_empty() {
        let sequence = word(&mut bytes)?;
        let length = word(&mut bytes)?;
        let mut payload = take(&mut bytes, usize::from(length))?;
        let header = take(&mut payload, 2)?;
        match header[1] {
            0 if payload == [0] => continue,
            2 if latest.is_some() => {}
            3 => {
                tiles.fill(None);
                seeds.clear();
                let count = take(&mut payload, 1)?[0];
                for seed in take(&mut payload, usize::from(count) * 8)?
                    .as_chunks::<8>()
                    .0
                {
                    let pos = [seed[0], seed[1], seed[2]];
                    if pos.iter().any(|&v| v >= 32) {
                        return Err("smoke seed outside grid");
                    }
                    if seed[3] > 0 {
                        seeds.push(pos);
                    }
                }
            }
            _ => return Err("unsupported smoke frame or missing keyframe"),
        }
        let count = word(&mut payload)?;
        for _ in 0..count {
            let tile = usize::from(word(&mut payload)?);
            let mask = take(&mut payload, 8)?.try_into().unwrap();
            *tiles.get_mut(tile).ok_or("smoke tile outside grid")? = Some(u64::from_le_bytes(mask));
        }
        if payload != [0] {
            return Err("unexpected trailing smoke bytes");
        }
        if count != 0 || header[1] == 3 {
            latest = Some(sequence);
        }
    }
    Ok(latest
        .filter(|&sequence| Some(sequence) != previous_sequence)
        .map(|sequence| SmokeVoxelFrame {
            sequence,
            occupied: seed_fill(&seeds, &tiles),
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_morton_tiles_and_skips_heartbeat() {
        let key = [
            0, 0, 24, 0, 0, 3, 1, 4, 0, 0, 5, 0, 0, 0, 0, 1, 0, 1, 0, 254, 255, 255, 255, 255, 255,
            255, 255, 0,
        ];
        let heartbeat = [1, 0, 3, 0, 0, 0, 0];
        let delta = [
            2, 0, 15, 0, 5, 2, 1, 0, 1, 0, 252, 255, 255, 255, 255, 255, 255, 255, 0,
        ];
        let first = latest_smoke_frame(&key, None).unwrap().unwrap();
        assert_eq!(first.occupied, [(4, 1, 255)]);
        assert!(
            latest_smoke_frame(&[&key[..], &heartbeat].concat(), Some(first.sequence))
                .unwrap()
                .is_none()
        );
        let last = latest_smoke_frame(
            &[&key[..], &heartbeat, &delta].concat(),
            Some(first.sequence),
        )
        .unwrap()
        .unwrap();
        assert_eq!(last.occupied, [(4, 2, 255)]);
        assert_eq!(last.sequence, 2);
        assert!(latest_smoke_frame(&delta, None).is_err());
        assert!(latest_smoke_frame(&key[..key.len() - 1], None).is_err());
    }

    #[test]
    fn seeds_fill_six_dense_steps_and_one_light_step_through_known_clear_cells() {
        let mut tiles = [None; 512];
        // Clear local x=0..3 at y=z=0. Their Morton bits are 0, 1, 8, 9.
        let corridor = !0x303_u64;
        tiles[0] = Some(corridor);
        assert_eq!(seed_fill(&[[0, 0, 0]], &tiles), [(0, 4, 255)]);

        tiles[1] = Some(corridor);
        tiles[8] = Some(corridor);
        assert_eq!(seed_fill(&[[0, 0, 0]], &tiles), [(0, 7, 255), (7, 1, 32)]);
        assert_eq!(
            seed_fill(&[[11, 0, 0], [0, 0, 0], [0, 0, 0]], &tiles),
            [(0, 12, 255)]
        );

        tiles[1] = Some(corridor | (1 << 9));
        assert_eq!(seed_fill(&[[0, 0, 0]], &tiles), [(0, 7, 255)]);
        tiles[0] = Some(corridor | (1 << 8));
        assert_eq!(seed_fill(&[[0, 0, 0]], &tiles), [(0, 2, 255)]);
        assert_eq!(
            seed_fill(&[[2, 0, 0], [12, 0, 0]], &tiles),
            Vec::<ReplaySmokeRun>::new()
        );
    }

    #[test]
    fn frontier_stays_in_rows_and_planes_but_runs_merge_in_linear_order() {
        let mut tiles = [None; 512];
        for cell in [
            [31, 0, 0],
            [0, 1, 0],
            [31, 1, 0],
            [31, 1, 1],
            [4, 31, 0],
            [4, 0, 1],
            [4, 31, 1],
        ] {
            let mut morton = 0;
            for (axis, coordinate) in cell.into_iter().enumerate() {
                for bit in 0..5 {
                    morton |= ((coordinate >> bit) & 1) << (3 * bit + axis);
                }
            }
            *tiles[morton >> 6].get_or_insert(u64::MAX) &= !(1_u64 << (morton & 63));
        }

        assert_eq!(
            seed_fill(&[[31, 0, 0]], &tiles),
            [(31, 1, 255), (63, 1, 255), (1087, 1, 255)]
        );
        assert_eq!(
            seed_fill(&[[4, 31, 0]], &tiles),
            [(996, 1, 255), (2020, 1, 255)]
        );
        assert_eq!(
            seed_fill(&[[31, 0, 0], [0, 1, 0]], &tiles),
            [(31, 2, 255), (63, 1, 255), (1087, 1, 255)]
        );
    }

    /// Independent source2-demo 0.5.10 capture of the Cologne Mirage final at tick
    /// 2456: journal SHA-256 029499ff6bcb022caa8534e72de199f9300728a06a34452926318e4f17c07dce.
    #[test]
    #[ignore = "requires VIBE_CS_REAL_DEMO_DIR"]
    fn mirage_smoke_journal_matches_entity_capture() {
        use ahash::AHashMap;
        use demoparser::first_pass::{
            parser_settings::ParserInputs, prop_controller::SMOKE_VOXEL_JOURNAL,
        };
        use demoparser::parse_demo::{Parser, ParserResourceOptions, ParsingMode};
        use demoparser::second_pass::{
            parser_settings::create_huffman_lookup_table, variants::VarVec,
        };
        use sha2::{Digest, Sha256};

        let directory =
            std::path::PathBuf::from(std::env::var_os("VIBE_CS_REAL_DEMO_DIR").unwrap());
        let demo = std::fs::read(directory.join("furia-vs-falcons-m1-mirage.dem")).unwrap();
        let huffman = create_huffman_lookup_table();
        let inputs = ParserInputs {
            real_name_to_og_name: AHashMap::default(),
            wanted_player_props: vec![],
            wanted_players: vec![],
            wanted_ticks: vec![2456],
            wanted_other_props: vec![],
            wanted_prop_states: AHashMap::default(),
            wanted_events: vec![],
            parse_ents: true,
            parse_projectiles: true,
            parse_grenades: true,
            only_header: true,
            only_convars: false,
            huffman_lookup_table: &huffman,
            order_by_steamid: false,
            list_props: false,
            fallback_bytes: None,
        };
        let mut parser = Parser::with_resource_options(
            inputs,
            ParsingMode::Normal,
            ParserResourceOptions::default(),
        )
        .unwrap();
        let output = parser.parse_demo(&demo).unwrap();
        let Some(VarVec::U32Vec(journals)) = output.df[&SMOKE_VOXEL_JOURNAL].data.as_ref() else {
            panic!("no recorded smoke journals")
        };
        let journal = journals.iter().find(|bytes| bytes.len() == 1806).unwrap();
        let bytes: Vec<_> = journal.iter().map(|&b| u8::try_from(b).unwrap()).collect();
        assert_eq!(
            hex::encode(Sha256::digest(&bytes)),
            "029499ff6bcb022caa8534e72de199f9300728a06a34452926318e4f17c07dce"
        );
        let verify = |frame: SmokeVoxelFrame, sequence, expected: [(u8, usize, &str); 2]| {
            assert_eq!(frame.sequence, sequence);
            let mut total = 0;
            for (density, count, hash) in expected {
                let cells: Vec<_> = frame
                    .occupied
                    .iter()
                    .filter(|run| run.2 == density)
                    .flat_map(|&(start, len, _)| start..start + len)
                    .collect();
                assert_eq!(cells.len(), count);
                total += count;
                let encoded: Vec<_> = cells.into_iter().flat_map(u16::to_le_bytes).collect();
                assert_eq!(hex::encode(Sha256::digest(encoded)), hash);
            }
            assert_eq!(
                frame
                    .occupied
                    .iter()
                    .map(|run| usize::from(run.1))
                    .sum::<usize>(),
                total
            );
        };
        let keyframe_end = 4 + usize::from(u16::from_le_bytes([bytes[2], bytes[3]]));
        let first = latest_smoke_frame(&bytes[..keyframe_end], None)
            .unwrap()
            .unwrap();
        verify(
            first,
            0,
            [
                (
                    CORE_DENSITY,
                    929,
                    "ff156a736b8d342565178bc69b9271622cfdfa5870438fbb0caed29bb874c6ef",
                ),
                (
                    FRINGE_DENSITY,
                    52,
                    "c633aac1a9de6f92cac1bb44cae99f197cb1e28b91f7f026c8cf0cee3720f486",
                ),
            ],
        );
        let latest = latest_smoke_frame(&bytes, Some(0)).unwrap().unwrap();
        verify(
            latest,
            65,
            [
                (
                    CORE_DENSITY,
                    1168,
                    "af23ded16567b7d16ca1ae0812aad6697a9cb32ffe0ab519fb470a60a45234da",
                ),
                (
                    FRINGE_DENSITY,
                    251,
                    "4a9e01481b5a5df30019120c9404cf561409d6e55af439ffc862cde9b886da23",
                ),
            ],
        );
    }

    #[test]
    fn a_zero_density_seed_preserves_known_empty_geometry() {
        let key = [
            0, 0, 24, 0, 0, 3, 1, 4, 0, 0, 0, 0, 0, 0, 0, 1, 0, 1, 0, 254, 255, 255, 255, 255, 255,
            255, 255, 0,
        ];
        let frame = latest_smoke_frame(&key, None).unwrap().unwrap();
        assert_eq!(frame.sequence, 0);
        assert_eq!(frame.occupied, Vec::<ReplaySmokeRun>::new());
    }
}
