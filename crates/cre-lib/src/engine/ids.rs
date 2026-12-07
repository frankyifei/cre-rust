//! `NodeKey` ↔ `NodeId` conversions for the Blitz engine.
//!
//! These are the only places that turn a stored key back into an engine id (and
//! the reverse), so a replacement engine implements this file and nothing else
//! in the upper layers changes. The number of `into_engine` call sites is the
//! Phase 2 work list (`scripts/engine_seam_metrics.sh` counts it).
//!
//! The size, alignment and ordering assertions live here because this is the
//! only module allowed to name both types.

use super::NodeId;
use crate::NodeKey;

impl NodeKey {
    #[inline(always)]
    pub(crate) fn from_engine(id: NodeId) -> Self {
        Self::from_raw(id.as_u64())
    }

    #[inline(always)]
    pub(crate) fn into_engine(self) -> NodeId {
        NodeId::from_u64(self.as_raw())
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
