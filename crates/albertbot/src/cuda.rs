//! Un seul binaire : cudart est lié statiquement, cuBLAS est facultatif.
use std::sync::atomic::{AtomicBool, Ordering};

static FALLBACK: AtomicBool = AtomicBool::new(false);

pub(crate) fn fallback() { FALLBACK.store(true, Ordering::Release); }

#[cfg(any(not(feature = "cuda"), test))]
pub(crate) fn available() -> bool { false }

#[cfg(all(feature = "cuda", not(test)))]
pub(crate) fn available() -> bool {
    static OK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    !FALLBACK.load(Ordering::Acquire) && *OK.get_or_init(probe)
}

#[cfg(any(all(feature = "cuda", not(test)), test))]
fn compatible(devices: i32, major: i32, minor: i32) -> bool {
    devices > 0 && (major, minor) >= (7, 5) // CUDA 13, GPU 0 de Whisper
}

#[cfg(all(feature = "cuda", not(test)))]
fn probe() -> bool {
    use windows::Win32::System::LibraryLoader::{LoadLibraryExW, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR};
    use windows::core::HSTRING;
    // Même runtime que ggml. Il vérifie aussi la compatibilité du pilote.
    #[link(name = "cudart_static", kind = "static")]
    unsafe extern "C" {
        fn cudaGetDeviceCount(n: *mut i32) -> i32;
        fn cudaDeviceGetAttribute(value: *mut i32, attr: i32, device: i32) -> i32;
    }
    let (mut n, mut major, mut minor) = (0, 0, 0);
    unsafe {
        if cudaGetDeviceCount(&mut n) != 0 || n < 1
            || cudaDeviceGetAttribute(&mut major, 75, 0) != 0
            || cudaDeviceGetAttribute(&mut minor, 76, 0) != 0
            || !compatible(n, major, minor) { return false; }
    }
    // Charger par chemin absolu, jamais depuis le répertoire de travail.
    // Conserver le module pour que le lien différé réutilise la même DLL.
    let app = std::env::current_exe().ok().and_then(|p| p.parent().map(std::path::Path::to_owned));
    let toolkit = std::env::var_os("CUDA_PATH").map(std::path::PathBuf::from);
    app.into_iter().chain(toolkit.into_iter().flat_map(|p| [p.join("bin/x64"), p.join("bin")]))
        .filter(|p| p.is_absolute()).any(|p| {
            let name = HSTRING::from(p.join("cublas64_13.dll").as_os_str());
            unsafe { LoadLibraryExW(&name, None, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS | LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR) }.is_ok()
        })
}

#[cfg(test)]
#[test]
fn cuda_requires_a_compatible_device_without_querying_hardware_in_tests() {
    assert!(!available());
    assert!(!compatible(0, 8, 6) && !compatible(1, 7, 0));
    assert!(compatible(1, 7, 5) && compatible(2, 9, 0));
}
