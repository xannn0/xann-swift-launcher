//! The few Windows calls Swift makes directly. Everything has a harmless fallback elsewhere.

use crate::Res;
use std::path::Path;

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub const HIGH_PRIORITY_CLASS: u32 = 0x0000_0080;
/// Windows' per-application "High performance" graphics choice.
pub const GPU_HIGH_PERFORMANCE: &str = "GpuPreference=2;";

/// Process creation flags for the game.
pub fn game_creation_flags(high_priority: bool) -> u32 {
    CREATE_NO_WINDOW | if high_priority { HIGH_PRIORITY_CLASS } else { 0 }
}

/// Lets the game and other programs have the CPU first while the launcher is in the background
/// or Minecraft is running. No-op outside Windows.
pub fn set_background_priority(background: bool) {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetCurrentProcess() -> isize;
            fn SetPriorityClass(process: isize, class: u32) -> i32;
        }
        const NORMAL_PRIORITY_CLASS: u32 = 0x0000_0020;
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
        unsafe {
            SetPriorityClass(GetCurrentProcess(), if background { BELOW_NORMAL_PRIORITY_CLASS } else { NORMAL_PRIORITY_CLASS });
        }
    }
    #[cfg(not(windows))]
    let _ = background;
}

/// How full the computer's RAM is: (percent in use, megabytes still available). `None` outside Windows.
pub fn memory_load() -> Option<(u32, u64)> {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct MemoryStatusEx {
            length: u32, load: u32, total_phys: u64, avail_phys: u64, total_page: u64,
            avail_page: u64, total_virtual: u64, avail_virtual: u64, avail_extended: u64,
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GlobalMemoryStatusEx(buffer: *mut MemoryStatusEx) -> i32;
        }
        let mut status = MemoryStatusEx { length: std::mem::size_of::<MemoryStatusEx>() as u32, load: 0, total_phys: 0,
            avail_phys: 0, total_page: 0, avail_page: 0, total_virtual: 0, avail_virtual: 0, avail_extended: 0 };
        if unsafe { GlobalMemoryStatusEx(&mut status) } != 0 {
            return Some((status.load, status.avail_phys / (1024 * 1024)));
        }
    }
    None
}

/// True when the computer is close to running out of RAM: 90 % or more in use, or under 800 MB free.
pub fn memory_is_tight(percent_used: u32, available_mb: u64) -> bool {
    percent_used >= 90 || available_mb < 800
}

/// Hands the pages the launcher is not using right now back to the system, so Task Manager shows
/// what the launcher actually needs. Pages come back on demand. No-op outside Windows.
pub fn trim_working_set() {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetCurrentProcess() -> isize;
            fn SetProcessWorkingSetSize(process: isize, minimum: usize, maximum: usize) -> i32;
        }
        // (SIZE_T)-1 for both limits asks Windows to trim the working set as far as it can.
        unsafe {
            SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
        }
    }
}

#[cfg(test)]
mod memory_tests {
    use super::memory_is_tight;
    #[test]
    fn tight_only_when_nearly_full() {
        assert!(memory_is_tight(93, 4000));
        assert!(memory_is_tight(70, 500));
        assert!(!memory_is_tight(70, 4000));
        assert!(!memory_is_tight(89, 800));
    }
}

#[cfg(windows)]
mod registry {
    use super::Res;
    use std::ffi::{c_void, OsStr};
    use std::os::windows::ffi::OsStrExt;

    type Hkey = isize;
    // Predefined handles are sign-extended 32-bit values.
    const HKEY_CURRENT_USER: Hkey = 0x8000_0001u32 as i32 as isize;
    const KEY_SET_VALUE: u32 = 0x0002;
    const REG_SZ: u32 = 1;
    const RRF_RT_REG_SZ: u32 = 0x0000_0002;
    const ERROR_SUCCESS: i32 = 0;
    const ERROR_FILE_NOT_FOUND: i32 = 2;
    const KEY: &str = r"Software\Microsoft\DirectX\UserGpuPreferences";

    #[link(name = "advapi32")]
    extern "system" {
        fn RegCreateKeyExW(key: Hkey, sub_key: *const u16, reserved: u32, class: *const u16, options: u32,
            access: u32, security: *const c_void, result: *mut Hkey, disposition: *mut u32) -> i32;
        fn RegSetValueExW(key: Hkey, name: *const u16, reserved: u32, kind: u32, data: *const u8, len: u32) -> i32;
        fn RegCloseKey(key: Hkey) -> i32;
        fn RegGetValueW(key: Hkey, sub_key: *const u16, name: *const u16, flags: u32, kind: *mut u32,
            data: *mut c_void, len: *mut u32) -> i32;
        fn RegDeleteKeyValueW(key: Hkey, sub_key: *const u16, name: *const u16) -> i32;
    }

    fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
        text.as_ref().encode_wide().chain(Some(0)).collect()
    }

    fn check(code: i32, what: &str) -> Res<()> {
        if code == ERROR_SUCCESS { Ok(()) } else { Err(format!("Could not {} the Windows GPU preference (error {}).", what, code)) }
    }

    pub fn set(value_name: &OsStr, data: &str) -> Res<()> {
        let (sub_key, name, data) = (wide(KEY), wide(value_name), wide(data));
        let mut key: Hkey = 0;
        // SAFETY: all strings are NUL-terminated and outlive the call; `key` receives the handle.
        check(unsafe {
            RegCreateKeyExW(HKEY_CURRENT_USER, sub_key.as_ptr(), 0, std::ptr::null(), 0, KEY_SET_VALUE,
                std::ptr::null(), &mut key, std::ptr::null_mut())
        }, "open")?;
        // SAFETY: the length is the size in bytes of `data`, including its NUL; `key` is open.
        let code = unsafe {
            RegSetValueExW(key, name.as_ptr(), 0, REG_SZ, data.as_ptr().cast(), (data.len() * 2) as u32)
        };
        // SAFETY: `key` was opened above and is closed exactly once.
        unsafe { RegCloseKey(key) };
        check(code, "save")
    }

    pub fn get(value_name: &OsStr) -> Res<Option<String>> {
        let (sub_key, name) = (wide(KEY), wide(value_name));
        let mut data = [0u16; 512];
        let mut len = std::mem::size_of_val(&data) as u32;
        // SAFETY: `len` is the buffer size in bytes and the buffer is writable for that long.
        let code = unsafe {
            RegGetValueW(HKEY_CURRENT_USER, sub_key.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ,
                std::ptr::null_mut(), data.as_mut_ptr().cast(), &mut len)
        };
        if code == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        check(code, "read")?;
        let chars = (len as usize / 2).min(data.len());
        Ok(Some(String::from_utf16_lossy(&data[..chars]).trim_end_matches('\0').to_string()))
    }

    pub fn delete(value_name: &OsStr) -> Res<()> {
        let (sub_key, name) = (wide(KEY), wide(value_name));
        // SAFETY: both strings are NUL-terminated and outlive the call.
        let code = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, sub_key.as_ptr(), name.as_ptr()) };
        if code == ERROR_FILE_NOT_FOUND { Ok(()) } else { check(code, "clear") }
    }
}

#[cfg(not(windows))]
mod registry {
    use super::Res;
    use std::ffi::OsStr;
    pub fn set(_: &OsStr, _: &str) -> Res<()> { Ok(()) }
    pub fn get(_: &OsStr) -> Res<Option<String>> { Ok(None) }
    pub fn delete(_: &OsStr) -> Res<()> { Ok(()) }
}

/// Asks Windows to run this Java on the high-performance GPU.
pub fn set_gpu_preference(java: &Path) -> Res<()> {
    registry::set(java.as_os_str(), GPU_HIGH_PERFORMANCE)
}

/// Removes any stored choice for this Java. Succeeds if there is none.
pub fn clear_gpu_preference(java: &Path) -> Res<()> {
    registry::delete(java.as_os_str())
}

/// The stored choice for this Java, if any.
pub fn gpu_preference(java: &Path) -> Res<Option<String>> {
    registry::get(java.as_os_str())
}

/// Sets the preference only when the player has not already chosen one for this Java.
pub(crate) fn prefer_high_performance(
    java: &Path,
    get: impl Fn(&Path) -> Res<Option<String>>,
    set: impl Fn(&Path) -> Res<()>,
) -> Res<()> {
    match get(java)? {
        Some(_) => Ok(()),
        None => set(java),
    }
}

/// Clears the entries that hold exactly the value Swift writes. Returns how many were cleared.
pub(crate) fn forget_with(
    javas: &[std::path::PathBuf],
    get: impl Fn(&Path) -> Res<Option<String>>,
    clear: impl Fn(&Path) -> Res<()>,
) -> Res<usize> {
    let mut cleared = 0;
    for java in javas {
        if get(java)?.as_deref() == Some(GPU_HIGH_PERFORMANCE) {
            clear(java)?;
            cleared += 1;
        }
    }
    Ok(cleared)
}

/// Blocks until the process behind `handle` exits. Returns false if waiting failed.
#[cfg(windows)]
pub(crate) fn wait_for_process(handle: &std::os::windows::io::OwnedHandle) -> bool {
    use std::os::windows::io::{AsRawHandle, RawHandle};
    const INFINITE: u32 = 0xFFFF_FFFF;
    const WAIT_OBJECT_0: u32 = 0;
    #[link(name = "kernel32")]
    extern "system" {
        fn WaitForSingleObject(handle: RawHandle, milliseconds: u32) -> u32;
    }
    // SAFETY: the handle is owned by the caller and stays open for the whole wait.
    unsafe { WaitForSingleObject(handle.as_raw_handle(), INFINITE) == WAIT_OBJECT_0 }
}

/// The number of physical processor cores.
#[cfg(windows)]
pub(crate) fn physical_cores() -> Option<usize> {
    /// SYSTEM_LOGICAL_PROCESSOR_INFORMATION on x64 (32 bytes).
    #[repr(C)]
    #[derive(Clone, Copy)]
    #[allow(dead_code)] // Windows fills every field; only `relationship` is read
    struct ProcessorInfo {
        mask: usize,
        relationship: u32,
        detail: [u64; 2],
    }
    const RELATION_PROCESSOR_CORE: u32 = 0;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetLogicalProcessorInformation(buffer: *mut ProcessorInfo, length: *mut u32) -> i32;
    }
    let size = std::mem::size_of::<ProcessorInfo>();
    let mut bytes = 0u32;
    // SAFETY: a null buffer with length 0 only asks for the required size.
    unsafe { GetLogicalProcessorInformation(std::ptr::null_mut(), &mut bytes) };
    let mut entries = vec![ProcessorInfo { mask: 0, relationship: 0, detail: [0; 2] }; bytes as usize / size];
    if entries.is_empty() {
        return None;
    }
    bytes = (entries.len() * size) as u32;
    // SAFETY: `entries` is writable for exactly `bytes` bytes.
    if unsafe { GetLogicalProcessorInformation(entries.as_mut_ptr(), &mut bytes) } == 0 {
        return None;
    }
    let cores = entries.iter().take(bytes as usize / size).filter(|e| e.relationship == RELATION_PROCESSOR_CORE).count();
    (cores > 0).then_some(cores)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::path::PathBuf;

    #[test]
    fn creation_flags() {
        assert_eq!(game_creation_flags(false), 0x0800_0000);
        assert_eq!(game_creation_flags(true), 0x0800_0080);
    }

    #[test]
    fn an_existing_choice_is_left_alone() {
        let sets = RefCell::new(0);
        let set = |_: &Path| { *sets.borrow_mut() += 1; Ok(()) };
        prefer_high_performance(Path::new("a"), |_| Ok(Some("GpuPreference=1;".into())), set).unwrap();
        assert_eq!(*sets.borrow(), 0);
        prefer_high_performance(Path::new("a"), |_| Ok(None), set).unwrap();
        assert_eq!(*sets.borrow(), 1);
        assert!(prefer_high_performance(Path::new("a"), |_| Err("no access".into()), set).is_err());
    }

    #[test]
    fn forgetting_only_removes_swifts_value() {
        let javas: Vec<PathBuf> = ["ours", "players", "none"].iter().map(PathBuf::from).collect();
        let cleared = RefCell::new(Vec::new());
        let n = forget_with(&javas,
            |j| Ok(match j.to_str() {
                Some("ours") => Some(GPU_HIGH_PERFORMANCE.into()),
                Some("players") => Some("GpuPreference=1;".into()),
                _ => None,
            }),
            |j| { cleared.borrow_mut().push(j.to_path_buf()); Ok(()) });
        assert_eq!(n, Ok(1));
        assert_eq!(cleared.into_inner(), vec![PathBuf::from("ours")]);
    }
}
