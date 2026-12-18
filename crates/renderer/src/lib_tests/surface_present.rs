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
