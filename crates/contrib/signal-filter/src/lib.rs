//! Filters `signal-cli` JSON-RPC traffic so a program only sees and sends to
//! its configured chats.
//!
//! Signal delivers every message to each device linked to an account, so a
//! program reading `signal-cli` receives every chat the account belongs to.
//! This crate evaluates each JSON-RPC line in both directions:
//!
//! - [`classify`] classifies a line from `signal-cli`'s stdout as a response, a
//!   message from a [`ServedChats`] chat, a message from an unserved chat, or
//!   another notification.
//! - [`request::check`] validates an outbound JSON-RPC request against an
//!   allowlist of methods, parameters, and served chat targets.
//! - [`attachments`] resolves local file paths saved by `signal-cli` for a
//!   message.
//! - [`relay`] combines classification and attachment lookup into line-level
//!   actions for the `signal-filter` binary.
//!
//! The library performs no I/O and reads no environment variables.

pub mod attachments;
mod received;
pub mod relay;
pub mod request;
mod served;

pub use received::{Received, classify, envelope};
pub use served::{ChatKind, ChatOrigin, ServedChats, sender};
