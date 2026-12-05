# FFI safety invariants

`cre-lua` is the only crate KOReader calls. Every other crate in the workspace
is internal to the module, so the compatibility boundary is the set of
`extern "C-unwind"` functions in `crates/cre-lua/src/lib.rs` and the Lua-visible
behaviour they implement. Container and engine internals may be refactored
freely as long as these entry points keep their names, arities and results.

LuaJIT is C code built around `setjmp`/`longjmp`. Both directions of the
boundary are dangerous: a Rust panic unwinding through a LuaJIT frame is
undefined behaviour, and a Lua `error()` longjmping over Rust frames skips
destructors. The invariants below are the contract that keeps that boundary
sound. They correspond to R1–R3 in [`REVIEW.md`](REVIEW.md).

## 1. Panic policy

Every entry point body must run inside `catch_unwind(AssertUnwindSafe(...))`.
On a caught panic the entry returns its neutral value (`0`, `false` or `nil`)
and must not touch the Lua stack afterwards.

At review time only about ten of the 159 entry points catch panics. The
migration in the refactor plan routes every entry through one shim so the
policy is enforced by construction rather than by review.

## 2. Userdata validation

Argument 1 of a document method must be a `Doc` userdata carrying the
`credocument` metatable. Validate it (`luaL_checkudata` / `luaL_testudata`, or
an equivalent metatable identity check) before casting the pointer.

At review time `doc_ref`, `doc_ref_mut`, `doc_lazy_ref`, `doc_mut` and
`doc_mut_synced` cast `lua_touserdata(1)` unconditionally, so a call such as
`getmetatable(doc).getPages(any_buffer)` can read a `Document` out of an
unrelated buffer (R2).

## 3. Borrow rules across callbacks

`doc_ref`/`doc_mut` hand out references tied to the userdata. A Lua callback
must never run while a `&mut Doc` is alive: the callback can call another
document method, which takes a second borrow of the same userdata (R3).

The safe pattern is: take the registry reference (or copy the value the
callback needs), end the borrow, run `lua_pcall`, then re-acquire the document.
`doc_load` currently violates this by holding `doc_mut` across the `OnLoad*`
callbacks.

## 4. `sync_layout` contract

`doc_ref` and `doc_mut_synced` apply the deferred relayout before returning;
`doc_mut` and `doc_lazy_ref` do not. Methods that read pages, text positions or
the page map must use the synced accessors. Methods that touch only metadata or
settings use the lazy ones, so applying a batch of settings costs one rebuild.

## 5. Stack discipline

Each entry point pushes exactly the values its Lua contract returns, pops every
transient value before returning (including on error paths), and never lets a
value of the wrong type sit where the next call expects a table or string.
`doc_get_stylesheets_matching_rulesets` was an example of a stack index bug
that made Lua longjmp over Rust frames (R4, fixed).

## 6. ABI and ownership

The entry points are `unsafe extern "C-unwind" fn` and are exported by name.
A release-build `nm` diff of exported symbols is part of the release check.
`Doc` is created by `new_doc_view`, owned by its userdata, and destroyed by the
`__gc` metamethod (`drop_in_place`); nothing else owns or frees it.

## 7. Verification

- `cargo test -p cre-lua` and the workspace test suite.
- A Lua smoke test that loads, renders, navigates, highlights and closes a
  document through the same entry points KOReader uses.
- Regression tests for a wrong-typed argument (returns `nil`, does not read
  memory) and for a callback that re-enters the document during `doc_load`.
- A symbol-list diff between release builds before shipping a Kindle module.
