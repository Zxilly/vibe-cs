//! Decode the blocked cells and seeds in CS2 smoke journals. The seeded
//! reconstruction uses the obstacle masks documented by `PureSkill` CSDS telemetry:
//! <https://docs.pureskill.gg/datascience/adx/cs2/csds/spec/#smoke_voxel---telemetry>

const EDGE: usize = 32;
const PLANE: usize = EDGE * EDGE;
// Six face steps fit the mature cloud in the Mirage native-camera comparison.
const FILL_STEPS: usize = 6;

#[derive(Debug)]
pub(crate) struct SmokeVoxelFrame {
    pub sequence: u16,
    pub occupied: Vec<[u8; 3]>,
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

fn linear([x, y, z]: [u8; 3]) -> usize {
    usize::from(x) + usize::from(y) * EDGE + usize::from(z) * PLANE
}

fn seed_fill(seeds: &[[u8; 3]], tiles: &[Option<u64>; 512]) -> Vec<[u8; 3]> {
    #[allow(
        clippy::large_stack_arrays,
        reason = "fixed 32 KiB grid avoids allocating scratch for every decoded smoke update"
    )]
    let mut open = [false; EDGE * PLANE];
    let within_tile: [usize; 64] = std::array::from_fn(|bit| linear(position(bit)));
    for (tile, mask) in tiles.iter().enumerate() {
        let Some(mask) = mask else { continue };
        let base = linear(position(tile << 6));
        let mut clear = !mask;
        while clear != 0 {
            open[base + within_tile[clear.trailing_zeros() as usize]] = true;
            clear &= clear - 1;
        }
    }

    // Only the observed unblocked cells can be visited. Mark on insertion so
    // each cell is reached once, at its shortest distance from any dense seed.
    let mut occupied = Vec::new();
    for seed in seeds {
        let cell = linear(*seed);
        if std::mem::take(&mut open[cell]) {
            occupied.push(cell);
        }
    }
    let mut frontier = 0;
    for _ in 0..FILL_STEPS {
        let end = occupied.len();
        for index in frontier..end {
            let cell = occupied[index];
            let (x, y, z) = (cell % EDGE, (cell / EDGE) % EDGE, cell / PLANE);
            let neighbors = [
                (x > 0).then(|| cell - 1),
                (x + 1 < EDGE).then(|| cell + 1),
                (y > 0).then(|| cell - EDGE),
                (y + 1 < EDGE).then(|| cell + EDGE),
                (z > 0).then(|| cell - PLANE),
                (z + 1 < EDGE).then(|| cell + PLANE),
            ];
            for neighbor in neighbors.into_iter().flatten() {
                if std::mem::take(&mut open[neighbor]) {
                    occupied.push(neighbor);
                }
            }
        }
        frontier = end;
    }
    occupied
        .into_iter()
        .map(|cell| {
            std::array::from_fn(|axis| {
                u8::try_from((cell >> (5 * axis)) & (EDGE - 1)).expect("voxel index is in the grid")
            })
        })
        .collect()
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
        assert_eq!(first.occupied, [[4, 0, 0]]);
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
        assert_eq!(last.occupied, [[4, 0, 0], [5, 0, 0]]);
        assert_eq!(last.sequence, 2);
        assert!(latest_smoke_frame(&delta, None).is_err());
        assert!(latest_smoke_frame(&key[..key.len() - 1], None).is_err());
    }

    #[test]
    fn seeds_fill_six_face_steps_through_known_clear_cells() {
        let mut tiles = [None; 512];
        // Clear local x=0..3 at y=z=0. Their Morton bits are 0, 1, 8, 9.
        let corridor = !0x303_u64;
        tiles[0] = Some(corridor);
        assert_eq!(seed_fill(&[[0, 0, 0]], &tiles).len(), 4);
        tiles[1] = Some(corridor);
        tiles[8] = Some(corridor);
        assert_eq!(
            seed_fill(&[[0, 0, 0]], &tiles),
            [
                [0, 0, 0],
                [1, 0, 0],
                [2, 0, 0],
                [3, 0, 0],
                [4, 0, 0],
                [5, 0, 0],
                [6, 0, 0],
            ]
        );
        tiles[0] = Some(corridor | (1 << 8));
        assert_eq!(seed_fill(&[[0, 0, 0]], &tiles), [[0, 0, 0], [1, 0, 0]]);
        assert_eq!(
            seed_fill(&[[2, 0, 0], [12, 0, 0]], &tiles),
            Vec::<[u8; 3]>::new()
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
        let verify = |frame: SmokeVoxelFrame, sequence, count, expected| {
            assert_eq!((frame.sequence, frame.occupied.len()), (sequence, count));
            let mut cells: Vec<_> = frame
                .occupied
                .into_iter()
                .map(|cell| u16::try_from(linear(cell)).unwrap())
                .collect();
            cells.sort_unstable();
            let encoded: Vec<_> = cells.into_iter().flat_map(u16::to_le_bytes).collect();
            assert_eq!(hex::encode(Sha256::digest(encoded)), expected);
        };
        let keyframe_end = 4 + usize::from(u16::from_le_bytes([bytes[2], bytes[3]]));
        let first = latest_smoke_frame(&bytes[..keyframe_end], None)
            .unwrap()
            .unwrap();
        verify(
            first,
            0,
            929,
            "ff156a736b8d342565178bc69b9271622cfdfa5870438fbb0caed29bb874c6ef",
        );
        let latest = latest_smoke_frame(&bytes, Some(0)).unwrap().unwrap();
        verify(
            latest,
            65,
            1168,
            "af23ded16567b7d16ca1ae0812aad6697a9cb32ffe0ab519fb470a60a45234da",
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
        assert_eq!(frame.occupied, Vec::<[u8; 3]>::new());
    }
}
