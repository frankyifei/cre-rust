//! The layout-engine port (Phase 5).
//!
//! Upper layers reach the engine only through [`LayoutEngine`] and its
//! [`ActiveEngine`] selection. The trait is still small: Phase 5 moves the
//! creation, painting and measurement entry points here one at a time, and
//! each method body is moved unchanged so the golden master proves behaviour
//! is preserved.
//!
//! Type selection is a Cargo feature (`engine-blitz`, on by default). A feature
//! only chooses one engine; the guard below makes a build with none fail
//! instead of silently compiling nothing.

pub(crate) trait LayoutEngine {
    /// The laid-out document type the upper layers hold in `ActiveChunk`.
    type Doc;

    /// Runs the engine's message/layout stabilization loop after parsing.
    ///
    /// Blitz reports pending layout work (images, fonts, generated content)
    /// through `handle_messages`; re-resolving until messages stop is what
    /// makes the first paint exact.
    fn settle(doc: &mut Self::Doc);
}

#[cfg(not(feature = "engine-blitz"))]
compile_error!("exactly one engine feature must be enabled: engine-blitz");
