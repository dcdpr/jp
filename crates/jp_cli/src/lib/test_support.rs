//! Fixtures shared by `jp_cli`'s tests.

use std::time::Duration;

use chrono::{DateTime, Utc};
use jp_conversation::ConversationId;

/// A fixed conversation ID, distinct per `secs`.
///
/// The ID encodes the Unix epoch plus `secs`, so a larger `secs` sorts as a
/// newer conversation.
pub(crate) fn make_id(secs: u64) -> ConversationId {
    ConversationId::try_from(DateTime::<Utc>::UNIX_EPOCH + Duration::from_secs(secs)).unwrap()
}
