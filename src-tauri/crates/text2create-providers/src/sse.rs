//! A reader of server-sent events, the `text/event-stream` format of
//! streamed responses.
//!
//! Only the `data` of events is used: the providers put the event type into
//! the data as well. Other fields (`event`, `id`, `retry`) and comments are
//! ignored, as the format allows.

use std::collections::VecDeque;

/// An event or a line is longer than the reader accepts.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct EventTooLarge;

/// Splits the bytes of a response into the data of its events.
pub(crate) struct SseReader {
    max_event_bytes: usize,
    /// The current line, until its line break arrives.
    line: Vec<u8>,
    /// The data lines of the current event, joined with line breaks.
    data: Vec<u8>,
    has_data: bool,
    /// The previous byte was a carriage return, so a line feed right after
    /// it belongs to the same line break.
    after_cr: bool,
}

impl SseReader {
    /// A reader that refuses events and lines longer than `max_event_bytes`.
    pub(crate) fn new(max_event_bytes: usize) -> Self {
        Self {
            max_event_bytes,
            line: Vec::new(),
            data: Vec::new(),
            has_data: false,
            after_cr: false,
        }
    }

    /// Reads the next bytes of the response and adds the data of every
    /// event they complete to `events`. Bytes of an incomplete event are
    /// kept for the next call; an event that the response does not complete
    /// is discarded.
    pub(crate) fn feed(
        &mut self,
        bytes: &[u8],
        events: &mut VecDeque<Vec<u8>>,
    ) -> Result<(), EventTooLarge> {
        for &byte in bytes {
            let after_cr = std::mem::replace(&mut self.after_cr, byte == b'\r');
            match byte {
                b'\n' if after_cr => {}
                b'\n' | b'\r' => self.end_line(events)?,
                _ => {
                    if self.line.len() >= self.max_event_bytes {
                        return Err(EventTooLarge);
                    }
                    self.line.push(byte);
                }
            }
        }
        Ok(())
    }

    fn end_line(&mut self, events: &mut VecDeque<Vec<u8>>) -> Result<(), EventTooLarge> {
        if self.line.is_empty() {
            // An empty line ends the event.
            if std::mem::take(&mut self.has_data) {
                events.push_back(std::mem::take(&mut self.data));
            }
            return Ok(());
        }
        let (field, value) = match self.line.iter().position(|&b| b == b':') {
            Some(colon) => {
                let value = &self.line[colon + 1..];
                (
                    &self.line[..colon],
                    value.strip_prefix(b" ").unwrap_or(value),
                )
            }
            None => (&self.line[..], &[][..]),
        };
        // A line that starts with a colon is a comment: its field is empty.
        if field == b"data" {
            let separator = usize::from(self.has_data);
            if self.data.len() + separator + value.len() > self.max_event_bytes {
                return Err(EventTooLarge);
            }
            if self.has_data {
                self.data.push(b'\n');
            }
            self.data.extend_from_slice(value);
            self.has_data = true;
        }
        self.line.clear();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(chunks: &[&[u8]], max: usize) -> Result<Vec<String>, EventTooLarge> {
        let mut reader = SseReader::new(max);
        let mut events = VecDeque::new();
        for chunk in chunks {
            reader.feed(chunk, &mut events)?;
        }
        Ok(events
            .into_iter()
            .map(|e| String::from_utf8(e).unwrap())
            .collect())
    }

    #[test]
    fn events_are_split_at_empty_lines_with_any_line_break() {
        let events = read(
            &[b"event: a\ndata: {\"x\":1}\n\nevent: b\r\ndata: two\r\n\r\ndata:three\r\rdata: 4\n\n"],
            1024,
        )
        .unwrap();
        assert_eq!(events, ["{\"x\":1}", "two", "three", "4"]);
    }

    #[test]
    fn events_may_arrive_in_pieces_even_inside_a_line_break() {
        let events = read(
            &[b"da", b"ta: one\r", b"\n\r", b"\ndata: t", b"wo\n", b"\n"],
            1024,
        )
        .unwrap();
        assert_eq!(events, ["one", "two"]);
    }

    #[test]
    fn comments_other_fields_and_unfinished_events_are_ignored() {
        let events = read(
            &[b": keep-alive\n\nid: 7\nretry: 10\n\nevent: x\ndata\ndata: b\n\ndata: cut off"],
            1024,
        )
        .unwrap();
        // A `data` line without a colon adds an empty line.
        assert_eq!(events, ["\nb"]);
    }

    #[test]
    fn long_lines_and_events_are_refused() {
        // A line of 13 bytes, and an event of 13 bytes in two lines.
        assert_eq!(read(&[b"data: 1234567\n\n"], 12), Err(EventTooLarge));
        assert_eq!(
            read(&[b"data: 123456\ndata: 789012\n\n"], 12),
            Err(EventTooLarge)
        );
        assert_eq!(
            read(&[b"data: 123456\ndata: 78901\n\n"], 12).unwrap(),
            ["123456\n78901"]
        );
    }
}
