//! Isolated Win32 owned overlay `HWND` helpers for zero-readback native `wgpu` swapchain surfaces.
//!
//! Uses an owned top-level click-through `WS_POPUP` window (`WS_EX_LAYERED | WS_EX_TRANSPARENT |
//! WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW`) instead of a sibling `WS_CHILD` window so Windows 11 DWM
//! composites the Vulkan swapchain strictly ABOVE WebView2's DirectComposition visual tree while
//! remaining owned by (and Z-ordered with) the main desktop window, click-through to WebView2, and
//! punched with `SetWindowRgn` cutouts for overlapping DOM popovers/menus/dialogs.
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
            Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, WPARAM},
            Graphics::Gdi::{
                ClientToScreen, CombineRgn, CreateRectRgn, DeleteObject, RGN_DIFF, SetWindowRgn,
            },
            System::LibraryLoader::GetModuleHandleW,
            UI::WindowsAndMessaging::{
                CS_OWNDC, CreateWindowExW, DefWindowProcW, DestroyWindow, HTTRANSPARENT, IsIconic,
                IsWindowVisible, LWA_ALPHA, RegisterClassExW, SW_HIDE, SWP_HIDEWINDOW,
                SWP_NOACTIVATE, SWP_NOZORDER, SWP_SHOWWINDOW, SetLayeredWindowAttributes,
                SetWindowPos, ShowWindow, WM_ERASEBKGND, WM_MOUSEACTIVATE, WM_NCHITTEST,
                WNDCLASSEXW, WS_CLIPSIBLINGS, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
                WS_EX_TRANSPARENT, WS_POPUP,
            },
        },
        core::PCWSTR,
    };

    use super::ChildSurfaceBounds;

    const MA_NOACTIVATEANDEAT: isize = 4;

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
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATEANDEAT),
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

    unsafe fn client_to_screen_pos(owner: HWND, bounds: ChildSurfaceBounds) -> (i32, i32) {
        let mut pt = POINT {
            x: bounds.x,
            y: bounds.y,
        };
        let _ = unsafe { ClientToScreen(owner, &raw mut pt) };
        (pt.x, pt.y)
    }

    unsafe fn owner_can_show_overlay(owner: HWND) -> bool {
        unsafe { IsWindowVisible(owner).as_bool() && !IsIconic(owner).as_bool() }
    }

    /// Creates a click-through owned `WS_POPUP` overlay window tracked to `parent_raw`'s client
    /// coordinates on the owner's UI thread.
    pub fn create_child_hwnd(
        parent_raw: isize,
        bounds: ChildSurfaceBounds,
        occluders: &[[i32; 4]],
    ) -> Result<isize, String> {
        ensure_class_registered()?;
        unsafe {
            let hmodule =
                GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW failed: {e}"))?;
            let owner = HWND(parent_raw as *mut c_void);
            let (sx, sy) = client_to_screen_pos(owner, bounds);
            let w = bounds.width.max(2);
            let h = bounds.height.max(2);
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                PCWSTR(CLASS_NAME_UTF16.as_ptr()),
                PCWSTR::null(),
                WS_POPUP | WS_CLIPSIBLINGS,
                sx,
                sy,
                w,
                h,
                Some(owner),
                None,
                Some(hmodule.into()),
                None,
            )
            .map_err(|e| format!("CreateWindowExW failed: {e}"))?;

            // Required once on `WS_EX_LAYERED` windows so DWM presents at full opacity (255)
            // while honoring `WS_EX_TRANSPARENT` cross-process click-through to WebView2.
            SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA)
                .map_err(|e| format!("SetLayeredWindowAttributes failed: {e}"))?;

            apply_occluders(hwnd, w, h, occluders);
            let show = bounds.visible && owner_can_show_overlay(owner);
            let flags = SWP_NOZORDER
                | SWP_NOACTIVATE
                | if show {
                    SWP_SHOWWINDOW
                } else {
                    SWP_HIDEWINDOW
                };
            let _ = SetWindowPos(hwnd, None, sx, sy, w, h, flags);
            Ok(hwnd.0 as isize)
        }
    }

    /// Updates screen-mapped bounds, visibility, and dynamic Win32 `SetWindowRgn` occluder cutouts.
    pub fn update_child_hwnd(
        parent_raw: isize,
        raw_hwnd: isize,
        bounds: ChildSurfaceBounds,
        occluders: &[[i32; 4]],
    ) {
        unsafe {
            let owner = HWND(parent_raw as *mut c_void);
            let hwnd = HWND(raw_hwnd as *mut c_void);
            if !bounds.visible
                || bounds.width < 2
                || bounds.height < 2
                || !owner_can_show_overlay(owner)
            {
                let _ = ShowWindow(hwnd, SW_HIDE);
                return;
            }
            let (sx, sy) = client_to_screen_pos(owner, bounds);
            let w = bounds.width.max(2);
            let h = bounds.height.max(2);
            apply_occluders(hwnd, w, h, occluders);
            let _ = SetWindowPos(
                hwnd,
                None,
                sx,
                sy,
                w,
                h,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }

    /// Re-syncs the overlay screen position synchronously when the owner window moves, resizes, or
    /// minimizes/restores (must be called on the owner's UI thread).
    pub fn reposition_child_hwnd(parent_raw: isize, raw_hwnd: isize, bounds: ChildSurfaceBounds) {
        unsafe {
            let owner = HWND(parent_raw as *mut c_void);
            let hwnd = HWND(raw_hwnd as *mut c_void);
            if !bounds.visible
                || bounds.width < 2
                || bounds.height < 2
                || !owner_can_show_overlay(owner)
            {
                let _ = ShowWindow(hwnd, SW_HIDE);
                return;
            }
            let (sx, sy) = client_to_screen_pos(owner, bounds);
            let w = bounds.width.max(2);
            let h = bounds.height.max(2);
            let _ = SetWindowPos(
                hwnd,
                None,
                sx,
                sy,
                w,
                h,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }

    /// Destroys a previously created overlay `HWND` AFTER any `wgpu::Surface` referencing it is dropped.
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
        Err("native overlay HWND surface is only supported on Windows".to_owned())
    }

    pub fn update_child_hwnd(
        _parent_raw: isize,
        _raw_hwnd: isize,
        _bounds: ChildSurfaceBounds,
        _occluders: &[[i32; 4]],
    ) {
    }

    pub fn reposition_child_hwnd(_parent_raw: isize, _raw_hwnd: isize, _bounds: ChildSurfaceBounds) {}

    pub fn current_module_hinstance() -> Option<isize> {
        None
    }

    pub fn destroy_child_hwnd(_raw_hwnd: isize) {}
}

pub use imp::{
    create_child_hwnd, current_module_hinstance, destroy_child_hwnd, reposition_child_hwnd,
    update_child_hwnd,
};
