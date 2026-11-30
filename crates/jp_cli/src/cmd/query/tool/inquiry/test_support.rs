//! An inquiry backend that answers from a fixed table.

use std::collections::HashMap;

use jp_conversation::ConversationStream;
use jp_tool::Question;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::cmd::query::tool::inquiry::{InquiryBackend, InquiryError};

/// Test double that returns pre-configured answers keyed by inquiry ID.
pub(crate) struct MockInquiryBackend {
    answers: HashMap<String, Value>,
}

impl MockInquiryBackend {
    pub(crate) fn new(answers: HashMap<String, Value>) -> Self {
        Self { answers }
    }
}

#[expect(
    clippy::unused_async_trait_impl,
    reason = "a test double implements the async trait synchronously"
)]
impl InquiryBackend for MockInquiryBackend {
    async fn inquire(
        &self,
        _events: ConversationStream,
        inquiry_id: &str,
        _tool_name: &str,
        _question: &Question,
        _cancellation_token: CancellationToken,
    ) -> Result<Value, InquiryError> {
        self.answers
            .get(inquiry_id)
            .cloned()
            .ok_or_else(|| InquiryError::Other(format!("No mock answer for inquiry: {inquiry_id}")))
    }
}
