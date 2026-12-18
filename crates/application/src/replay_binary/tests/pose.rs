use vibe_cs_domain::{REPLAY_MAX_POSE_SAMPLES, ReplayAim, ReplayPose, ReplayPoseSample};

use super::*;

fn sample(clip: &str, phase: u16, weight: u16) -> ReplayPoseSample {
    ReplayPoseSample {
        clip: clip.to_owned(),
        phase,
        weight,
    }
}

fn pose(samples: &[(&str, u16, u16)]) -> ReplayPose {
    ReplayPose {
        samples: samples
            .iter()
            .map(|&(clip, phase, weight)| sample(clip, phase, weight))
            .collect(),
        velocity: None,
        aim: None,
        fire: None,
    }
}

fn count(haystack: &[u8], needle: &[u8]) -> usize {
    haystack
        .windows(needle.len())
        .filter(|bytes| *bytes == needle)
        .count()
}

#[test]
fn writes_recorded_pose_samples_after_motion_through_the_string_palette() {
    let absent = inflate(&encode_binary_replay(&fixture()).unwrap());
    let mut replay = fixture();
    replay.frames[1].players[0].pose = Some(pose(&[
        ("planted_start_e_rifle", 0x4000, 0xffff),
        ("ak47", 0xffff, 1),
    ]));
    replay.frames[2].players[0].pose = Some(pose(&[("planted_start_e_rifle", 0, 0x8000)]));
    let present = inflate(&encode_binary_replay(&replay).unwrap());
    let clip = b"planted_start_e_rifle";
    assert_eq!(
        count(&present, clip),
        1,
        "clip names are interned once in the shared string table"
    );
    assert_eq!(
        present.len(),
        absent.len() + 2 + clip.len() + 2 * 6 + 6,
        "one table string plus three six-byte samples after the existing header bytes"
    );
    let first = present
        .windows(4)
        .position(|bytes| bytes == [0x00, 0x40, 0xff, 0xff])
        .unwrap();
    assert_eq!(
        present[first - 3],
        2,
        "a samples-only header is the bare sample count"
    );
    let clip_index = u16::from_le_bytes([present[first - 2], present[first - 1]]);
    let ak47 = u16::from_le_bytes([present[first + 4], present[first + 5]]);
    assert_ne!(clip_index, ak47);
    assert_eq!(&present[first + 6..first + 10], &[0xff, 0xff, 0x01, 0x00]);
}

#[test]
fn writes_velocity_aim_and_fire_after_the_samples() {
    let absent = inflate(&encode_binary_replay(&fixture()).unwrap());
    let mut replay = fixture();
    replay.frames[1].players[0].pose = Some(ReplayPose {
        velocity: Some([250.0, -2048.0, 2047.9375]),
        aim: Some(ReplayAim {
            yaw: 0x8100,
            pitch: 0x8000,
            weapon_drop: 197,
        }),
        fire: Some(sample("shoot_rifle", 0x2000, 0xffff)),
        ..pose(&[("planted_start_e_rifle", 0x4000, 0xffff)])
    });
    let present = inflate(&encode_binary_replay(&replay).unwrap());
    let (clip, shot) = (&b"planted_start_e_rifle"[..], &b"shoot_rifle"[..]);
    assert_eq!((count(&present, clip), count(&present, shot)), (1, 1));
    assert_eq!(
        present.len(),
        absent.len() + 2 + clip.len() + 2 + shot.len() + 6 + 6 + 5 + 6,
        "two table strings, one sample, velocity, aim and a shooting sample"
    );
    let first = present
        .windows(4)
        .position(|bytes| bytes == [0x00, 0x40, 0xff, 0xff])
        .unwrap();
    assert_eq!(present[first - 3], 1 | 0x20 | 0x40 | 0x80);
    let tail = &present[first + 4..first + 4 + 17];
    let mut expected = Vec::new();
    for axis in [4000i16, i16::MIN, i16::MAX] {
        expected.extend_from_slice(&axis.to_le_bytes());
    }
    expected.extend_from_slice(&0x8100u16.to_le_bytes());
    expected.extend_from_slice(&0x8000u16.to_le_bytes());
    expected.push(197);
    let clip_index = u16::from_le_bytes([present[first - 2], present[first - 1]]);
    let shot_index = u16::from_le_bytes([tail[11], tail[12]]);
    assert_ne!(clip_index, shot_index);
    expected.extend_from_slice(&shot_index.to_le_bytes());
    expected.extend_from_slice(&[0x00, 0x20, 0xff, 0xff]);
    assert_eq!(tail, &expected[..]);

    let mut aim_only = fixture();
    aim_only.frames[1].players[0].pose = Some(ReplayPose {
        aim: Some(ReplayAim {
            yaw: 2,
            pitch: 7,
            weapon_drop: 170,
        }),
        ..pose(&[("planted_start_e_rifle", 0x4000, 0xffff)])
    });
    let present = inflate(&encode_binary_replay(&aim_only).unwrap());
    let first = present
        .windows(4)
        .position(|bytes| bytes == [0x00, 0x40, 0xff, 0xff])
        .unwrap();
    assert_eq!(present[first - 3], 1 | 0x40);
    assert_eq!(&present[first + 4..first + 9], &[2, 0, 7, 0, 170]);
    assert_eq!(present.len(), absent.len() + 2 + clip.len() + 6 + 5);
}

#[test]
fn rejects_unbounded_or_malformed_poses() {
    let long = "a".repeat(97);
    let too_many = vec![("idle", 0, 1); REPLAY_MAX_POSE_SAMPLES + 1];
    let idle = || pose(&[("idle", 0, 1)]);
    let cases = [
        pose(&[]),
        ReplayPose {
            velocity: Some([0.0; 3]),
            aim: Some(ReplayAim {
                yaw: 0,
                pitch: 0,
                weapon_drop: 0,
            }),
            fire: Some(sample("shoot_rifle", 0, 1)),
            ..pose(&[])
        },
        pose(&too_many),
        pose(&[("idle", 0, 0)]),
        pose(&[("models/idle", 0, 1)]),
        pose(&[("", 0, 1)]),
        pose(&[(long.as_str(), 0, 1)]),
        ReplayPose {
            velocity: Some([f32::NAN, 0.0, 0.0]),
            ..idle()
        },
        ReplayPose {
            velocity: Some([0.0, f32::INFINITY, 0.0]),
            ..idle()
        },
        ReplayPose {
            velocity: Some([0.0, 0.0, 2048.0]),
            ..idle()
        },
        ReplayPose {
            velocity: Some([-2048.0625, 0.0, 0.0]),
            ..idle()
        },
        ReplayPose {
            fire: Some(sample("idle", 0, 1)),
            ..idle()
        },
        ReplayPose {
            fire: Some(sample("shoot_rifle", 0, 0)),
            ..idle()
        },
        ReplayPose {
            fire: Some(sample("shoot_/rifle", 0, 1)),
            ..idle()
        },
    ];
    for case in cases {
        let mut replay = fixture();
        replay.frames[1].players[1].pose = Some(case.clone());
        assert!(encode_binary_replay(&replay).is_err(), "{case:?}");
    }
    let mut replay = fixture();
    let limit = "a".repeat(96);
    let shot = format!("shoot_{}", "b".repeat(90));
    let full = vec![(limit.as_str(), u16::MAX, u16::MAX); REPLAY_MAX_POSE_SAMPLES];
    replay.frames[1].players[1].pose = Some(ReplayPose {
        velocity: Some([-2048.0, 2047.9375, 0.0]),
        aim: Some(ReplayAim {
            yaw: u16::MAX,
            pitch: u16::MAX,
            weapon_drop: u8::MAX,
        }),
        fire: Some(sample(&shot, u16::MAX, u16::MAX)),
        ..pose(&full)
    });
    assert!(encode_binary_replay(&replay).is_ok());
}
