//! Safe Tauri registry managing native child `HWND` lifetimes for zero-readback `wgpu` surfaces.

use std::{collections::HashMap, sync::Mutex};

use vibe_cs_renderer::win32_surface::{
    ChildSurfaceBounds, create_child_hwnd, destroy_child_hwnd, reposition_child_hwnd,
    update_child_hwnd,
};

pub(crate) type SurfaceBounds = ChildSurfaceBounds;

#[derive(Debug, Clone)]
struct SurfaceEntry {
    child_hwnd: isize,
    parent_hwnd: isize,
    bounds: SurfaceBounds,
    occluders: Vec<[i32; 4]>,
}

#[derive(Debug, Default)]
pub(crate) struct SurfaceHwndRegistry {
    handles: Mutex<HashMap<String, SurfaceEntry>>,
}

impl SurfaceHwndRegistry {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn get_hwnd(&self, viewport_id: &str) -> Option<isize> {
        self.handles
            .lock()
            .ok()?
            .get(viewport_id)
            .map(|entry| entry.child_hwnd)
    }

    /// Synchronously repositions all tracked overlay HWNDs on the Win32 main UI thread when the
    /// owner window moves, resizes, or changes scale factor.
    pub(crate) fn reposition_all_on_ui_thread(&self) {
        let entries: Vec<SurfaceEntry> = self
            .handles
            .lock()
            .map(|g| g.values().cloned().collect())
            .unwrap_or_default();
        for entry in entries {
            reposition_child_hwnd(entry.parent_hwnd, entry.child_hwnd, entry.bounds);
        }
    }

    pub(crate) fn take_all_viewport_ids(&self) -> Vec<String> {
        self.handles
            .lock()
            .map(|g| g.keys().cloned().collect())
            .unwrap_or_default()
    }

    /// Creates (if needed) and updates the Win32 child `HWND` bounds and occluder cutouts.
    /// Returns `(raw_hwnd, newly_created)`.
    #[cfg(windows)]
    pub(crate) fn sync_surface(
        &self,
        window: &tauri::WebviewWindow,
        viewport_id: &str,
        bounds: SurfaceBounds,
        occluders: Vec<[i32; 4]>,
    ) -> Result<Option<(isize, bool)>, String> {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};

        let existing = self
            .handles
            .lock()
            .map_err(|_| "surface registry lock poisoned".to_owned())?
            .get(viewport_id)
            .cloned();

        if let Some(prev) = existing {
            if prev.bounds == bounds && prev.occluders == occluders {
                return Ok(Some((prev.child_hwnd, false)));
            }
            let occluders_for_ui = occluders.clone();
            let raw_hwnd = prev.child_hwnd;
            let parent_raw = prev.parent_hwnd;
            run_on_ui_thread(window, move || {
                update_child_hwnd(parent_raw, raw_hwnd, bounds, &occluders_for_ui);
            })?;
            if let Ok(mut guard) = self.handles.lock()
                && let Some(entry) = guard.get_mut(viewport_id)
            {
                entry.bounds = bounds;
                entry.occluders = occluders;
            }
            return Ok(Some((raw_hwnd, false)));
        }

        if !bounds.visible || bounds.width < 2 || bounds.height < 2 {
            return Ok(None);
        }

        let parent_raw = match window
            .window_handle()
            .map_err(|e| format!("failed to query parent window handle: {e}"))?
            .as_raw()
        {
            RawWindowHandle::Win32(h) => h.hwnd.get(),
            _ => return Err("parent window is not a Win32 HWND".to_owned()),
        };

        let occluders_for_ui = occluders.clone();
        let raw_hwnd = run_on_ui_thread(window, move || {
            create_child_hwnd(parent_raw, bounds, &occluders_for_ui)
        })??;

        if let Ok(mut guard) = self.handles.lock() {
            guard.insert(
                viewport_id.to_owned(),
                SurfaceEntry {
                    child_hwnd: raw_hwnd,
                    parent_hwnd: parent_raw,
                    bounds,
                    occluders,
                },
            );
        }
        Ok(Some((raw_hwnd, true)))
    }

    #[cfg(not(windows))]
    pub(crate) fn sync_surface(
        &self,
        _window: &tauri::WebviewWindow,
        _viewport_id: &str,
        _bounds: SurfaceBounds,
        _occluders: Vec<[i32; 4]>,
    ) -> Result<Option<(isize, bool)>, String> {
        Ok(None)
    }

    /// Destroys the Win32 child `HWND` for `viewport_id` AFTER the renderer has detached its surface.
    #[cfg(windows)]
    pub(crate) fn destroy_surface(
        &self,
        window: Option<&tauri::WebviewWindow>,
        viewport_id: &str,
    ) {
        let removed = self
            .handles
            .lock()
            .ok()
            .and_then(|mut g| g.remove(viewport_id));
        if let Some(entry) = removed {
            let raw_hwnd = entry.child_hwnd;
            if let Some(win) = window {
                let _ = run_on_ui_thread(win, move || {
                    destroy_child_hwnd(raw_hwnd);
                });
            } else {
                destroy_child_hwnd(raw_hwnd);
            }
        }
    }

    #[cfg(not(windows))]
    pub(crate) fn destroy_surface(
        &self,
        _window: Option<&tauri::WebviewWindow>,
        viewport_id: &str,
    ) {
        if let Ok(mut g) = self.handles.lock() {
            g.remove(viewport_id);
        }
    }
}

#[cfg(windows)]
fn run_on_ui_thread<T, F>(window: &tauri::WebviewWindow, f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let (tx, rx) = std::sync::mpsc::channel();
    window
        .run_on_main_thread(move || {
            let _ = tx.send(f());
        })
        .map_err(|e| format!("failed to dispatch Win32 surface op to main thread: {e}"))?;
    rx.recv()
        .map_err(|_| "main thread dropped Win32 surface op reply".to_owned())
}
