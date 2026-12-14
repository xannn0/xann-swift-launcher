//! Hardware-aware memory recommendations and conservative JVM arguments.
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::fs;
#[cfg(target_os = "macos")]
use std::process::Command;

const GIB: u64 = 1024 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryInfo {
    pub total_bytes: u64,
    pub available_bytes: u64,
}

impl MemoryInfo {
    pub fn total_gb(self) -> f64 {
        self.total_bytes as f64 / GIB as f64
    }

    pub fn available_gb(self) -> f64 {
        self.available_bytes as f64 / GIB as f64
    }
}

/// Detect physical memory and memory currently available to applications.
pub fn detect_memory() -> Option<MemoryInfo> {
    #[cfg(target_os = "windows")]
    {
        #[repr(C)]
        struct MemoryStatusEx {
            length: u32,
            memory_load: u32,
            total_phys: u64,
            avail_phys: u64,
            total_page: u64,
            avail_page: u64,
            total_virtual: u64,
            avail_virtual: u64,
            avail_ext: u64,
        }

        #[link(name = "kernel32")]
        extern "system" {
            fn GlobalMemoryStatusEx(buffer: *mut MemoryStatusEx) -> i32;
        }

        let mut status = MemoryStatusEx {
            length: std::mem::size_of::<MemoryStatusEx>() as u32,
            memory_load: 0,
            total_phys: 0,
            avail_phys: 0,
            total_page: 0,
            avail_page: 0,
            total_virtual: 0,
            avail_virtual: 0,
            avail_ext: 0,
        };
        // SAFETY: status is a correctly sized, initialized MEMORYSTATUSEX.
        if unsafe { GlobalMemoryStatusEx(&mut status) } != 0
            && status.total_phys > 0
            && status.avail_phys > 0
        {
            return Some(MemoryInfo {
                total_bytes: status.total_phys,
                available_bytes: status.avail_phys.min(status.total_phys),
            });
        }
        return None;
    }

    #[cfg(target_os = "linux")]
    {
        let contents = fs::read_to_string("/proc/meminfo").ok()?;
        let value_kib = |key: &str| -> Option<u64> {
            contents.lines().find_map(|line| {
                let rest = line.strip_prefix(key)?;
                rest.split_whitespace().next()?.parse::<u64>().ok()
            })
        };
        let total_kib = value_kib("MemTotal:")?;
        let available_kib = value_kib("MemAvailable:")
            .or_else(|| Some(value_kib("MemFree:")? + value_kib("Buffers:")? + value_kib("Cached:")?))?;
        if total_kib == 0 {
            return None;
        }
        return Some(MemoryInfo {
            total_bytes: total_kib.saturating_mul(1024),
            available_bytes: available_kib.min(total_kib).saturating_mul(1024),
        });
    }

    #[cfg(target_os = "macos")]
    {
        let total_output = Command::new("sysctl").args(["-n", "hw.memsize"]).output().ok()?;
        let total_bytes = String::from_utf8_lossy(&total_output.stdout).trim().parse::<u64>().ok()?;
        let vm_output = Command::new("vm_stat").output().ok()?;
        let vm_text = String::from_utf8_lossy(&vm_output.stdout);
        let first_line = vm_text.lines().next()?;
        let page_size = first_line.split("page size of").nth(1)?
            .split_whitespace().next()?.parse::<u64>().ok()?;
        let pages = |label: &str| -> u64 {
            vm_text.lines().find_map(|line| {
                let rest = line.trim().strip_prefix(label)?;
                rest.trim().trim_end_matches('.').parse::<u64>().ok()
            }).unwrap_or(0)
        };
        let available_pages = pages("Pages free:") + pages("Pages inactive:") + pages("Pages speculative:");
        let available_bytes = available_pages.saturating_mul(page_size).min(total_bytes);
        if total_bytes == 0 || available_bytes == 0 {
            return None;
        }
        return Some(MemoryInfo { total_bytes, available_bytes });
    }

    #[allow(unreachable_code)]
    None
}

/// Heap size from installed RAM alone. The cutoffs sit below 8, 16 and 32 GB because the
/// operating system reports a little less than what is installed (an 8 GB PC shows about 7.8).
pub fn baseline_ram_gb(total_gb: f64) -> u32 {
    if total_gb >= 31.0 {
        6
    } else if total_gb >= 15.0 {
        4
    } else if total_gb >= 7.0 {
        3
    } else {
        2
    }
}

/// Choose a modest heap based on both installed and currently available RAM.
/// Keep at least 1 GiB clear for the OS on smaller systems and 2 GiB on larger systems.
pub fn recommended_ram_gb(memory: MemoryInfo) -> u32 {
    let total_gb = memory.total_gb();
    let available_gb = memory.available_gb();
    let baseline = baseline_ram_gb(total_gb);
    let reserve_gb = if total_gb < 7.0 { 1.0 } else { 2.0 };
    let available_budget = (available_gb - reserve_gb).floor().max(2.0) as u32;
    baseline.min(available_budget).clamp(2, 8)
}

/// Conservative JVM settings: let Java grow the heap instead of committing the full
/// maximum at startup, and avoid obscure or version-sensitive GC tuning flags.
pub fn jvm_arguments(ram_gb: u32) -> Vec<String> {
    vec![
        "-Xms512M".to_string(),
        format!("-Xmx{}G", ram_gb.clamp(2, 8)),
        "-XX:+UseG1GC".to_string(),
        "-XX:MaxGCPauseMillis=100".to_string(),
        "-XX:+ParallelRefProcEnabled".to_string(),
    ]
}

/// Number of logical CPU threads visible to this process.
pub fn logical_cpu_threads() -> usize {
    std::thread::available_parallelism().map(|count| count.get()).unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recommendation_respects_total_and_available_memory() {
        let roomy_8gb = MemoryInfo { total_bytes: 8 * GIB, available_bytes: 7 * GIB };
        let busy_8gb = MemoryInfo { total_bytes: 8 * GIB, available_bytes: 3 * GIB };
        let roomy_32gb = MemoryInfo { total_bytes: 32 * GIB, available_bytes: 24 * GIB };
        assert_eq!(recommended_ram_gb(roomy_8gb), 3);
        assert_eq!(recommended_ram_gb(busy_8gb), 2);
        assert_eq!(recommended_ram_gb(roomy_32gb), 6);
    }

    #[test]
    fn slightly_less_than_installed_ram_still_counts() {
        assert_eq!(baseline_ram_gb(7.8), 3);
        assert_eq!(baseline_ram_gb(15.8), 4);
        assert_eq!(baseline_ram_gb(31.8), 6);
        assert_eq!(baseline_ram_gb(5.8), 2);
    }

    #[test]
    fn jvm_arguments_keep_initial_heap_smaller_than_maximum() {
        let args = jvm_arguments(4);
        assert!(args.contains(&"-Xms512M".to_string()));
        assert!(args.contains(&"-Xmx4G".to_string()));
        assert!(args.contains(&"-XX:+UseG1GC".to_string()));
    }
}
