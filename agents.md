# GDS Agent & Maintainer Guidelines

## Core Philosophy: Quality, Gestalt & *Shì* (势)

**Coding is complex systems engineering—it demands a holistic grasp of the system rather than the mechanical assembly of isolated fragments.** Write code with architectural taste so every change moves GDS toward a cleaner, simpler whole instead of bolting on localized complexity to pass an immediate task. What we call "code quality" is **Quality** (*良质*) itself: perceived across facets as **Gestalt** (a whole greater than the sum of its parts), as ***Shì* (势)** (the relational configuration and tension among elements), and as **engineering art and aesthetics**.

Reject keyhole-style local patching:

- **Whole Before Part**: No struct, function, or module holds meaning in isolation; its meaning lives in its relationships with everything around it. Step back to perceive the surrounding topology and context before editing so new code grows naturally from the existing grain without bolted-on seams.
- **Shape Code Through Relationships**: Conceptually peer modules and dual operations should share symmetric structures and naming rhythms; subordinate details should recede beneath narrow interfaces; tightly coupled state and behavior belong together, while orthogonal concerns keep clear boundaries.
- **Use Aesthetic Intuition to Detect Imbalance**: Ugly, contorted code riddled with special cases and pass-through patches is rarely a mere stylistic blemish—it is an alarm that a local change has broken the system's Gestalt and *Shì*. When a new requirement feels awkward to force in, never jam it in just to minimize a local diff; return to the whole-system view, realign conceptual boundaries, and implement cleanly within the reshaped design.

## Engineering & Runtime Invariants

- Do not modify root `README.md` unless explicitly requested. Keep user-facing docs desktop-neutral (Linux + Wayland primary; do not center on internal NixOS/Niri setups).
- Verify changes with `just lint` and `just test` (uses `nix develop --impure --expr 'import ./shell.nix'`, or `./bin/mail/shell.nix` for Mail; avoid bare `nix develop`).
- **Type & module judgment**:
  - Model mutually exclusive phases as payload-bearing `enum`s with exhaustive `match` arms—never combine status tags with parallel `Option` or `bool` fields, and avoid multi-element anonymous tuples in internal or public state.
  - Parse boundary inputs once via safe slice/char combinators (`split_once`, `split_first`) into invariant-preserving types with structured `thiserror::Error` variants (never manual byte-index slicing or stringly error structs).
  - Expose grouped secondary APIs as borrow-isolated contextual accessors (no singleton `XxxExt` traits; submodule accessors never `Deref` back into the parent).
- **Task supervision**: Never retain a `task_manager::Owner` inside its own spawned worker, never call `Scope::shutdown().await` inside its own subtree, and never wrap a resource-draining supervisor in an outer `tokio::select!` that drops cleanup on cancellation (handle `cancel.cancelled()` inside the loop, then flush/reap).
- **`zgui` reactive runtime invariants**:
  - Allocate signals, `RenderEffect`s, and `on_cleanup_local` guards under their stable window or `Gds::with` `Owner`; drop `RefCell` borrows strictly before `RwSignal::set`/`update`, notices, or callbacks that may re-enter.
  - Never write unguarded `*slot = None` in `on_cleanup_local` (`Show`/`Branch` builds the incoming branch before running outgoing cleanup); key shared slot registrations by monotonic ID/generation.
  - Never return matching element types across conditional `AnyView` branches (`AnyView::rebuild` patches by `TypeId` and leaks omitted `style:*`/`attr:*`/`a11y:*`/empty `class`); use `zgui::view::Either`, `Show`, `AnyView::new(())`, and CSS classes.
- **Tests**: Assert observable contracts with deterministic synchronization (barriers/channels/yields, never `sleep`); never write change-detector tests on colors, CSS classes, static copy, or struct layouts; never commit scratch scripts.
