//! Structured output rendering for the query stream pipeline and conversation
//! replay.
//!
//! Renders structured JSON as a fenced code block.
//! In the live-stream path, chunks arrive as `Value::String` fragments.
//! In the replay path, the complete parsed value is pretty-printed.
//! Structured output is model output, so it is shown the way `style.sanitize`
//! asks, and keeps no escape sequences under `strip`.

use std::{fmt::Write as _, sync::Arc};

use jp_conversation::event::ChatResponse;
use jp_printer::Printer;
use jp_term::sanitize::{ContentClass, ContentWriter, SanitizeMode, sanitize_str};
use serde_json::Value;

/// Renders `ChatResponse::Structured` events to the terminal as a fenced JSON
/// code block.
///
/// ````text
/// ```json
/// {"name": "Alice"}
/// ```
/// ````
pub struct StructuredRenderer {
    printer: Arc<Printer>,
    started: bool,

    /// How `style.sanitize` has model output shown.
    mode: SanitizeMode,

    /// Filters streamed fragments, holding a sequence split between two of them
    /// until the rest arrives.
    ///
    /// Boxed because the parser state is a few hundred bytes, and this renderer
    /// lives inside every turn loop's future.
    filter: Box<ContentWriter<String>>,

    /// Output buffer flushed by [`flush`] or cleared by [`discard`], or `None`
    /// when output prints immediately.
    ///
    /// [`discard`]: Self::discard
    /// [`flush`]: Self::flush
    buffer: Option<String>,
}

impl StructuredRenderer {
    pub fn new(printer: Arc<Printer>, mode: SanitizeMode) -> Self {
        Self {
            printer,
            started: false,
            mode,
            filter: model_output_filter(mode),
            buffer: None,
        }
    }

    /// Buffer output until [`flush`] so a response rejected by the provider can
    /// be dropped with [`discard`] before it reaches the terminal.
    ///
    /// [`discard`]: Self::discard
    /// [`flush`]: Self::flush
    #[must_use]
    pub fn buffered(mut self) -> Self {
        self.buffer = Some(String::new());
        self
    }

    /// Render a single structured chunk.
    ///
    /// On the first chunk, emits the opening code fence.
    /// Subsequent chunks are appended directly.
    ///
    /// - `Value::String` is printed as raw text (streaming fragments).
    /// - Any other variant is pretty-printed as complete JSON.
    pub fn render_chunk(&mut self, response: &ChatResponse) {
        let ChatResponse::Structured { data } = response else {
            return;
        };

        if !self.started {
            self.emit("```json\n".to_owned());
            self.started = true;
        }

        match data {
            Value::String(chunk) => {
                // Writing to a `String` is infallible.
                let _ = self.filter.write_str(chunk);
                self.print_filtered();
            }
            other => {
                // JSON escapes C0 characters in a string, but leaves DEL and C1
                // as they are.
                let text =
                    serde_json::to_string_pretty(other).unwrap_or_else(|_| other.to_string());
                self.emit(sanitize_str(&text, ContentClass::ModelOutput, self.mode));
            }
        }
    }

    /// Close the fenced code block, if open, and print any buffered output.
    ///
    /// Drops any incomplete escape sequence left by the last fragment ahead of
    /// the closing fence.
    pub fn flush(&mut self) {
        self.close();
        self.flush_buffer();
    }

    /// Close the fenced code block, if open, leaving buffered output unflushed.
    pub fn close(&mut self) {
        if self.started {
            // Writing to a `String` is infallible.
            let _ = self.filter.finish();
            self.print_filtered();
            self.emit("\n```\n".to_owned());
            self.started = false;
        }
    }

    /// Discard buffered output without printing it.
    ///
    /// Output already written to the printer is unaffected.
    pub fn discard(&mut self) {
        if let Some(buffer) = &mut self.buffer {
            buffer.clear();
        }
        self.started = false;
        self.filter = model_output_filter(self.mode);
    }

    /// Reset the renderer state and clear open code-fence tracking.
    ///
    /// Flushes any buffered output as-is, including an open fence.
    /// Drops any incomplete escape sequence from an interrupted stream.
    pub fn reset(&mut self) {
        self.flush_buffer();
        self.started = false;
        self.filter = model_output_filter(self.mode);
    }

    /// Write any buffered output to the printer.
    fn flush_buffer(&mut self) {
        if let Some(buffer) = self.buffer.as_mut().map(std::mem::take)
            && !buffer.is_empty()
        {
            self.printer.print(buffer);
        }
    }

    /// Print what the filter has let through so far.
    fn print_filtered(&mut self) {
        let shown = std::mem::take(self.filter.get_mut());
        if !shown.is_empty() {
            self.emit(shown);
        }
    }

    /// Write `text` to the buffer when buffering, or directly to the printer.
    fn emit(&mut self, text: String) {
        match &mut self.buffer {
            Some(buffer) => buffer.push_str(&text),
            None => self.printer.print(text),
        }
    }
}

/// A fresh filter for structured output shown under `mode`.
fn model_output_filter(mode: SanitizeMode) -> Box<ContentWriter<String>> {
    Box::new(ContentWriter::new(
        String::new(),
        ContentClass::ModelOutput,
        mode,
    ))
}

#[cfg(test)]
#[path = "structured_tests.rs"]
mod tests;
