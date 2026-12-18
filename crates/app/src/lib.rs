//! The Overcoil application core: everything the app does except drawing.
//!
//! A native shell sends [`core::Action`]s to an [`core::AppCore`] and reads the [`core::State`]
//! snapshot it emits after each one. The snapshot holds the view models of the menu, the decision
//! window, a run's result window, the Secrets, Commands and Connections windows and setup's
//! window, every user-visible string, and the inert [`document::Document`] trees that command
//! Markdown and captured output are rendered into. A shell holds no state beyond scroll positions, window geometry and focus,
//! no business logic, no protocol access and no strings of its own.
//!
//! The runtime is reached through [`client::ProtocolClient`], and human decisions leave through
//! [`core::ApprovalChannel`]. Both are traits, so the whole core builds and its tests run on Linux
//! with fakes behind them; the platform adapters implement them with the operating system's own
//! mechanisms. No macOS API reaches this library.
//!
//! [`background`] holds the steps on the runtime helper's background item a shell performs on the
//! core's behalf, over a trait the macOS adapter implements. [`hosts`] adds Overcoil's server to
//! an agent host's configuration and reads whether a host is on this Mac, and [`installer`] runs a
//! host's official installer when it isn't.
//!
//! [`installation`] makes sure, at every launch of an installed copy, of what `install.sh` adds
//! beside the bundle: the command-line tool's link and the registration with Launch Services.
//!
//! [`fix_with`] reads which agents and which terminal Fix with can hand a failed run to, through
//! a trait with a fake for tests, and plans what a press starts.
//!
//! [`programs`] starts every program the app runs itself, each with its responsibility
//! disclaimed, so Overcoil's Full Disk Access reaches none of them.
//!
//! [`approval`] is the approval-channel client, and `overcoil-approve` is the debug-build-only
//! executable that drives it without a window. [`bindings`] is the surface the native shells
//! are generated from: the view models, the actions and the document model carry the derives,
//! and the scaffolding below is what a shell's generated code links against.
#![forbid(unsafe_code)]

uniffi::setup_scaffolding!();

pub mod approval;
pub mod background;
pub mod bindings;
pub mod client;
pub mod copies;
pub mod core;
pub mod document;
pub mod fix_with;
pub mod hosts;
pub mod installation;
pub mod installer;
pub mod moving;
pub mod programs;
pub mod stream_deck;
pub mod updating;
