//! Engine-neutral node identity.
//!
//! `NodeKey` is the reader's identity for a DOM node. The line table, the page
//! index, the visible-navigation set and the XPointer text maps store this
//! instead of the engine's `NodeId`, so a replacement engine changes the
//! conversions in `engine/` and nothing that sorts, hashes or compares keys.
//!
//! It is `#[repr(transparent)]` over the same `u64` as `NodeId`, with the same
//! ordering (slot index first, version second) and the same `Hash`, so sorting a
//! chunk's line table and hashing a node set behave exactly as before. The
//! conversions live in `engine/`; this module only knows the raw integer.
//!
//! The type lives here rather than in a new `model/` module because
//! `deslop-please` limits `src/` to 15 entries and the plan forbids allow
//! entries; `support` is the crate's shared, engine-free module.

use std::cmp::Ordering;

#[repr(transparent)]
#[derive(Clone, Copy, Default, Eq, Hash, PartialEq)]
pub(crate) struct NodeKey(u64);

impl NodeKey {
    /// The raw representation, for the engine conversions only.
    #[inline(always)]
    pub(crate) const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    /// The raw representation, for the engine conversions only.
    #[inline(always)]
    pub(crate) const fn as_raw(self) -> u64 {
        self.0
    }
}

/// Matches `NodeId`'s order: slot index (low 32 bits) first, then version (high
/// 32 bits), which roughly follows node creation order.
impl Ord for NodeKey {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        let parts = |raw: u64| (raw as u32, (raw >> 32) as u32);
        parts(self.0).cmp(&parts(other.0))
    }
}

impl PartialOrd for NodeKey {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl std::fmt::Debug for NodeKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "NodeKey({}v{})",
            self.0 as u32,
            (self.0 >> 32) as u32
        )
    }
}
