//! See [`Thread`].

use jp_config::assistant::sections::SectionConfig;
use jp_content::Resource;
use quick_xml::se::TextFormat;
use serde::Serialize;
use tracing::trace;

use crate::{
    ConversationStream,
    error::{Error, Result},
};

/// A builder for creating a Thread with events.
#[derive(Debug, Clone, Default)]
pub struct ThreadBuilder {
    /// See [`Thread::system_prompt`].
    pub system_prompt: Option<String>,

    /// See [`Thread::sections`].
    pub sections: Vec<SectionConfig>,

    /// See [`Thread::events`].
    pub events: Option<ConversationStream>,
}

impl ThreadBuilder {
    /// Creates a new builder with the given initial configuration.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            system_prompt: None,
            sections: Vec::new(),
            events: None,
        }
    }

    /// Set the system prompt for the thread.
    #[must_use]
    pub fn with_system_prompt(mut self, system_prompt: impl Into<String>) -> Self {
        self.system_prompt = Some(system_prompt.into());
        self
    }

    /// Set the sections for the thread.
    #[must_use]
    pub fn with_sections(mut self, sections: Vec<SectionConfig>) -> Self {
        self.sections = sections;
        self
    }

    /// Add a section to the thread.
    #[must_use]
    pub fn add_section(mut self, section: SectionConfig) -> Self {
        self.sections.push(section);
        self
    }

    /// Set the events for the thread.
    #[must_use]
    pub fn with_events(mut self, events: ConversationStream) -> Self {
        self.events = Some(events);
        self
    }

    /// Build the thread.
    ///
    /// # Errors
    ///
    /// Returns an error if the thread is missing any required fields.
    pub fn build(self) -> Result<Thread> {
        let Self {
            system_prompt,
            sections,
            events,
        } = self;

        let events =
            events.ok_or_else(|| Error::Thread("Event stream not initialized".to_string()))?;

        Ok(Thread {
            system_prompt,
            sections,
            events,
        })
    }
}

/// A collection of details that describe the contents of a conversation.
///
/// This type is passed to the LLM providers to generate an HTTP request that
/// contains all the information needed to generate a response.
#[derive(Debug, Clone)]
pub struct Thread {
    /// The system prompt to use.
    pub system_prompt: Option<String>,

    /// The sections to include after the system prompt.
    ///
    /// Each section is rendered via [`SectionConfig::render()`] before being
    /// sent to the provider.
    pub sections: Vec<SectionConfig>,

    /// The conversation events to use.
    ///
    /// Attached resources are part of the stream: each [`ChatRequest`] holds
    /// the resources attached with it.
    ///
    /// [`ChatRequest`]: crate::event::ChatRequest
    pub events: ConversationStream,
}

/// The decomposed parts of a [`Thread`], ready for provider consumption.
///
/// System content (prompt, sections) is rendered to strings.
/// Conversation events are filtered to exclude internal types that providers
/// should never see.
/// Each provider converts the resources of a [`ChatRequest`] to its native
/// format when it builds that request's message.
///
/// [`ChatRequest`]: crate::event::ChatRequest
pub struct ThreadParts {
    /// Rendered system content (prompt + sections).
    pub system_parts: Vec<String>,

    /// Conversation events filtered to provider-visible events only.
    pub events: ConversationStream,
}

impl Thread {
    /// Decompose the thread into rendered system parts and filtered events.
    ///
    /// System prompt and sections are rendered to strings.
    ///
    /// Events are projected (see [`ConversationStream::apply_projection`]) and
    /// then filtered via `EventKind::is_provider_visible()` to exclude internal
    /// types.
    #[must_use]
    pub fn into_parts(self) -> ThreadParts {
        let Self {
            system_prompt,
            sections,
            mut events,
        } = self;

        let mut system_parts = vec![];

        if let Some(system_prompt) = system_prompt {
            system_parts.push(system_prompt);
        }

        for section in &sections {
            system_parts.push(section.render());
        }

        events.apply_projection();
        events.retain(|e| e.kind.is_provider_visible());

        ThreadParts {
            system_parts,
            events,
        }
    }
}

/// Serialize the text resources attached to one chat request to an XML
/// `<documents>` block.
///
/// Each document is numbered by the position of its resource in `resources` and
/// names the resource by its `name`, or by its URI when `name` is unset.
/// Binary resources are skipped; a provider that supports binary content
/// delivers those in its own format.
///
/// Returns `None` when `resources` holds no text resource.
///
/// # Errors
///
/// Returns an error if XML serialization fails.
pub fn text_attachments_to_xml(resources: &[Resource]) -> Result<Option<String>> {
    let docs: Vec<Document> = resources
        .iter()
        .enumerate()
        .filter_map(|(i, resource)| {
            let text = resource.content.as_text()?;
            let source = resource.display_name();

            trace!("Attaching {i}: {source}");

            Some(Document {
                index: i,
                source: source.to_owned(),
                content: text.to_owned(),
            })
        })
        .collect();

    if docs.is_empty() {
        return Ok(None);
    }

    let documents = Documents { documents: docs };
    documents.try_to_xml().map(Some)
}

/// Structure for document collection
///
/// See:
/// <https://docs.anthropic.com/en/docs/build-with-claude/prompt-engineering/long-context-tips>
#[derive(Debug, Serialize)]
#[serde(rename = "documents", rename_all = "camelCase")]
pub struct Documents {
    /// The documents to include in the XML.
    #[serde(rename = "document")]
    documents: Vec<Document>,
}

impl Documents {
    /// Generate XML from Documents struct.
    ///
    /// # Errors
    ///
    /// Returns an error if serialization fails.
    pub fn try_to_xml(&self) -> Result<String> {
        let mut buffer = String::new();
        let mut serializer = quick_xml::se::Serializer::new(&mut buffer);
        serializer.indent(' ', 2);

        if self
            .documents
            .iter()
            .any(|v| v.content.contains(['<', '>']))
        {
            serializer.text_format(TextFormat::CData);
        }

        self.serialize(serializer)?;
        Ok(buffer)
    }
}

/// XML structure for a single document
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Document {
    /// The index of the document in the list of documents.
    index: usize,

    /// The source of the document.
    source: String,

    /// The content of the document.
    content: String,
}
