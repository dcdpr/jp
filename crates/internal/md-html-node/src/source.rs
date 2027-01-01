//! Line-indexed view of document source text.

/// Document source text indexed by line start byte offsets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Source<'a> {
    pub text: &'a str,

    /// Lines split on `\n`, without trailing newlines.
    pub lines: Vec<&'a str>,

    /// Starting byte offset of each line.
    starts: Vec<usize>,
}

impl<'a> Source<'a> {
    pub(crate) fn new(text: &'a str) -> Self {
        let lines: Vec<&str> = text.split('\n').collect();
        let mut starts = Vec::with_capacity(lines.len());
        let mut offset = 0;
        for line in &lines {
            starts.push(offset);
            offset += line.len() + 1;
        }

        Self {
            text,
            lines,
            starts,
        }
    }

    /// Return the starting byte offset of 0-based `line`.
    ///
    /// # Panics
    ///
    /// Panics if `line` is out of bounds.
    pub(crate) fn line_start(&self, line: usize) -> usize {
        self.starts[line]
    }

    /// Return the 0-based line index containing byte `offset`.
    pub(crate) fn line_of(&self, offset: usize) -> usize {
        self.starts
            .partition_point(|start| *start <= offset)
            .saturating_sub(1)
    }
}

#[cfg(test)]
#[path = "source_tests.rs"]
mod tests;
