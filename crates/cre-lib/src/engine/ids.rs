//! `NodeKey`: the reader's engine-neutral identity for a DOM node, and the
//! conversions to Blitz's `NodeId`.
//!
//! The line table, the page index, the visible-navigation set and the XPointer
//! text maps store `NodeKey` instead of the engine's id, so a replacement engine
//! changes this file and nothing that sorts, hashes or compares keys.
//!
//! It is `#[repr(transparent)]` over the same `u64` as `NodeId`, with the same
//! ordering (slot index first, version second) and the same `Hash`, so sorting a
//! chunk's line table and hashing a node set behave exactly as before.
//!
//! The type lives in `engine/` rather than in a separate `model/` module: adding
//! a root module would break the deslop wide-directory gate, and putting it in
//! `support` makes `engine` depend on `support` while `support` already depends
//! on `engine` (a module cycle deslop rejects). Keeping the definition beside its
//! only conversions is the one placement with no back-edge; a future crate split
//! (deferred, D2) moves it to the engine-api crate with the traits.

use std::cmp::Ordering;

use super::NodeId;

#[repr(transparent)]
#[derive(Clone, Copy, Default, Eq, Hash, PartialEq)]
pub(crate) struct NodeKey(u64);

impl NodeKey {
    #[inline(always)]
    pub(crate) const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    #[inline(always)]
    pub(crate) fn from_engine(id: NodeId) -> Self {
        Self::from_raw(id.as_u64())
    }

    #[inline(always)]
    pub(crate) const fn as_raw(self) -> u64 {
        self.0
    }

    #[inline(always)]
    pub(crate) fn into_engine(self) -> NodeId {
        NodeId::from_u64(self.as_raw())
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

// C4: the stored structures must not grow or shift alignment.
const _: () = assert!(
    core::mem::size_of::<NodeKey>() == core::mem::size_of::<NodeId>()
        && core::mem::align_of::<NodeKey>() == core::mem::align_of::<NodeId>()
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_key_round_trips_and_orders_like_node_id() {
        let raw_values = [
            0u64,
            1,
            2,
            0xFFFF,
            1 << 32,
            (1 << 32) | 1,
            (7 << 32) | 3,
            u64::MAX,
        ];
        for left in raw_values {
            let key = NodeKey::from_engine(NodeId::from_u64(left));
            assert_eq!(key.into_engine().as_u64(), left);
            for right in raw_values {
                let engine_left = NodeId::from_u64(left);
                let engine_right = NodeId::from_u64(right);
                let key_left = NodeKey::from_engine(engine_left);
                let key_right = NodeKey::from_engine(engine_right);
                assert_eq!(key_left.cmp(&key_right), engine_left.cmp(&engine_right));
            }
        }
    }
}
