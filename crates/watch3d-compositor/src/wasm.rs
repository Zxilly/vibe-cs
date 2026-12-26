//! Single-threaded worker ABI. The host owns no Rust allocations and only
//! receives borrowed ranges of linear memory for the duration indicated.
#![allow(unsafe_code)]

use std::cell::RefCell;
use vibe_cs_source_assets::{Cs2AssetStore, Result, SourceAssetError, VpkLimits};

use crate::{MAX_REQUEST, compose};

#[link(wasm_import_module = "assets")]
unsafe extern "C" {
    fn read(path: *const u8, length: usize, out: *mut u8, capacity: usize) -> i32;
}

fn read_asset(path: &str) -> Result<Vec<u8>> {
    // SAFETY: The synchronous worker import reads only this borrowed path.
    // A null destination requests the byte count; the second call writes
    // at most the capacity of the uniquely borrowed destination.
    let length = unsafe { read(path.as_ptr(), path.len(), std::ptr::null_mut(), 0) };
    let failed = || SourceAssetError::InvalidResource {
        offset: 0,
        message: format!("failed to read {path}"),
    };
    if length == 0 {
        return Err(SourceAssetError::EntryNotFound(path.into()));
    }
    let length = usize::try_from(length).map_err(|_| failed())?;
    let limit = VpkLimits::default().max_entry_size;
    if length as u64 > limit {
        return Err(SourceAssetError::LimitExceeded {
            kind: "appearance resource",
            actual: length as u64,
            limit,
        });
    }
    let mut bytes = vec![0; length];
    // SAFETY: Both borrows are valid until this synchronous call returns.
    let written = unsafe { read(path.as_ptr(), path.len(), bytes.as_mut_ptr(), length) };
    if usize::try_from(written) != Ok(length) {
        return Err(failed());
    }
    Ok(bytes)
}

thread_local! {
    static STORE: Cs2AssetStore = Cs2AssetStore::from_reader(read_asset);
    static REQUEST: RefCell<[u8; MAX_REQUEST]> = const { RefCell::new([0; MAX_REQUEST]) };
    static OUTPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// The worker may write at most `MAX_REQUEST` bytes before calling `render`.
#[unsafe(no_mangle)]
extern "C" fn request_ptr() -> *mut u8 {
    REQUEST.with(|buffer| buffer.as_ptr().cast())
}

/// Positive lengths denote an `AppearanceMesh`. Negative lengths give the
/// negated UTF-8 error size. Memory may grow during this call.
#[unsafe(no_mangle)]
extern "C" fn render(length: usize) -> i32 {
    release();
    let result = REQUEST.with_borrow(|data| {
        let request = data.get(..length).ok_or("appearance request too large")?;
        STORE.with(|store| compose(store, request))
    });
    let (sign, bytes) = match result {
        Ok(bytes) => (1, bytes),
        Err(error) => (-1, error.to_string().into_bytes()),
    };
    let length = i32::try_from(bytes.len()).expect("wasm32 Vec is bounded by isize::MAX");
    OUTPUT.set(bytes);
    sign * length
}

/// Read-only until release or the next render, whichever comes first.
#[unsafe(no_mangle)]
extern "C" fn result_ptr() -> *const u8 {
    OUTPUT.with_borrow(Vec::as_ptr)
}

#[unsafe(no_mangle)]
extern "C" fn release() {
    OUTPUT.set(Vec::new());
}
