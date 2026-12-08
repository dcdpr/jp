//! Assemble the [`Thread`] for a provider request from the conversation stream,
//! attachments, and [`AssistantConfig`] system prompt and sections.

use jp_attachment::Attachment;
use jp_config::assistant::{
    AssistantConfig, instructions::InstructionsConfig, sections::SectionConfig,
};
use jp_conversation::{
    ConversationStream,
    thread::{Thread, ThreadBuilder},
};

use crate::error::Result;

/// Build the sorted list of system prompt sections from assistant config.
///
/// Used by both [`build_thread`] and [`LlmInquiryBackend`] construction to
/// ensure the inquiry backend sees the same sections as the main thread.
///
/// [`LlmInquiryBackend`]: crate::cmd::query::tool::inquiry::LlmInquiryBackend
pub(super) fn build_sections(assistant: &AssistantConfig) -> Vec<SectionConfig> {
    let mut sections: Vec<_> = assistant.system_prompt_sections.clone();
    sections.extend(
        assistant
            .instructions
            .iter()
            .map(InstructionsConfig::to_section),
    );

    sections.sort_by_key(|s| s.position);
    sections
}

pub(super) fn build_thread(
    events: ConversationStream,
    attachments: Vec<Attachment>,
    assistant: &AssistantConfig,
) -> Result<Thread> {
    let sections = build_sections(assistant);

    let mut thread_builder = ThreadBuilder::default()
        .with_sections(sections)
        .with_attachments(attachments)
        .with_events(events);

    if let Some(system_prompt) = assistant.system_prompt.clone() {
        thread_builder = thread_builder.with_system_prompt(system_prompt);
    }

    Ok(thread_builder.build()?)
}

#[cfg(test)]
#[path = "thread_tests.rs"]
mod tests;
