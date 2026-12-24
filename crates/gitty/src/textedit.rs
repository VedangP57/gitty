//! The Files viewer's edit buffer: a whole file as UTF-8 text with a byte cursor on a grapheme
//! boundary, undo and redo.
//!
//! The text is kept byte for byte as it was read: line endings stay what they were (a CRLF line
//! keeps its `\r\n`, and `\r\n` is one grapheme, so the cursor never splits it), a missing final
//! newline stays missing, and lines nobody touched save unchanged. A new line break takes the
//! ending most of the file uses.

use unicode_segmentation::UnicodeSegmentation;

use crate::text::{Glyph, layout};

/// One change, enough to undo and redo it: `removed` was at `at` and `inserted` replaced it.
#[derive(Debug, Clone)]
struct Edit {
    at: usize,
    removed: String,
    inserted: String,
    /// The cursor before and after.
    before: usize,
    after: usize,
    /// Typed characters merge into the edit before them (one undo step per run of typing).
    typing: bool,
}

#[derive(Debug, Clone)]
pub struct TextBuf {
    text: String,
    cursor: usize,
    /// Byte offset where each line starts (the first is 0); a final newline starts an empty line.
    starts: Vec<usize>,
    /// The display column up and down aim for, kept across short lines.
    goal: Option<u32>,
    eol: &'static str,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    /// The text as last read or saved: `modified` compares against it.
    saved: String,
}

/// The file is not UTF-8 text: it is not edited (saving it back could change its bytes).
#[derive(Debug, PartialEq, Eq)]
pub struct NotUtf8;

impl TextBuf {
    pub fn from_bytes(bytes: &[u8]) -> Result<TextBuf, NotUtf8> {
        let text = std::str::from_utf8(bytes).map_err(|_| NotUtf8)?.to_string();
        let crlf = text.matches("\r\n").count();
        let lf = text.matches('\n').count() - crlf;
        let eol = if crlf > lf { "\r\n" } else { "\n" };
        let mut b = TextBuf { saved: text.clone(), text, cursor: 0, starts: Vec::new(), goal: None, eol, undo: Vec::new(), redo: Vec::new() };
        b.index();
        Ok(b)
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn modified(&self) -> bool {
        self.text != self.saved
    }

    /// The text was written to disk: it is the new unmodified state (undo history stays).
    pub fn mark_saved(&mut self) {
        self.saved.clone_from(&self.text);
    }

    /// `bytes` (the text as it was when the save was sent: typing may have gone on since) are
    /// what the file now holds.
    pub fn mark_saved_as(&mut self, bytes: &[u8]) {
        self.saved = String::from_utf8_lossy(bytes).into_owned();
    }

    pub fn line_count(&self) -> usize {
        self.starts.len()
    }

    /// Line `i` without its line ending.
    pub fn line(&self, i: usize) -> &str {
        let start = self.starts[i];
        let end = self.starts.get(i + 1).map_or(self.text.len(), |&n| n - 1);
        self.text[start..end].strip_suffix('\r').filter(|_| self.starts.get(i + 1).is_some()).unwrap_or(&self.text[start..end])
    }

    /// (line, byte offset in the line) of the cursor.
    pub fn position(&self) -> (usize, usize) {
        let line = self.starts.partition_point(|&s| s <= self.cursor) - 1;
        (line, self.cursor - self.starts[line])
    }

    fn index(&mut self) {
        self.starts.clear();
        self.starts.push(0);
        self.starts.extend(self.text.match_indices('\n').map(|(i, _)| i + 1));
    }

    /// Replaces `at..at + len` with `s`, recording the change.
    fn replace(&mut self, at: usize, len: usize, s: &str, typing: bool) {
        let before = self.cursor;
        let removed: String = self.text[at..at + len].to_string();
        self.text.replace_range(at..at + len, s);
        self.cursor = at + s.len();
        self.goal = None;
        self.index();
        self.redo.clear();
        if let Some(last) = self.undo.last_mut()
            && typing
            && last.typing
            && removed.is_empty()
            && last.after == before
            && last.at + last.inserted.len() == at
            // a run of typing ends after the spaces that follow a word
            && !(last.inserted.ends_with(char::is_whitespace) && !s.contains(char::is_whitespace))
        {
            last.inserted.push_str(s);
            last.after = self.cursor;
            return;
        }
        self.undo.push(Edit { at, removed, inserted: s.to_string(), before, after: self.cursor, typing });
    }

    /// Inserts `s` at the cursor (typed or pasted). Line breaks in it become the file's ending.
    pub fn insert(&mut self, s: &str) {
        let normal = s.replace("\r\n", "\n").replace('\r', "\n");
        let s = if self.eol == "\n" { normal } else { normal.replace('\n', self.eol) };
        let typing = s.graphemes(true).count() == 1 && !s.contains('\n');
        self.replace(self.cursor, 0, &s, typing);
    }

    pub fn newline(&mut self) {
        let eol = self.eol;
        self.replace(self.cursor, 0, eol, false);
    }

    pub fn backspace(&mut self) {
        if let Some(prev) = self.prev_boundary(self.cursor) {
            self.replace(prev, self.cursor - prev, "", false);
        }
    }

    pub fn delete(&mut self) {
        if let Some(next) = self.next_boundary(self.cursor) {
            self.replace(self.cursor, next - self.cursor, "", false);
        }
    }

    pub fn undo(&mut self) -> bool {
        let Some(e) = self.undo.pop() else { return false };
        self.text.replace_range(e.at..e.at + e.inserted.len(), &e.removed);
        self.cursor = e.before.min(self.text.len());
        self.goal = None;
        self.index();
        self.redo.push(e);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(e) = self.redo.pop() else { return false };
        self.text.replace_range(e.at..e.at + e.removed.len(), &e.inserted);
        self.cursor = e.after.min(self.text.len());
        self.goal = None;
        self.index();
        let mut e = e;
        // a redone run of typing does not merge with what is typed next
        e.typing = false;
        self.undo.push(e);
        true
    }

    fn prev_boundary(&self, at: usize) -> Option<usize> {
        (at > 0).then(|| self.text[..at].grapheme_indices(true).next_back().map_or(0, |(i, _)| i))
    }

    fn next_boundary(&self, at: usize) -> Option<usize> {
        self.text[at..].graphemes(true).next().map(|g| at + g.len())
    }

    pub fn left(&mut self) {
        if let Some(p) = self.prev_boundary(self.cursor) {
            self.cursor = p;
        }
        self.goal = None;
    }

    pub fn right(&mut self) {
        if let Some(n) = self.next_boundary(self.cursor) {
            self.cursor = n;
        }
        self.goal = None;
    }

    /// To the start of the word before the cursor (or of the line, at a line start).
    pub fn word_left(&mut self) {
        let words: Vec<(usize, &str)> = self.text[..self.cursor].split_word_bound_indices().collect();
        let mut at = self.cursor;
        for (i, w) in words.into_iter().rev() {
            at = i;
            if !w.trim().is_empty() || w.contains('\n') {
                break;
            }
        }
        self.cursor = at;
        self.goal = None;
    }

    /// To the end of the word after the cursor.
    pub fn word_right(&mut self) {
        let mut at = self.cursor;
        for w in self.text[self.cursor..].split_word_bounds() {
            at += w.len();
            if !w.trim().is_empty() || w.contains('\n') {
                break;
            }
        }
        self.cursor = at;
        self.goal = None;
    }

    pub fn home(&mut self) {
        let (line, _) = self.position();
        self.cursor = self.starts[line];
        self.goal = None;
    }

    pub fn end(&mut self) {
        let (line, _) = self.position();
        self.cursor = self.starts[line] + self.line(line).len();
        self.goal = None;
    }

    pub fn top(&mut self) {
        self.cursor = 0;
        self.goal = None;
    }

    pub fn bottom(&mut self) {
        self.cursor = self.text.len();
        self.goal = None;
    }

    /// Up (negative) or down by `n` lines, keeping the display column it aimed for.
    pub fn vertical(&mut self, n: isize, tab: u8) {
        let (line, _) = self.position();
        let goal = self.goal.unwrap_or_else(|| self.column(tab));
        let to = (line as isize + n).clamp(0, self.line_count() as isize - 1) as usize;
        self.cursor = self.starts[to] + byte_at_column(self.line(to), goal, tab);
        self.goal = Some(goal);
    }

    /// The display column of the cursor in its line (tabs expanded).
    pub fn column(&self, tab: u8) -> u32 {
        let (line, byte) = self.position();
        column_of(self.line(line), byte, tab)
    }

    /// Puts the cursor on `line` at display column `col` (a click).
    pub fn set_position(&mut self, line: usize, col: u32, tab: u8) {
        let line = line.min(self.line_count() - 1);
        self.cursor = self.starts[line] + byte_at_column(self.line(line), col, tab);
        self.goal = None;
    }
}

fn glyphs(line: &str, tab: u8) -> Vec<Glyph> {
    let mut g = Vec::new();
    layout(line.as_bytes(), tab, &mut g);
    g
}

/// The display column where byte `byte` of `line` is drawn.
pub fn column_of(line: &str, byte: usize, tab: u8) -> u32 {
    let g = glyphs(line, tab);
    match g.iter().find(|g| g.byte as usize >= byte) {
        Some(g) => g.col,
        None => g.last().map_or(0, |l| l.col + u32::from(l.width)),
    }
}

/// The byte offset of the glyph drawn at display column `col` of `line` (its end past the
/// last one).
pub fn byte_at_column(line: &str, col: u32, tab: u8) -> usize {
    let g = glyphs(line, tab);
    g.iter().find(|g| g.col + u32::from(g.width) > col).map_or(line.len(), |g| g.byte as usize)
}
