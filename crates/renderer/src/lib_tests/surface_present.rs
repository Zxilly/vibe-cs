//! Windows native child-`HWND` zero-readback swapchain presentation & mailbox regression tests.
#![cfg(windows)]
#![allow(unsafe_code)]

use std::ffi::c_void;

use windows::{
    Win32::{
        Foundation::HWND,
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_EX_NOACTIVATE, WS_POPUP},
    },
    core::PCWSTR,
};

use crate::{
    NativeSceneEngine, NativeViewportHost, RenderQuality,
    win32_surface::{
        ChildSurfaceBounds, create_child_hwnd, destroy_child_hwnd, reposition_child_hwnd,
        update_child_hwnd,
    },
};

struct TestChildHwnd {
    parent: HWND,
    child: isize,
}

impl TestChildHwnd {
    fn new(width: i32, height: i32) -> Self {
        let class_static: [u16; 7] = [
            u16::from(b'S'),
            u16::from(b'T'),
            u16::from(b'A'),
            u16::from(b'T'),
            u16::from(b'I'),
            u16::from(b'C'),
            0,
        ];
        // SAFETY: Creates a hidden top-level Win32 owner window on the current thread so
        // `win32_surface::create_child_hwnd` exercises the exact desktop child-HWND path.
        let parent = unsafe {
            let hmodule = GetModuleHandleW(None).expect("GetModuleHandleW");
            CreateWindowExW(
                WS_EX_NOACTIVATE,
                PCWSTR(class_static.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                width,
                height,
                None,
                None,
                Some(hmodule.into()),
                None,
            )
            .expect("create hidden parent HWND")
        };
        let bounds = ChildSurfaceBounds {
            x: 0,
            y: 0,
            width,
            height,
            visible: true,
        };
        let child = create_child_hwnd(parent.0 as isize, bounds, &[])
            .expect("create child HWND for Vulkan swapchain");
        Self { parent, child }
    }
}

impl Drop for TestChildHwnd {
    fn drop(&mut self) {
        destroy_child_hwnd(self.child);
        unsafe {
            let _ = DestroyWindow(self.parent);
        }
    }
}

/// Exercise the desktop swapchain with the same camera samples as the PNG comparison.
/// Allow several traversals for startup work to settle. Report the seek separately from
/// continuous playback, with no readback, image encoding or per-frame I/O.
#[test]
#[ignore = "requires Mirage alignment replay, camera samples, VPKs and a Vulkan surface"]
fn profile_mirage_native_present() {
    use std::time::Instant;

    use crate::{
        DEFAULT_VIEWPORT_ID,
        camera::CameraMode,
        replay_store::{ReplayPlaybackControl, ReplayShot, ReplayViewControl},
    };

    const WARMUP: usize = 5;
    const ROUNDS: usize = 8;
    let env = |name| std::env::var(name).expect(name);
    let track: Vec<crate::scene::ReplayCameraPose> =
        serde_json::from_slice(&std::fs::read(env("VIBE_ALIGNMENT_TIMES")).unwrap()).unwrap();
    let fps = env("VIBE_ALIGNMENT_FPS").parse::<u32>().unwrap();
    assert!(track.len() > 1 && fps > 0);
    let view = ReplayViewControl {
        mode: Some(CameraMode::Pov),
        selected_player_id: Some(env("VIBE_ALIGNMENT_PLAYER_ID")),
        show_players: true,
        show_utilities: true,
        show_bomb: true,
        shot: Some(ReplayShot {
            start_tick: track[0].tick.floor() as u64,
            fps,
            pov: None,
        }),
        ..ReplayViewControl::default()
    };
    let (width, height) = (1280, 720);
    let hwnd = TestChildHwnd::new(width, height);
    let (width, height) = (width as u32, height as u32);
    let (mut engine, _) = super::mirage_ao::mirage_replay();
    let id = DEFAULT_VIEWPORT_ID;
    engine
        .attach_surface_for(id, hwnd.child, width, height)
        .unwrap();
    let dt = 1.0 / fps as f32;
    let mut continuous = Vec::with_capacity(ROUNDS * (track.len() - 1));
    for traversal in 0..WARMUP + ROUNDS {
        let mut samples = Vec::with_capacity(track.len());
        let mut slowest = (0.0, 0.0);
        let mut peak = (0.0, 0.0, [0.0; 7]);
        let started = Instant::now();
        for &pose in &track {
            let frame = Instant::now();
            engine.set_replay_control_for(
                id,
                ReplayPlaybackControl {
                    tick: pose.tick,
                    playing: false,
                    rate: 1.0,
                    seek_revision: traversal as u64 + 1,
                    view: ReplayViewControl {
                        live_pose: Some(pose),
                        ..view.clone()
                    },
                },
            );
            engine
                .render_frame_to_surface_for(id, width, height, dt)
                .unwrap();
            let t = engine.last_frame_timing;
            if !samples.is_empty() && t.cpu_prep_ms > peak.0 {
                peak = (t.cpu_prep_ms, pose.tick, t.prep_stage_ms);
            }
            let stages = t.surface_stage_ms.expect("swapchain skipped presentation");
            let duration = frame.elapsed().as_secs_f64() * 1000.0;
            if !samples.is_empty() && duration > slowest.0 {
                slowest = (duration, pose.tick);
            }
            samples.push([
                duration,
                t.cpu_prep_ms,
                t.cpu_encode_ms - stages.iter().sum::<f64>(),
                stages[0],
                stages[1],
                stages[2],
                stages[3],
            ]);
        }
        let elapsed = started.elapsed().as_secs_f64();
        let predictions = std::mem::take(
            &mut engine
                .sessions
                .get_mut(id)
                .unwrap()
                .camera
                .ragdoll_manager
                .predictions_used,
        );
        if traversal < WARMUP {
            continue;
        }
        let round = traversal - WARMUP + 1;
        let seek = samples.remove(0)[0];
        let n = samples.len();
        continuous.extend(samples.iter().map(|row| row[0]));
        eprintln!(
            "[PREP] peak_ms={:.3} tick={:.3} stages={:?}",
            peak.0, peak.1, peak.2
        );
        eprintln!(
            "[SLOWEST] round={round} ms={:.3} tick={:.3} predicted_deaths={predictions}",
            slowest.0, slowest.1
        );
        samples.sort_unstable_by(|a, b| a[0].total_cmp(&b[0]));
        let mean = |i: usize| samples.iter().map(|row| row[i]).sum::<f64>() / n as f64;
        eprintln!(
            "[NATIVE] round={round} n={n} fps={:.3} p50={:.3} p95={:.3} prep={:.3} record={:.3} acquire={:.3} finish={:.3} submit={:.3} present={:.3} seek={seek:.3} including_seek_fps={:.3}",
            1000.0 / mean(0),
            samples[n / 2][0],
            samples[(n * 95).div_ceil(100) - 1][0],
            mean(1),
            mean(2),
            mean(3),
            mean(4),
            mean(5),
            mean(6),
            track.len() as f64 / elapsed,
        );
    }
    continuous.sort_unstable_by(f64::total_cmp);
    let n = continuous.len();
    eprintln!(
        "[CONTINUOUS] n={n} fps={:.3} p50={:.3} p95={:.3} max={:.3}",
        1000.0 * n as f64 / continuous.iter().sum::<f64>(),
        continuous[n / 2],
        continuous[(n * 95).div_ceil(100) - 1],
        continuous[n - 1],
    );
}

#[test]
fn native_win32_child_hwnd_presents_1x_and_4x_frames_and_resizes_cleanly() {
    let hwnd = TestChildHwnd::new(320, 180);
    let mut engine = NativeSceneEngine::new_headless(None).expect("headless engine");
    engine.create_viewport("vp-surf", None);
    engine
        .attach_surface_for("vp-surf", hwnd.child, 320, 180)
        .expect("attach native Vulkan swapchain surface");

    // 1x MSAA (default live desktop path) across multiple frames + resize.
    engine.set_quality_for(
        "vp-surf",
        RenderQuality {
            msaa_samples: 1,
            ..RenderQuality::default()
        },
    );
    for _ in 0..4 {
        engine
            .render_frame_to_surface_for("vp-surf", 320, 180, 0.016)
            .expect("present 1x frame to native Win32 child HWND");
    }
    let resized = ChildSurfaceBounds {
        x: 16,
        y: 24,
        width: 480,
        height: 270,
        visible: true,
    };
    update_child_hwnd(
        hwnd.parent.0 as isize,
        hwnd.child,
        resized,
        &[[10, 10, 40, 20]],
    );
    reposition_child_hwnd(hwnd.parent.0 as isize, hwnd.child, resized);
    engine
        .render_frame_to_surface_for("vp-surf", 480, 270, 0.016)
        .expect("present resized 1x frame to native Win32 owned overlay HWND");

    // 4x MSAA path on the same attached surface.
    engine.set_quality_for(
        "vp-surf",
        RenderQuality {
            msaa_samples: 4,
            ..RenderQuality::default()
        },
    );
    for _ in 0..3 {
        engine
            .render_frame_to_surface_for("vp-surf", 480, 270, 0.016)
            .expect("present 4x frame to native Win32 child HWND");
    }

    engine.detach_surface_for("vp-surf");
    engine.destroy_viewport("vp-surf");
    drop(engine);
    // Ensure parent pointer is still valid until TestChildHwnd drops after surface detach.
    assert!(!hwnd.parent.0.is_null() && !(hwnd.child as *mut c_void).is_null());
}

#[test]
fn native_viewport_host_async_mailbox_presents_multiple_frames_without_stalling() {
    let hwnd = TestChildHwnd::new(256, 144);
    let host = NativeViewportHost::new(None).expect("spawn native viewport host");
    host.create_viewport("vp-host".to_owned(), None, None);
    host.set_quality(
        "vp-host".to_owned(),
        RenderQuality {
            msaa_samples: 1,
            ..RenderQuality::default()
        },
    );
    host.attach_surface("vp-host".to_owned(), hwnd.child, 256, 144)
        .expect("attach surface via host");

    // Burst enqueue_present requests and confirm worker stays alive and surfaces zero errors.
    for _ in 0..10 {
        host.enqueue_present("vp-host", 256, 144)
            .expect("enqueue_present must succeed");
    }
    // Synchronize behind the render thread via `info()` and verify another enqueue_present still works.
    let info = host.info();
    assert_ne!(info.adapter_name, "");
    host.enqueue_present("vp-host", 320, 180)
        .expect("post-sync enqueue_present must not report async failure");
    let _ = host.info();

    host.detach_surface("vp-host".to_owned());
    host.destroy_viewport("vp-host".to_owned());
    drop(host);
}
