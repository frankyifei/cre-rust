//! One memory policy for the whole open: probe the machine once, derive every
//! limit from one calibration table.
//!
//! Chunk size, the reserves, the image budget, the caches, the lazy-open
//! threshold and the worker count used to be constants and formulas spread over
//! `chunk.rs`, `lib.rs`, `layout.rs` and `render.rs`. They are all here now, so
//! recalibrating a 32-bit device (armv7: half-size pointers, and every byte of
//! DOM counts) is a change to [`THIRTY_TWO_BIT`] and nothing else, and
//! `(available memory, book size) -> plan` is testable without a device.
//!
//! [`MemoryPolicy`] is `Copy`: build it once when a document opens, then ask it.

use std::mem::size_of;

/// What the machine says about itself, probed once per open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryProbe {
    /// Bytes the kernel can still hand out, when the platform reports them.
    pub available: Option<usize>,
    /// Installed memory, where the platform reports it (diagnostics only).
    pub total: Option<u64>,
    pub pointer_bytes: usize,
    pub cores: usize,
}

impl MemoryProbe {
    pub fn detect() -> Self {
        Self {
            available: memory_available_detail().map(|(bytes, _)| bytes as usize),
            total: memory_total_bytes(),
            pointer_bytes: size_of::<usize>(),
            cores: std::thread::available_parallelism()
                .map(|count| count.get())
                .unwrap_or(1),
        }
    }

    /// A probe with only the figure the planner needs; the rest is host
    /// defaults, so callers that only plan chunks do not have to pay for a
    /// `/proc/meminfo` parse.
    pub fn with_available(available: Option<usize>) -> Self {
        Self {
            available,
            total: None,
            pointer_bytes: size_of::<usize>(),
            cores: 1,
        }
    }
}

/// Every number that depends on the device, in one place.
///
/// Two columns: [`WIDE`] for 64-bit hosts and [`THIRTY_TWO_BIT`] for armv7. They
/// are equal today *on purpose* - the 32-bit column is where measured device
/// numbers go (`heap_probe` on the Kindle), not guesses. Changing a value here
/// changes chunking, reserves, caches and worker counts together, so a
/// recalibration cannot miss a copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Calibration {
    /// Resident cost of a whole-book layout, per byte of generated HTML. Used
    /// to size chunks (errs towards smaller chunks).
    pub layout_bytes_per_html_byte: usize,
    /// Measured cost of a chunk-sized layout, per byte of HTML. Used by the
    /// low-memory check and the worker estimate.
    pub chunk_dom_bytes_per_html_byte: usize,
    pub chunk_min_bytes: usize,
    pub chunk_max_bytes: usize,
    /// Memory kept free for KOReader's own work and the page bitmap.
    pub reserve_bytes: usize,
    /// Reserve floor on a small device, and the divisor of the free memory
    /// used to scale it.
    pub reserve_floor_bytes: usize,
    pub reserve_divisor: usize,
    /// Below this much free memory the image budget is a third of the layout
    /// budget instead of three fifths: a chunk activation has to fit next to
    /// the reader UI and the page cache.
    pub image_small_device_below: usize,
    pub image_share_small: (usize, usize),
    pub image_share_large: (usize, usize),
    pub page_image_cache_capacity: usize,
    pub image_raster_cache_bytes: usize,
    pub lazy_open_threshold_bytes: usize,
    pub layout_worker_cap: usize,
}

/// 64-bit column (desktop, and any armv8 device).
pub const WIDE: Calibration = Calibration {
    layout_bytes_per_html_byte: 128,
    chunk_dom_bytes_per_html_byte: 64,
    chunk_min_bytes: 64 * 1024,
    chunk_max_bytes: 128 * 1024,
    reserve_bytes: 24 * 1024 * 1024,
    reserve_floor_bytes: 8 * 1024 * 1024,
    reserve_divisor: 8,
    image_small_device_below: 128 * 1024 * 1024,
    image_share_small: (1, 3),
    image_share_large: (3, 5),
    page_image_cache_capacity: 2,
    image_raster_cache_bytes: 8 * 1024 * 1024,
    lazy_open_threshold_bytes: 3 * 1024 * 1024,
    layout_worker_cap: 4,
};

/// 32-bit column (armv7 Kindle).
///
/// Pointers are half the size, so a DOM node costs less; the device also has
/// far less memory. Until the numbers are measured on a Kindle these are the
/// wide-device values, which is the safe direction for chunking.
pub const THIRTY_TWO_BIT: Calibration = Calibration {
    layout_bytes_per_html_byte: 128,
    chunk_dom_bytes_per_html_byte: 64,
    chunk_min_bytes: 64 * 1024,
    chunk_max_bytes: 128 * 1024,
    reserve_bytes: 24 * 1024 * 1024,
    reserve_floor_bytes: 8 * 1024 * 1024,
    reserve_divisor: 8,
    image_small_device_below: 128 * 1024 * 1024,
    image_share_small: (1, 3),
    image_share_large: (3, 5),
    page_image_cache_capacity: 2,
    image_raster_cache_bytes: 8 * 1024 * 1024,
    lazy_open_threshold_bytes: 3 * 1024 * 1024,
    layout_worker_cap: 4,
};

/// The policy: a probe plus the calibration its pointer width selects.
#[derive(Clone, Copy, Debug)]
pub struct MemoryPolicy {
    probe: MemoryProbe,
    calibration: &'static Calibration,
}

impl MemoryPolicy {
    pub fn new(probe: MemoryProbe) -> Self {
        let calibration = if probe.pointer_bytes <= 4 {
            &THIRTY_TWO_BIT
        } else {
            &WIDE
        };
        Self { probe, calibration }
    }

    pub fn detect() -> Self {
        Self::new(MemoryProbe::detect())
    }

    /// For callers that only know how much memory is free.
    pub fn with_available(available: Option<usize>) -> Self {
        Self::new(MemoryProbe::with_available(available))
    }

    pub fn probe(&self) -> MemoryProbe {
        self.probe
    }

    pub fn calibration(&self) -> &'static Calibration {
        self.calibration
    }

    pub fn available(&self) -> Option<usize> {
        self.probe.available
    }

    /// Reserve the low-memory check assumes: an eighth of the free memory,
    /// floored at 8 MB on a small device and capped at the table's reserve.
    pub fn layout_reserve(&self) -> usize {
        let Some(available) = self.probe.available else {
            return self.calibration.reserve_bytes;
        };
        (available / self.calibration.reserve_divisor).clamp(
            self.calibration.reserve_floor_bytes,
            self.calibration.reserve_bytes,
        )
    }

    /// The full reserve the chunk planner subtracts before sizing a chunk.
    pub fn budget_reserve(&self) -> usize {
        self.calibration.reserve_bytes
    }

    /// Resident budget for one layout pass, or `None` without a memory figure.
    pub fn chunk_budget(&self) -> Option<usize> {
        let available = self.probe.available?;
        Some(
            available
                .saturating_sub(self.calibration.reserve_bytes)
                .min(available / 2)
                .max(
                    self.calibration.chunk_min_bytes * self.calibration.layout_bytes_per_html_byte,
                ),
        )
    }

    /// Text bytes one chunk may hold, and the decoded-image budget beside it.
    pub fn chunk_budgets(&self) -> (usize, Option<usize>, usize) {
        let Some(budget) = self.chunk_budget() else {
            return (usize::MAX, None, usize::MAX);
        };
        let text = (budget / self.calibration.layout_bytes_per_html_byte).clamp(
            self.calibration.chunk_min_bytes,
            self.calibration.chunk_max_bytes,
        );
        let share = if self.probe.available.unwrap_or(0) < self.calibration.image_small_device_below
        {
            self.calibration.image_share_small
        } else {
            self.calibration.image_share_large
        };
        let images = (budget * share.0) / share.1;
        (text, Some(images), budget)
    }

    /// Chunk size for `total_html` bytes: `usize::MAX` means "lay it all out at
    /// once", which is what a book that fits gets (page numbers then match
    /// crengine and reading never relayouts).
    pub fn plan_chunk_bytes(&self, total_html: usize) -> usize {
        let Some(budget) = self.chunk_budget() else {
            // No memory information: trust the device rather than degrading the
            // layout for everyone.
            return usize::MAX;
        };
        let max_html = budget / self.calibration.layout_bytes_per_html_byte;
        if total_html <= max_html {
            return usize::MAX;
        }
        max_html.clamp(
            self.calibration.chunk_min_bytes,
            self.calibration.chunk_max_bytes,
        )
    }

    pub fn chunk_dom_bytes_per_html_byte(&self) -> usize {
        self.calibration.chunk_dom_bytes_per_html_byte
    }

    pub fn page_image_cache_capacity(&self) -> usize {
        self.calibration.page_image_cache_capacity
    }

    pub fn image_raster_cache_bytes(&self) -> usize {
        self.calibration.image_raster_cache_bytes
    }

    pub fn lazy_open_threshold(&self) -> usize {
        self.calibration.lazy_open_threshold_bytes
    }

    /// Resident-set ceiling for the parallel layout pass: the chunk planner
    /// sizes a chunk to fit in `available - reserve`, so several at once must
    /// not spend the reserve KOReader keeps.
    pub fn layout_gate_limit(&self) -> Option<u64> {
        self.probe
            .available
            .map(|bytes| bytes.saturating_sub(self.calibration.reserve_bytes) as u64)
    }

    /// How many chunk layouts may run at once.
    ///
    /// One chunk costs about `chunk_dom_bytes_per_html_byte` per byte of its
    /// HTML, and the pass holds that many DOMs at once, so the count is bounded
    /// by the free memory and by the table's worker cap (past that the pass is
    /// memory-bound, not core-bound).
    pub fn layout_workers(
        &self,
        remaining: usize,
        largest_html: usize,
        rss_before: Option<u64>,
        rss_after: Option<u64>,
    ) -> usize {
        if self.probe.cores < 2 || remaining < 1 {
            return 1;
        }
        let (Some(available), Some(rss_after)) = (self.probe.available, rss_after) else {
            return 1;
        };
        let usable = available.saturating_sub(self.calibration.reserve_bytes);
        let estimated = largest_html.saturating_mul(self.calibration.chunk_dom_bytes_per_html_byte);
        let observed = rss_after.saturating_sub(rss_before.unwrap_or(rss_after)) as usize;
        let per_chunk = estimated.max(observed).max(1);
        let headroom = usable.saturating_sub(rss_after as usize);
        (headroom / per_chunk).clamp(1, self.probe.cores.min(self.calibration.layout_worker_cap))
    }
}

/// Installed memory, where the platform reports it (diagnostics only).
pub fn memory_total_bytes() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let info = std::fs::read_to_string("/proc/meminfo").ok()?;
        info.lines()
            .find(|line| line.starts_with("MemTotal:"))
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|value| value.parse::<u64>().ok())
            .map(|kb| kb.saturating_mul(1024))
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// Free memory and where the figure came from, for the diagnostics page.
pub fn memory_available_detail() -> Option<(u64, &'static str)> {
    // Testing knob: pretend the device only has this much memory, so the
    // chunk planner can be exercised on a desktop.
    if let Ok(value) = std::env::var("CRE_AVAILABLE_MB")
        && let Ok(mb) = value.trim().parse::<u64>()
        && mb > 0
    {
        return Some((mb.saturating_mul(1024 * 1024), "CRE_AVAILABLE_MB"));
    }
    #[cfg(target_os = "linux")]
    {
        let info = std::fs::read_to_string("/proc/meminfo").ok()?;
        let field = |key: &str| -> Option<u64> {
            info.lines()
                .find(|line| line.starts_with(key))
                .and_then(|line| line.split_whitespace().nth(1))
                .and_then(|value| value.parse::<u64>().ok())
        };
        // MemAvailable exists since Linux 3.14; the Kindle PW2 runs 3.0, so
        // fall back to the classic free+buffers+cached estimate there.
        if let Some(available) = field("MemAvailable:") {
            return Some((available.saturating_mul(1024), "MemAvailable"));
        }
        let free = field("MemFree:")?;
        let buffers = field("Buffers:").unwrap_or(0);
        let cached = field("Cached:").unwrap_or(0);
        return Some((
            (free + buffers + cached).saturating_mul(1024),
            "MemFree+Buffers+Cached",
        ));
    }
    #[allow(unreachable_code)]
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: usize = 1024 * 1024;

    fn policy(available_mb: usize) -> MemoryPolicy {
        MemoryPolicy::with_available(Some(available_mb * MB))
    }

    #[test]
    fn the_pointer_width_selects_the_calibration() {
        let wide = MemoryPolicy::new(MemoryProbe {
            available: Some(80 * MB),
            total: None,
            pointer_bytes: 8,
            cores: 2,
        });
        assert_eq!(wide.calibration(), &WIDE);
        let narrow = MemoryPolicy::new(MemoryProbe {
            available: Some(80 * MB),
            total: None,
            pointer_bytes: 4,
            cores: 2,
        });
        assert_eq!(narrow.calibration(), &THIRTY_TWO_BIT);
    }

    #[test]
    fn a_small_novel_lays_out_in_one_pass() {
        // PW2 with the framework stopped: ~80 MB free, a 250 kB novel.
        assert_eq!(policy(80).plan_chunk_bytes(250 * 1024), usize::MAX);
        // ... but a 6 MB book does not fit.
        let plan = policy(80).plan_chunk_bytes(6 * MB);
        assert!(plan <= 128 * 1024, "got {plan}");
        assert!(plan >= 64 * 1024, "got {plan}");
    }

    #[test]
    fn no_memory_figure_means_the_whole_book() {
        let unknown = MemoryPolicy::with_available(None);
        assert_eq!(unknown.plan_chunk_bytes(100 * MB), usize::MAX);
        assert_eq!(unknown.chunk_budgets(), (usize::MAX, None, usize::MAX));
        assert_eq!(unknown.layout_gate_limit(), None);
        assert_eq!(unknown.layout_workers(4, 128 * 1024, None, None), 1);
    }

    #[test]
    fn the_layout_reserve_is_scaled_and_floored() {
        assert_eq!(
            policy(38).layout_reserve(),
            8 * MB,
            "floor on a small device"
        );
        assert_eq!(policy(400).layout_reserve(), 24 * MB, "capped by the table");
        // The chunk planner keeps its own, unscaled reserve.
        assert_eq!(policy(400).budget_reserve(), 24 * MB);
    }

    #[test]
    fn the_image_budget_shrinks_on_a_small_device() {
        let small = policy(64).chunk_budgets().1.unwrap();
        let large = policy(512).chunk_budgets().1.unwrap();
        let small_budget = policy(64).chunk_budget().unwrap();
        let large_budget = policy(512).chunk_budget().unwrap();
        assert_eq!(small, small_budget / 3);
        assert_eq!(large, large_budget * 3 / 5);
    }

    #[test]
    fn the_caches_and_thresholds_come_from_the_table() {
        let wide = policy(80);
        assert_eq!(
            wide.page_image_cache_capacity(),
            WIDE.page_image_cache_capacity
        );
        assert_eq!(
            wide.image_raster_cache_bytes(),
            WIDE.image_raster_cache_bytes
        );
        assert_eq!(wide.lazy_open_threshold(), WIDE.lazy_open_threshold_bytes);
        assert_eq!(
            wide.chunk_dom_bytes_per_html_byte(),
            WIDE.chunk_dom_bytes_per_html_byte
        );
    }

    #[test]
    fn the_worker_count_follows_free_memory_and_the_cap() {
        let probe = MemoryProbe {
            available: Some(400 * MB),
            total: None,
            pointer_bytes: 8,
            cores: 8,
        };
        let wide = MemoryPolicy::new(probe);
        // 128 kB chunk at 64 B/B = 8 MB; 400 - 24 MB reserve leaves plenty.
        assert_eq!(
            wide.layout_workers(16, 128 * 1024, Some(60 * MB as u64), Some(68 * MB as u64)),
            WIDE.layout_worker_cap,
            "capped by the table, not by the cores"
        );
        // Two cores is the floor for running more than one.
        let single = MemoryPolicy::new(MemoryProbe { cores: 1, ..probe });
        assert_eq!(
            single.layout_workers(16, 128 * 1024, Some(60 * MB as u64), Some(68 * MB as u64)),
            1
        );
        // Almost no headroom: one chunk at a time.
        let tight = MemoryPolicy::new(MemoryProbe {
            available: Some(40 * MB),
            ..probe
        });
        assert_eq!(
            tight.layout_workers(16, 128 * 1024, Some(30 * MB as u64), Some(39 * MB as u64)),
            1
        );
    }
}
