//! Conversions between the neutral node key and Blitz's `NodeId`.

use super::{NodeId, NodeKey};

pub(crate) trait NodeKeyEngine {
    fn from_engine(id: NodeId) -> NodeKey;
    fn into_engine(self) -> NodeId;
}

impl NodeKeyEngine for NodeKey {
    #[inline(always)]
    fn from_engine(id: NodeId) -> NodeKey {
        NodeKey::from_raw(id.as_u64())
    }

    #[inline(always)]
    fn into_engine(self) -> NodeId {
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
