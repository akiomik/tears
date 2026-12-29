//! # Tears - TUI Elm Architecture Runtime System
//!
//! Tears is a TUI (Text User Interface) framework built on top of
//! [ratatui](https://ratatui.rs/). It is based on the Elm Architecture (TEA),
//! with reducer composition in the style of [The Composable
//! Architecture][tca] (TCA), and provides a clean and type-safe way to build
//! terminal applications using a functional, message-driven architecture.
//!
//! [tca]: https://github.com/pointfreeco/swift-composable-architecture
//!
//! ## Architecture
//!
//! The framework follows the Elm Architecture pattern:
//!
//! 1. **Model**: Your application state
//! 2. **Message**: Events that can change the state
//! 3. **Update**: Function that processes messages and updates the model
//! 4. **View**: Function that renders the UI based on the current model
//! 5. **Subscriptions**: External event sources (keyboard, timers, etc.)
//! 6. **Commands**: Asynchronous operations and runtime directives
//!
//! There are two ways to write such a program, over one execution path.
//! [`Application`] and its [`Runtime`] entry point are the facade: one type
//! holds the state and supplies `new`, `update`, `view`, `subscriptions` and
//! `instances`.
//! Under them is the [`reducer`] core, where [`Reducer`](reducer::Reducer)
//! is the state transition and a stack of composition combinators closes
//! into a [`Program`](reducer::Program). [`ProgramRuntime`] runs any
//! [`Program`](reducer::Program). [`Runtime`] and [`ProgramRuntime`] build
//! the same kernel and drive the same pass loop, so the choice changes how a
//! program is written and not how it is executed. The
//! [`reducer`](reducer#composing-reducers) module docs say which to choose.
//!
//! ## Core Components
//!
//! - [`Application`]: The main trait that defines your application
//! - [`Runtime`]: Manages the application lifecycle and event loop
//! - [`Command`]: Represents asynchronous side effects and runtime directives
//! - [`EffectCommand`]: The value every effect constructor returns, and the
//!   only one [`cancellable`](EffectCommand::cancellable) can be called on
//! - [`Subscription`]: Represents ongoing event sources, built from a
//!   [`SubscriptionSource`] implementation and identified by a
//!   [`SubscriptionId`]
//! - [`install_panic_hook`]: Restores the terminal if the application panics
//! - [`reducer::Reducer`]: A state transition, the subscriptions that state
//!   declares, and the instances it holds
//! - [`Instances`]: What [`Application::instances`] and
//!   [`reducer::Reducer::instances`] report the instances a state holds
//!   through
//! - [`reducer::Program`]: A reducer that can be run — it produces its
//!   initial state and renders
//! - [`ProgramRuntime`]: Runs any [`reducer::Program`]
//! - [`Exit`]: [`ProgramRuntime::run`]'s success type
//!
//! ## Example
//!
//! ```rust,no_run
//! use ratatui::Frame;
//! use tears::prelude::*;
//!
//! #[derive(Debug)]
//! enum Message { Increment }
//!
//! struct Counter { count: u32 }
//!
//! impl Application for Counter {
//!     type Message = Message;
//!     type Flags = ();
//!
//!     fn new(_flags: ()) -> (Self, Command<Message>) {
//!         (Counter { count: 0 }, Command::none())
//!     }
//!
//!     fn update(&mut self, msg: Message) -> Command<Message> {
//!         match msg {
//!             Message::Increment => {
//!                 self.count += 1;
//!                 Command::none()
//!             }
//!         }
//!     }
//!
//!     fn view(&self, frame: &mut Frame<'_>) {
//!         // Render UI
//!     }
//!
//!     fn subscriptions(&self) -> Vec<Subscription<Message>> {
//!         vec![]
//!     }
//!
//!     fn instances(&self, _out: &mut Instances<'_>) {}
//! }
//! ```
//!
//! ## Observability
//!
//! The runtime emits [`tracing`](https://docs.rs/tracing) events for its hot
//! paths — message batches, subscription updates, command spawns, renders, and
//! shutdown — under the `tears::runtime` and `tears::subscription` targets.
//! Events are inert unless a `tracing` subscriber is installed, so there is no
//! setup required to ignore them. To see them, install any subscriber (e.g.
//! `tracing_subscriber::fmt()`) before running the app.
//!
//! ## Optional Features
//!
//! ### WebSocket Support
//!
//! ```toml
//! [dependencies]
//! tears = { version = "0.11", features = ["ws", "native-tls"] }
//! ```
//!
//! Enables `subscription::websocket::WebSocket`. Requires a TLS feature for `wss://`:
//! `native-tls`, `rustls`, or `rustls-tls-webpki-roots`.
//!
//! ### HTTP Support
//!
//! ```toml
//! [dependencies]
//! tears = { version = "0.11", features = ["http"] }
//! ```
//!
//! Enables `subscription::http` with Query and Mutation support.

pub(crate) mod application;
pub(crate) mod cadence;
pub mod command;
// The reducer-first core (RFC 0014): what the production entry point runs.
// The module stays crate-private because its registries, lanes and
// accounting are the mechanism §10 calls informative rather than surface.
// Three of its types are public anyway, and only through the stage-3
// driver that scripts them: `WakeSource`, `Lane` and `GrantOutstanding`
// reach the outside as `tears::testing::*` and by no other path.
pub(crate) mod kernel;
pub(crate) mod noop_waker;
pub(crate) mod panic;
pub mod prelude;
pub mod reducer;
pub(crate) mod runtime;
mod structural_key;
pub mod subscription;
// `TestStore`'s single public path is `tears::testing::TestStore`: no
// crate-root re-export and no prelude membership, because a minimal skeleton
// app never names the type (RFC 0008 §3.3; docs/api-guidelines.md "Prelude
// Membership").
pub mod testing;

// Re-export commonly used types
pub use application::Application;
pub use command::core::Command;
// `Command`'s companion: every effect constructor returns one, so the type
// sits at the crate root beside its owner, under the companion rule in
// docs/api-guidelines.md "Root Promotion Criteria". It stays out of the
// prelude because skeleton code chains it without ever writing the name.
pub use command::effect_command::EffectCommand;
// Re-exported because implementing `SubscriptionSource::stream` requires
// writing this type out in the return position; see docs/api-guidelines.md
// "External Crate Re-exports".
pub use futures::stream::BoxStream;
pub use panic::install_panic_hook;
// `ProgramRuntime::run`'s success type, at the crate root beside the entry
// point that returns it (docs/api-guidelines.md, "Root Promotion Criteria"
// on companion types). Not in the prelude: the facade's `run` returns
// `Result<(), _>`, so a minimal skeleton never names it.
pub use reducer::exit::Exit;
// `Application::instances`'s parameter type, so every application names it:
// at the crate root as that trait's companion, and in the prelude because a
// skeleton writes it out (docs/api-guidelines.md, "Root Promotion Criteria"
// and "Prelude Membership").
pub use reducer::instances::Instances;
pub use runtime::{ProgramRuntime, Runtime};
// `RuntimeConfig` is `Runtime::with_config`'s companion type; re-exported at the
// crate root but deliberately *not* in the prelude, since a minimal skeleton app
// calling `Runtime::new` never names it (RFC 0007 §2.3, INV-C4).
pub use runtime::config::RuntimeConfig;
pub use subscription::core::{Subscription, SubscriptionId, SubscriptionSource};
// Bench-only re-export exposing the producer-gauge observer to
// `benches/gauge.rs`, which compiles as a separate crate and only sees the
// public API. `runtime` is `pub(crate)`, so without this re-export the bench
// could not name `LoadObserver` at all. Gated behind `bench-internals`, which
// is not part of the public API and carries no semver guarantees; do not
// enable it for normal builds. `kernel::bench_support` is the same pattern
// applied to the kernel's own internals.
// `GAUGE_EVENT_FIELDS` rides the same gate for `benches/kernel_load.rs`: its
// `LoadVisitor` matches the gauge schema by name, and reading the array back
// is what turns a rename from a silent under-count into a bench failure.
#[cfg(feature = "bench-internals")]
#[doc(hidden)]
pub use runtime::load::{GAUGE_EVENT_FIELDS, LoadObserver};
// Bench-only re-exports for the kernel load-acceptance re-derivation
// (RFC 0014 §13.5) and the reconciliation cost (§13.6). `kernel` is
// `pub(crate)`, so the `benches/` that use these — separate crates that see
// the public API only — could otherwise construct neither a kernel nor the
// bookkeeping whose walks they measure. Same gate, same guarantees (none) as `LoadObserver` above.
#[cfg(feature = "bench-internals")]
#[doc(hidden)]
pub use kernel::bench_support::{
    BenchKernel, CleanupLedgerScan, ReconcileProbe, RegistryScan, producer_quit,
};

// The 0.11.x → 0.12.0 migration guide, compiled only when collecting
// doctests, so every "after" snippet in it is checked against the API it
// tells callers to move to and the guide cannot rot silently. That check is
// only as real as the job that runs it: the `test` job passes explicit target
// flags, which suppress the implicit doctest run, so the `doctest` job in
// .github/workflows/ci.yml is what makes this load-bearing. `cfg(doctest)`
// keeps the item off the public module tree: the guide is a transitional
// artifact that should be deletable without touching the surface
// (docs/api-guidelines.md, "Root Promotion Criteria").
#[cfg(doctest)]
#[doc = include_str!("../docs/migrations/0.11-to-0.12.md")]
pub struct MigrationGuide0_12;

#[cfg(test)]
mod test_support;
