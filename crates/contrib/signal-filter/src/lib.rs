//! Pass only the chats a program serves between it and `signal-cli`.
//!
//! Signal delivers every message to each device linked to an account, so a
//! program reading `signal-cli` receives every chat the account is in.
//! This crate decides, line by line, what such a program may see and send:
//!
//! - [`classify`] sorts a line `signal-cli` wrote on stdout into a response, a
//!   message from a [`ServedChats`] chat, a message from another chat, or
//!   anything else.
//! - [`request::check`] decides whether a JSON-RPC request may reach
//!   `signal-cli`: a known method, known parameters, and only served chats as
//!   targets.
//! - [`attachments`] finds the files `signal-cli` saved for a message.
//! - [`relay`] combines these into what the `signal-filter` binary does with
//!   each line.
//!
//! The library reads no environment, touches no file, and writes nothing.

pub mod attachments;
mod received;
pub mod relay;
pub mod request;
mod served;

pub use received::{Received, classify, envelope};
pub use served::{ChatKind, ChatOrigin, ServedChats, sender};
