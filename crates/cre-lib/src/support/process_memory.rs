//! Process memory accounting and glibc arena trimming.
//!
//! A layout allocates and frees tens of megabytes; on a 256 MB device the
//! pages glibc keeps resident decide whether the next render fits at all.

/// Returns freed heap pages to the OS. Building a chunk's DOM/parley layout
/// allocates and frees tens of megabytes; glibc keeps those arenas resident,
/// which matters on a 256 MB device where the next page render can then OOM.
///
pub(crate) fn trim_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        // `CRE_NO_TRIM=1` isolates the cost of trimming on a device: glibc walks
        // every arena and madvises the free spans.
        static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *ENABLED.get_or_init(|| std::env::var_os("CRE_NO_TRIM").is_none()) {
            let profile = std::env::var_os("CRE_LAYOUT_PROFILE").is_some();
            let started = std::time::Instant::now();
            libc::malloc_trim(0);
            if profile {
                eprintln!(
                    "profile trim: {:.2}ms rss={}kB",
                    started.elapsed().as_secs_f64() * 1000.0,
                    resident_bytes().unwrap_or(0) / 1024
                );
            }
        }
    }
}

/// Resident set size in bytes, where the platform makes it cheap to read.
pub(crate) fn resident_bytes() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let pages: u64 = std::fs::read_to_string("/proc/self/statm")
            .ok()?
            .split_whitespace()
            .nth(1)?
            .parse()
            .ok()?;
        let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        let page_size = if page_size > 0 {
            page_size as u64
        } else {
            4096
        };
        Some(pages * page_size)
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}
