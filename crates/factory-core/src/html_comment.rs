//! Where the HTML comments of a text lie, as SPEC SEC-4 says: the one
//! function that finds them, for a snapshot and for a file of the
//! instruction set (AG-2b, D-35).
//!
//! CommonMark, read by `pulldown-cmark` with its table extension on, says
//! where the raw HTML lies: the lines of the HTML blocks and the pieces of
//! inline HTML. The HTML standard says what an HTML comment in it is. A
//! `<!--` anywhere else is text.

use std::ops::Range;

use pulldown_cmark::{Event, Options, Parser, TagEnd};

/// The HTML comments of a text.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct HtmlComments {
    /// The byte ranges that the HTML comments take, in order, none
    /// overlapping another.
    pub(crate) ranges: Vec<Range<usize>>,
    /// Whether a `<!--` in an HTML block is closed by nothing within that
    /// block, which draws the warning of SEC-4.
    pub(crate) unclosed: bool,
}

impl HtmlComments {
    /// The text without its HTML comments.
    pub(crate) fn strip(&self, text: &str) -> String {
        let mut left = String::with_capacity(text.len());
        let mut from = 0;
        for range in &self.ranges {
            left.push_str(&text[from..range.start]);
            from = range.end;
        }
        left.push_str(&text[from..]);
        left
    }
}

/// The HTML comments of a text (SEC-4).
pub(crate) fn html_comments(text: &str) -> HtmlComments {
    let mut scan = Scan::default();
    for (event, range) in Parser::new_ext(text, Options::ENABLE_TABLES).into_offset_iter() {
        match event {
            Event::End(TagEnd::HtmlBlock) => scan.end_block(),
            Event::Html(_) => scan.piece(text, range, Piece::Block),
            Event::InlineHtml(_) => scan.piece(text, range, Piece::Inline),
            _ => {}
        }
    }
    scan.finish(text.len())
}

/// What a piece of raw HTML is part of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Piece {
    /// A line of an HTML block, read by the characters.
    Block,
    /// A construct of inline HTML, which the parser hands over by itself.
    Inline,
}

/// What is open at a point of the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Open {
    #[default]
    Nothing,
    /// An HTML comment from `<!--`, which `-->` or `--!>` closes.
    Comment,
    /// One of the other three forms, which `>` closes and its HTML block
    /// ends.
    Other,
}

#[derive(Debug, Default)]
struct Scan {
    ranges: Vec<Range<usize>>,
    open: Open,
    /// Where the last piece of raw HTML ended.
    after_piece: usize,
    /// Whether the HTML comment that is open began in the current HTML
    /// block.
    opened_in_block: bool,
    unclosed: bool,
}

impl Scan {
    fn remove(&mut self, range: Range<usize>) {
        if !range.is_empty() {
            self.ranges.push(range);
        }
    }

    fn end_block(&mut self) {
        if self.open == Open::Comment && self.opened_in_block {
            self.unclosed = true;
        }
        if self.open == Open::Other {
            self.open = Open::Nothing;
        }
        self.opened_in_block = false;
    }

    fn piece(&mut self, text: &str, range: Range<usize>, piece: Piece) {
        let start = range.start.max(self.after_piece);
        let end = range.end.max(start);
        // What lies between two pieces of raw HTML goes with what is open.
        if self.open != Open::Nothing {
            self.remove(self.after_piece..start);
        }
        self.after_piece = end;
        let bytes = text.as_bytes();
        let construct =
            bytes[start..end].starts_with(b"<!") || bytes[start..end].starts_with(b"<?");
        // A tag of inline HTML is kept whole, unless an HTML comment is open.
        if piece == Piece::Inline && !construct && self.open == Open::Nothing {
            return;
        }
        let mut at = start;
        // What is open is closed first, in this piece or not at all. The
        // rest of the piece, a tag of inline HTML too, is then read by the
        // characters, so that a `<!--` after the close opens an HTML comment.
        let close = match self.open {
            Open::Nothing => None,
            Open::Comment => Some(comment_end(bytes, at, at, end)),
            Open::Other => Some(end_of(bytes, at, end, b">")),
        };
        match close {
            None => {}
            Some(None) => {
                self.remove(at..end);
                return;
            }
            Some(Some(close)) => {
                self.remove(at..close);
                self.open = Open::Nothing;
                at = close;
            }
        }
        // The forms begin at a `<`, and each `<` is looked at once, those
        // inside a form that was removed apart.
        for lt in memchr::memchr_iter(b'<', &bytes[start..end]).map(|i| start + i) {
            if lt < at {
                continue;
            }
            let rest = &bytes[lt..end];
            let close = if rest.starts_with(b"<!--") {
                // From `<!` on, so that `<!-->` and `<!--->` are each a whole
                // HTML comment.
                comment_end(bytes, lt + 2, lt + 4, end).ok_or(Open::Comment)
            } else if rest.starts_with(b"<!")
                || rest.starts_with(b"<?")
                || (rest.starts_with(b"</") && !rest.get(2).is_some_and(u8::is_ascii_alphabetic))
            {
                // `</>` goes as it stands: its `>` is the next.
                end_of(bytes, lt + 2, end, b">").ok_or(Open::Other)
            } else {
                continue;
            };
            match close {
                Ok(close) => {
                    self.remove(lt..close);
                    at = close;
                }
                Err(open) => {
                    self.remove(lt..end);
                    self.open = open;
                    self.opened_in_block = piece == Piece::Block;
                    return;
                }
            }
        }
    }

    fn finish(mut self, len: usize) -> HtmlComments {
        // An HTML comment that nothing closes runs to the end of the text.
        if self.open == Open::Comment {
            self.remove(self.after_piece..len);
        }
        HtmlComments {
            ranges: self.ranges,
            unclosed: self.unclosed,
        }
    }
}

/// The end of the first `-->` from `dashes_from` or of the first `--!>`
/// from `bang_from`, whichever ends first, before `end`.
///
/// After a `<!--` the first is searched for from its `--`, so that `<!-->`
/// and `<!--->` close at once, and the second after it, since `<!--!>`
/// closes nothing.
fn comment_end(bytes: &[u8], dashes_from: usize, bang_from: usize, end: usize) -> Option<usize> {
    let dashes = end_of(bytes, dashes_from, end, b"-->");
    let bang = end_of(bytes, bang_from.min(end), end, b"--!>");
    match (dashes, bang) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// Where the first `needle` in `bytes[from..end]` ends.
fn end_of(bytes: &[u8], from: usize, end: usize, needle: &[u8]) -> Option<usize> {
    memchr::memmem::find(&bytes[from..end], needle).map(|at| from + at + needle.len())
}
