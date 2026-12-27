//! Functions of Windows looked up at run time. An import that some Windows lacks keeps the whole
//! program from starting there; a function looked up costs only what needs it (`mf`,
//! `compclock`, `power`).

use windows::core::{PCSTR, PCWSTR};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};

/// Windows' own library `name`, loaded for the rest of the process's life. None where this
/// Windows has none.
pub fn library(name: PCWSTR) -> Option<HMODULE> {
    // SAFETY: a NUL-terminated name, looked for in System32 only; the module is never freed.
    unsafe { LoadLibraryExW(name, None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.ok()
}

/// The address of `name` in `module` as the function type `F`.
///
/// # Safety
/// `F` must be a function pointer with the signature `name` has.
pub unsafe fn find<F: Copy>(module: HMODULE, name: PCSTR) -> Option<F> {
    // SAFETY: a lookup in a loaded module.
    let f = unsafe { GetProcAddress(module, name) }?;
    const { assert!(size_of::<F>() == size_of::<usize>()) };
    // SAFETY: both are plain function pointers of the same size; the caller vouches for `F`.
    Some(unsafe { std::mem::transmute_copy(&f) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::{s, w};

    #[test]
    fn what_is_missing_is_none() {
        type Ticks = unsafe extern "system" fn() -> u64;
        let kernel = library(w!("kernel32.dll")).expect("kernel32");
        // SAFETY: GetTickCount64 takes nothing and returns 64 bits.
        let ticks = unsafe { find::<Ticks>(kernel, s!("GetTickCount64")) }.expect("function");
        // SAFETY: as above.
        assert!(unsafe { ticks() } > 0);
        // SAFETY: nothing is found, so nothing is called.
        assert!(unsafe { find::<Ticks>(kernel, s!("NoSuchFunction")) }.is_none());
        assert!(library(w!("no-such-library.dll")).is_none());
    }
}
