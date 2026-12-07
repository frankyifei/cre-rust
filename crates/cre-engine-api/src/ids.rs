//! `NodeKey`: the engine-neutral identity for a DOM node.
//!
//! The line table, the page index, the visible-navigation set and the
//! XPointer text maps store `NodeKey` instead of an engine id, so a
//! replacement engine changes only its own adapter.
//!
//! It is `repr(transparent)` over a `u64` with the same ordering (slot index
//! first, version second) and `Hash` the Blitz `NodeId` had, so sorting a
//! chunk's line table and hashing a node set behave exactly as before. The
//! Blitz adapter asserts the size/alignment equality and the ordering
//! equivalence against `NodeId` in its own tests.

use std::cmp::Ordering;

#[repr(transparent)]
#[derive(Clone, Copy, Default, Eq, Hash, PartialEq)]
pub struct NodeKey(u64);

impl NodeKey {
    #[inline(always)]
    pub const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    #[inline(always)]
    pub const fn as_raw(self) -> u64 {
        self.0
    }
}

/// Matches `NodeId`'s order: slot index (low 32 bits) first, then version
/// (high 32 bits), which roughly follows node creation order.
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

// C4: the stored structures must not grow or shift alignment.
const _: () = assert!(
    core::mem::size_of::<NodeKey>() == core::mem::size_of::<u64>()
        && core::mem::align_of::<NodeKey>() == core::mem::align_of::<u64>()
);
