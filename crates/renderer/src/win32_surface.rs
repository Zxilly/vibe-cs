//! Isolated Win32 child `HWND` helpers for zero-readback native `wgpu` swapchain surfaces.
//!
//! Keeps `apps/desktop/src-tauri` 100% safe (`unsafe_code = "forbid"`) while hosting all Win32
//! `CreateWindowExW` / `SetWindowPos` / `SetWindowRgn` / `DestroyWindow` calls in one module.
#![allow(unsafe_code)]

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChildSurfaceBounds {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub visible: bool,
}

#[cfg(windows)]
mod imp {
    use std::{ffi::c_void, sync::OnceLock};

    use windows::{
        Win32::{
            Foundation::{HWND, LPARAM, LRESULT, WPARAM},
            Graphics::Gdi::{CombineRgn, CreateRectRgn, DeleteObject, RGN_DIFF, SetWindowRgn},
            System::LibraryLoader::GetModuleHandleW,
            UI::WindowsAndMessaging::{
                CS_OWNDC, CreateWindowExW, DefWindowProcW, DestroyWindow, HTTRANSPARENT, HWND_TOP,
                RegisterClassExW, SW_HIDE, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_SHOWWINDOW,
                SetWindowPos, ShowWindow, WM_ERASEBKGND, WM_NCHITTEST, WNDCLASSEXW, WS_CHILD,
                WS_CLIPSIBLINGS, WS_EX_NOACTIVATE, WS_EX_NOPARENTNOTIFY,
            },
        },
        core::PCWSTR,
    };

    use super::ChildSurfaceBounds;

    static CLASS_REGISTERED: OnceLock<Result<(), String>> = OnceLock::new();

    const CLASS_NAME_UTF16: &[u16] = &[
        b'V' as u16, b'i' as u16, b'b' as u16, b'e' as u16, b'C' as u16, b's' as u16,
        b'S' as u16, b'c' as u16, b'e' as u16, b'n' as u16, b'e' as u16, b'3' as u16,
        b'd' as u16, b'S' as u16, b'u' as u16, b'r' as u16, b'f' as u16, b'a' as u16,
        b'c' as u16, b'e' as u16, 0,
    ];

    unsafe extern "system" fn surface_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
            WM_ERASEBKGND => LRESULT(1),
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    fn ensure_class_registered() -> Result<(), String> {
        CLASS_REGISTERED
            .get_or_init(|| unsafe {
                let hmodule = GetModuleHandleW(None)
                    .map_err(|e| format!("GetModuleHandleW failed: {e}"))?;
                let wc = WNDCLASSEXW {
                    cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    style: CS_OWNDC,
                    lpfnWndProc: Some(surface_wndproc),
                    hInstance: hmodule.into(),
                    lpszClassName: PCWSTR(CLASS_NAME_UTF16.as_ptr()),
                    ..Default::default()
                };
                if RegisterClassExW(&raw const wc) == 0 {
                    return Err("RegisterClassExW failed for VibeCsScene3dSurface".to_owned());
                }
                Ok(())
            })
            .clone()
    }

    /// Returns the current process `HINSTANCE` for `raw_window_handle::Win32WindowHandle`.
    pub fn current_module_hinstance() -> Option<isize> {
        unsafe { GetModuleHandleW(None).ok().map(|h| h.0 as isize) }
    }

    /// Creates a click-through `WS_CHILD` window under `parent_raw` on the parent's UI thread.
    pub fn create_child_hwnd(
        parent_raw: isize,
        bounds: ChildSurfaceBounds,
        occluders: &[[i32; 4]],
    ) -> Result<isize, String> {
        ensure_class_registered()?;
        unsafe {
            let hmodule =
                GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW failed: {e}"))?;
            let parent = HWND(parent_raw as *mut c_void);
            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_NOPARENTNOTIFY,
                PCWSTR(CLASS_NAME_UTF16.as_ptr()),
                PCWSTR::null(),
                WS_CHILD | WS_CLIPSIBLINGS,
                bounds.x,
                bounds.y,
                bounds.width.max(2),
                bounds.height.max(2),
                Some(parent),
                None,
                Some(hmodule.into()),
                None,
            )
            .map_err(|e| format!("CreateWindowExW failed: {e}"))?;

            apply_occluders(hwnd, bounds.width.max(2), bounds.height.max(2), occluders);
            let flags = SWP_NOACTIVATE
                | if bounds.visible {
                    SWP_SHOWWINDOW
                } else {
                    SWP_HIDEWINDOW
                };
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOP),
                bounds.x,
                bounds.y,
                bounds.width.max(2),
                bounds.height.max(2),
                flags,
            );
            Ok(hwnd.0 as isize)
        }
    }

    /// Updates bounds, visibility, and dynamic Win32 `SetWindowRgn` occluder cutouts.
    pub fn update_child_hwnd(raw_hwnd: isize, bounds: ChildSurfaceBounds, occluders: &[[i32; 4]]) {
        unsafe {
            let hwnd = HWND(raw_hwnd as *mut c_void);
            if !bounds.visible || bounds.width < 2 || bounds.height < 2 {
                let _ = ShowWindow(hwnd, SW_HIDE);
                return;
            }
            let w = bounds.width.max(2);
            let h = bounds.height.max(2);
            apply_occluders(hwnd, w, h, occluders);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOP),
                bounds.x,
                bounds.y,
                w,
                h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }

    /// Destroys a previously created child `HWND` AFTER any `wgpu::Surface` referencing it is dropped.
    pub fn destroy_child_hwnd(raw_hwnd: isize) {
        unsafe {
            let hwnd = HWND(raw_hwnd as *mut c_void);
            let _ = DestroyWindow(hwnd);
        }
    }

    unsafe fn apply_occluders(hwnd: HWND, width: i32, height: i32, occluders: &[[i32; 4]]) {
        unsafe {
            if occluders.is_empty() {
                let _ = SetWindowRgn(hwnd, None, true);
                return;
            }
            let rgn = CreateRectRgn(0, 0, width, height);
            for &[ox, oy, ow, oh] in occluders {
                if ow <= 0 || oh <= 0 {
                    continue;
                }
                let hole = CreateRectRgn(ox, oy, ox + ow, oy + oh);
                let _ = CombineRgn(Some(rgn), Some(rgn), Some(hole), RGN_DIFF);
                let _ = DeleteObject(hole.into());
            }
            if SetWindowRgn(hwnd, Some(rgn), true) == 0 {
                let _ = DeleteObject(rgn.into());
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::ChildSurfaceBounds;

    pub fn create_child_hwnd(
        _parent_raw: isize,
        _bounds: ChildSurfaceBounds,
        _occluders: &[[i32; 4]],
    ) -> Result<isize, String> {
        Err("native child HWND surface is only supported on Windows".to_owned())
    }

    pub fn update_child_hwnd(
        _raw_hwnd: isize,
        _bounds: ChildSurfaceBounds,
        _occluders: &[[i32; 4]],
    ) {
    }

    pub fn current_module_hinstance() -> Option<isize> {
        None
    }

    pub fn destroy_child_hwnd(_raw_hwnd: isize) {}
}

pub use imp::{create_child_hwnd, current_module_hinstance, destroy_child_hwnd, update_child_hwnd};
