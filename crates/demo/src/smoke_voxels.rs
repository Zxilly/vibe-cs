//! Decode CS2 smoke journals. Wire-format reference:
//! <https://github.com/DrEAmSs59/CS2-insight-agent/blob/main/backend/app/features/demo_analysis/smoke_voxel_decode.py>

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

fn filled(seeds: &[[u8; 3]], tiles: &[u64; 512]) -> Vec<[u8; 3]> {
    // Each word stores a column along X. Flood the empty exterior from a
    // padded, open border. The complement contains the shell and its interior.
    const INNER: u64 = 0x0001_ffff_fffe;
    const COLUMN: usize = 34;
    let mut available = [[INNER; COLUMN]; COLUMN];
    let mut mark = |[x, y, z]: [u8; 3]| {
        available[usize::from(z) + 1][usize::from(y) + 1] &= !(1 << (x + 1));
    };
    for seed in seeds {
        mark(*seed);
    }
    for (tile, &mask) in tiles.iter().enumerate() {
        let mut bits = mask;
        while bits != 0 {
            mark(position((tile << 6) | bits.trailing_zeros() as usize));
            bits &= bits - 1;
        }
    }
    let mut outside = [[0u64; COLUMN]; COLUMN];
    let mut pending = Vec::new();
    for z in 1..=32 {
        for y in 1..=32 {
            let border = if y == 1 || y == 32 || z == 1 || z == 32 {
                INNER
            } else {
                (1 << 32) | 2
            };
            let initial = available[z][y] & border;
            if initial != 0 {
                outside[z][y] = initial;
                pending.push((z, y));
            }
        }
    }
    while let Some((z, y)) = pending.pop() {
        let mut reachable = outside[z][y];
        loop {
            let expanded = (reachable | reachable << 1 | reachable >> 1) & available[z][y];
            if reachable == expanded {
                break;
            }
            reachable = expanded;
        }
        outside[z][y] = reachable;
        for (nz, ny) in [(z - 1, y), (z + 1, y), (z, y - 1), (z, y + 1)] {
            if !(1..=32).contains(&nz) || !(1..=32).contains(&ny) {
                continue;
            }
            let added = reachable & available[nz][ny] & !outside[nz][ny];
            if added != 0 {
                outside[nz][ny] |= added;
                pending.push((nz, ny));
            }
        }
    }
    let mut output = Vec::new();
    for (z, plane) in (0..32).zip(&outside[1..33]) {
        for (y, &column) in (0..32).zip(&plane[1..33]) {
            let mut bits = (INNER & !column) >> 1;
            while bits != 0 {
                let x = u8::try_from(bits.trailing_zeros())
                    .expect("occupied voxel lies within the grid");
                output.push([x, y, z]);
                bits &= bits - 1;
            }
        }
    }
    output
}

pub(crate) fn latest_smoke_frame(
    mut bytes: &[u8],
    previous_sequence: Option<u16>,
) -> Result<Option<SmokeVoxelFrame>, &'static str> {
    let mut latest = None;
    let mut tiles = [0; 512];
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
                tiles.fill(0);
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
            *tiles.get_mut(tile).ok_or("smoke tile outside grid")? = u64::from_le_bytes(mask);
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
            occupied: filled(&seeds, &tiles),
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_morton_tiles_and_skips_heartbeat() {
        let key = [
            0, 0, 16, 0, 1, 3, 0, 1, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 128, 0,
        ];
        let heartbeat = [1, 0, 3, 0, 0, 0, 0];
        let delta = [2, 0, 15, 0, 5, 2, 1, 0, 1, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0];
        let first = latest_smoke_frame(&key, None).unwrap().unwrap();
        assert_eq!(first.occupied, [[7, 3, 3]]);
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
        assert_eq!(last.occupied, [[4, 1, 0]]);
        assert_eq!(last.sequence, 2);
        assert!(latest_smoke_frame(&delta, None).is_err());
        assert!(latest_smoke_frame(&key[..key.len() - 1], None).is_err());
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
        let keyframe_end = 4 + usize::from(u16::from_le_bytes([bytes[2], bytes[3]]));
        let first = latest_smoke_frame(&bytes[..keyframe_end], None)
            .unwrap()
            .unwrap();
        assert_eq!((first.sequence, first.occupied.len()), (0, 616));
        let latest = latest_smoke_frame(&bytes, Some(first.sequence))
            .unwrap()
            .unwrap();
        assert_eq!((latest.sequence, latest.occupied.len()), (65, 1191));
    }

    #[test]
    fn closes_only_enclosed_volume() {
        let mut shell = vec![
            [15, 16, 16],
            [17, 16, 16],
            [16, 15, 16],
            [16, 17, 16],
            [16, 16, 15],
            [16, 16, 17],
        ];
        assert_eq!(filled(&shell, &[0; 512]).len(), 7);
        shell.pop();
        assert_eq!(filled(&shell, &[0; 512]).len(), 5);
    }
}
