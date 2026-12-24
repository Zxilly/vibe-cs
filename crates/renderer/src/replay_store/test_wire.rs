use std::io::Write;

use flate2::{Compression, Crc, write::ZlibEncoder};
use serde_json::{Value, json};

pub(super) fn envelope(payload: &[u8]) -> Vec<u8> {
    let mut crc = Crc::new();
    crc.update(payload);
    let mut header = b"ARPL\x12\0\x01\0".to_vec();
    header.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    header.extend_from_slice(&crc.sum().to_le_bytes());
    let mut encoder = ZlibEncoder::new(header, Compression::fast());
    encoder.write_all(payload).unwrap();
    encoder.finish().unwrap()
}

#[derive(Default)]
struct Fixture(Vec<u8>);

impl Fixture {
    fn u8(&mut self, value: u8) {
        self.0.push(value);
    }
    fn u16(&mut self, value: u16) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }
    fn i16(&mut self, value: i16) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }
    fn u32(&mut self, value: u32) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }
    fn f32(&mut self, value: f32) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }
    fn vector(&mut self, value: [f32; 3]) {
        for axis in value {
            self.f32(axis);
        }
    }

    fn text(&mut self, text: &str) {
        self.u16(text.len() as u16);
        self.0.extend_from_slice(text.as_bytes());
    }

    fn json(&mut self, json: &Value) {
        let text = json.to_string();
        self.u32(text.len() as u32);
        self.0.extend_from_slice(text.as_bytes());
    }

    fn delta(&mut self, deltas: [i32; 3]) {
        for value in deltas {
            let mut zigzag = ((value << 1) ^ (value >> 31)) as u32;
            while zigzag >= 128 {
                self.u8((zigzag as u8) | 128);
                zigzag >>= 7;
            }
            self.u8(zigzag as u8);
        }
    }

    fn metadata(&mut self, count: u32, start: u32, end: u32) {
        self.json(
            &json!({"state": "generated", "key": "synthetic", "bytes": 0,
            "generated_at": null, "repaired": false, "reason": null}),
        );
        self.json(
            &json!({"mode": "entity_snapshots", "tick_rate": 64, "frame_count": count,
            "positioned_event_count": 2, "start_tick": start, "end_tick": end}),
        );
    }

    fn look_palette(&mut self) {
        self.u16(2);
        self.u8(2);
        self.u16(5036);
        self.u16(7);
        self.u8(1);
        self.u32(302);
        self.u32(12);
        self.f32(0.25);
        self.json(&json!({
            "weapons": [
                {"item": 7, "active": true, "attributes": [
                    [80, 3], [113, 123], [299, 29], [300, 1.0_f32.to_bits()],
                    [301, 2.0_f32.to_bits()], [302, 3.0_f32.to_bits()]
                ], "name": "Tagged"},
                {"item": 55, "active": false, "attributes": [], "name": null}
            ],
            "glove": {"item": 5030, "active": false, "attributes": [[6, 10006.0_f32.to_bits()]], "name": null},
            "mesh_group_mask": "ffffffffffffffff"
        }));
        self.u8(1);
        self.u16(u16::MAX);
        self.u16(4);
        self.u8(0);
        self.json(&Value::Null);
    }

    fn player(&mut self, frame: usize, actor: u8, delta: [i32; 3]) {
        let alive = actor == 0 || !(2..6).contains(&frame);
        self.u8(actor);
        self.delta(delta);
        let yaw = if frame < 2 { 170 } else { -170 };
        self.i16(yaw * 128);
        self.i16(if frame < 2 { 0 } else { 16 * 128 });
        self.u8(if alive { 100 } else { 0 });
        self.u8(50);
        self.u8(u8::from(alive));
        self.u16(if actor == 0 { 4 } else { 5 });
        self.u16(if actor == 0 { 512 } else { u16::MAX });
        self.u16(u16::from(actor));
        self.u8(if frame < 2 { 0 } else { 255 });
        if actor == 0 {
            self.motion(frame);
        } else {
            self.u8(0);
        }
        if actor == 0 && frame == 1 {
            // Two locomotion samples, velocity, AimCS, two upper-body actions and a shot.
            self.u8(2 | 0x20 | 0x40 | 0x80);
            for (clip, phase, weight) in [(POSE_CLIP, 0x4000, u16::MAX), (4, u16::MAX, 1)] {
                self.u16(clip);
                self.u16(phase);
                self.u16(weight);
            }
            for axis in [250 * 16, i16::MIN, i16::MAX] {
                self.i16(axis);
            }
            self.u16(0x8100);
            self.u16(0x8000);
            self.u8(197);
            self.u8(175);
            self.u8(2 | 0x80);
            self.u16(18);
            self.u16(18_900);
            self.u16(135 * 257);
            self.u16(19);
            self.u16(3072);
            self.u16(120 * 257);
            self.u16(SHOOT_CLIP);
            self.u16(0x2000);
            self.u16(u16::MAX);
        } else {
            self.u8(0);
        }
        self.u8(0); // Spectator samples
    }

    fn motion(&mut self, frame: usize) {
        self.u8(16 | 64 | if frame < 2 { 1 } else { 2 });
        self.u16(0xdf9e | if frame == 2 { 0x2000 } else { 0 });
        self.u8(90); // FOV
        self.u8(128); // Throw strength
        self.u16(27); // Ammo
        self.0.extend_from_slice(&[7, 65, 0]); // Active weapon handle
        self.i16(if frame < 2 { 0 } else { 8 * 128 });
        self.i16(if frame < 2 { 0 } else { 16 * 128 });
        if frame == 2 {
            self.f32(2.0);
            self.u8(210);
            self.u32(114);
        }
        self.u16(if frame < 2 { 64 * 256 } else { 48 * 256 });
        self.u8(254); // Left handed, FOV, view punch, pawn, offsets, draw age, stride
        self.u16(68 * 256);
        for angle in [4, -8, 12] {
            self.i16(if frame < 2 { 0 } else { angle * 128 });
        }
        self.0.extend_from_slice(&[9, 129, 0]);
        for component in [320, -128, -448] {
            self.i16(component);
        }
        self.u16(5 + frame as u16 * 8);
        self.u16([61440, 4096, 12288][frame.min(2)]);
    }

    fn smoke(&mut self, frame: usize) {
        self.u16(6);
        self.u16(7);
        self.u16(0);
        self.u8(15);
        self.0.extend_from_slice(&[64, 128, 255]);
        self.delta(if frame == 0 { [0, 160, 16] } else { [0; 3] });
        self.f32(f32::NAN);
        self.u32(100);
        self.u32(148);
        self.u8(0);
        if frame == 0 {
            self.u16(2);
            self.u32(10); // two five-byte spans after reconstruction
            for (tick, server_tick, delta) in [(100, 700, 100), (110, 710, 120)] {
                self.u32(tick);
                self.u32(server_tick);
                self.u16(1);
                self.u16(1);
                self.0.extend_from_slice(&[delta, 0x81, 0]);
            }
        } else if frame < 5 {
            self.u16(0xfffe);
        } else {
            self.u16(u16::MAX);
        }
    }

    fn fire_cells(&mut self, frame: usize) {
        self.u16(8);
        self.u16(9);
        self.u16(2);
        self.u8(5);
        self.delta(if frame == 0 { [320, -160, 48] } else { [0; 3] });
        self.f32(f32::NAN);
        self.u32(100);
        self.u32(124);
        self.u8(if frame == 0 { 1 } else { 2 });
        self.delta([16, 0, 0]);
        if frame > 0 {
            self.delta([-32, 256, 0]);
        }
        self.u16(u16::MAX);
    }

    fn grenade(&mut self, frame: usize) {
        self.u16(10);
        self.u16(11);
        self.u16(0);
        let angles = match frame {
            0 => Some([-75 * 128 - 64, -148 * 128 - 32, 167 * 128 + 112]),
            1 => Some([0, 179 * 128, 0]),
            2 => Some([0, -179 * 128, 0]),
            _ => None,
        };
        self.u8(if angles.is_some() { 17 } else { 1 });
        self.delta(if frame == 0 { [48, 48, 0] } else { [64, 0, 0] });
        if let Some(angles) = angles {
            for angle in angles {
                self.i16(angle);
            }
        }
        self.f32(16.0);
        self.u32(100);
        self.u32(124);
        self.u8(0);
        self.u16(u16::MAX);
    }

    fn frames(&mut self) {
        self.u32(7);
        for (frame, delta) in [0, 128, 256, 384, 512, 640, 128].into_iter().enumerate() {
            let tick = 100 + frame as u32 * 8;
            self.u32(tick);
            self.u8(2);
            self.player(frame, 0, [delta, if frame == 0 { -64 } else { 0 }, 0]);
            self.player(frame, 1, [16, 0, 0]);
            self.u16(if frame < 4 { 3 } else { 1 });
            self.smoke(frame);
            if frame < 4 {
                self.fire_cells(frame);
                self.grenade(frame);
            }
            self.u8(u8::from(frame < 5));
            if frame < 5 {
                self.delta([16, 0, 0]);
                self.u16(match frame {
                    0 | 1 => 12,
                    2 | 3 => 13,
                    _ => 14,
                });
                self.u16(if frame < 2 { 0 } else { u16::MAX });
            }
        }
    }

    fn events(&mut self) {
        self.u32(3);
        for tick in [100, 108, 112] {
            self.u32(tick);
            self.u8(0);
            self.u16(7);
            self.u8(if tick == 112 { 7 } else { 3 });
            self.0.extend_from_slice(&[7, 65, 0]);
            if tick == 112 {
                self.vector([24.0, -4.0, 48.0]);
                self.f32(-12.5);
                self.f32(135.0);
            }
        }
        self.u32(1);
        self.u32(110);
        self.u32(123);
        self.vector([7.0, 8.0, 9.0]);
        self.u32(3);
        for (tick, x) in [(108, 8.0), (112, 24.0), (116, 40.0)] {
            self.u32(tick);
            self.vector([x, -4.0, if tick == 108 { 64.0 } else { 48.0 }]);
            self.vector([x + 100.0, -4.0, 50.0]);
        }
        self.u32(1);
        self.u32(113);
        self.u8(1);
        self.u8(0);
        self.u8(1);
        self.u16(75);
        self.u16(10);
        self.u32(1);
        self.u32(113);
        self.u8(1);
        self.u8(0);
        self.u16(7);
        self.u8(1);
        self.u8(0);
        self.u8(9 | 16);
        self.u16(0x3ff);
        for vec in [
            [10.0, 11.0, 12.0],
            [8.0, -4.0, 64.0],
            [12.0, 13.0, 14.0],
            [40.0, 5.0, -1.0],
            [1.0, 0.0, 0.0],
            [10.0, 11.0, 56.0],
        ] {
            self.vector(vec);
        }
        self.i16(7);
        self.f32(91.0);
        self.i16(3);
        self.i16(4);
        self.u8(2);
        for (item, entity, end) in [(4, 6_635_896, 126), (31, 4_899_169, 0)] {
            self.u16(item);
            self.u32(entity);
            self.u32(end);
            self.u16(2);
            for (tick, z, yaw) in [(113, 54.0, 170.0), (117, 50.0, -170.0)] {
                self.u32(tick);
                self.vector([10.0, 12.0, z]);
                self.vector([0.0, yaw, 0.0]);
            }
        }
        self.u32(1);
        self.u32(114);
        self.u8(0);
        self.u8(9);
        self.u8(150);
    }

    fn props(&mut self) {
        self.u16(2);
        self.u32(44);
        self.u8(0);
        self.u16(15);
        self.vector([31.0, 41.0, 51.0]);
        self.vector([0.0; 3]);
        self.u32(2);
        self.u32(100);
        self.u8(1);
        self.u32(116);
        self.u8(0);
        self.u32(45);
        self.u8(1);
        self.u16(u16::MAX);
        self.vector([3.0, 4.0, 5.0]);
        self.vector([0.0; 3]);
        self.u32(2);
        self.u32(108);
        self.u8(0);
        self.vector([0.0, 170.0, 0.0]);
        self.u32(116);
        self.u8(1);
        self.vector([0.0, -170.0, 0.0]);
    }
}

/// String index of the recorded pose clip of actor 0 in frame 1.
pub(super) const POSE_CLIP: u16 = 16;
/// String index of the recorded shooting clip of actor 0 in frame 1.
const SHOOT_CLIP: u16 = 17;

pub(super) fn payload() -> Vec<u8> {
    let mut wire = Fixture::default();
    wire.metadata(7, 100, 148);
    let strings = [
        "alpha",
        "Alice",
        "bravo",
        "Bob",
        "ak47",
        "glock",
        "smoke:1",
        "smoke",
        "fire:1",
        "INCENDIARY",
        "projectile:1",
        "flash",
        "carried",
        "planted",
        "exploded",
        "glass",
        "planted_start_e_rifle",
        "shoot_rifle",
        "throw_underhand_grenade",
        "draw_karambit",
    ];
    assert_eq!(strings[usize::from(POSE_CLIP)], "planted_start_e_rifle");
    assert_eq!(strings[usize::from(SHOOT_CLIP)], "shoot_rifle");
    wire.u16(strings.len() as u16);
    for string in strings {
        wire.text(string);
    }
    wire.u16(2);
    wire.u16(0);
    wire.u16(1);
    wire.u8(0);
    wire.u16(2);
    wire.u16(3);
    wire.u8(1);
    wire.look_palette();
    wire.frames();
    wire.events();
    wire.props();
    wire.0
}

pub(super) fn empty() -> Vec<u8> {
    let mut wire = Fixture::default();
    wire.metadata(0, 0, 0);
    wire.0.extend_from_slice(&[0; 36]);
    envelope(&wire.0)
}
