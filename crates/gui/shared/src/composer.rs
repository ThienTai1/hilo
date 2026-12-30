//! Single-line composer with a plain-Rust key/text model.
//!
//! Keeping the editing logic here (instead of inside GPUI callbacks) makes it
//! unit-testable without a window. The GPUI layer feeds it printable
//! characters and special keys and renders the result.

/// A key press the composer understands beyond printable text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpecialKey {
    Enter,
    Backspace,
    Delete,
    Left,
    Right,
    Home,
    End,
}

#[derive(Debug, Clone, Default)]
pub struct Composer {
    text: String,
    /// Cursor position in bytes, always on a char boundary.
    cursor: usize,
}

impl Composer {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Insert printable text at the cursor.
    pub fn insert_str(&mut self, text: &str) {
        self.text.insert_str(self.cursor, text);
        self.cursor += text.len();
    }

    /// Replace the whole buffer (used after submitting).
    pub fn set_text(&mut self, text: String) {
        self.cursor = text.len();
        self.text = text;
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
    }

    /// Remove up to `chars` characters immediately before the cursor and
    /// insert `replacement` there. Used for inline slash-command and
    /// `@file` completion without disturbing text after the cursor.
    pub fn replace_before_cursor(&mut self, chars: usize, replacement: &str) {
        let mut start = self.cursor;
        for _ in 0..chars {
            if start == 0 {
                break;
            }
            start = prev_boundary(&self.text, start);
        }
        self.text.replace_range(start..self.cursor, replacement);
        self.cursor = start + replacement.len();
    }

    /// Delete one word before the cursor (Ctrl/Alt-Backspace).
    pub fn delete_word_before_cursor(&mut self) {
        let mut start = self.cursor;
        while start > 0 {
            let prev = prev_boundary(&self.text, start);
            if !self.text[prev..start].chars().all(char::is_whitespace) {
                break;
            }
            start = prev;
        }
        while start > 0 {
            let prev = prev_boundary(&self.text, start);
            if self.text[prev..start].chars().all(char::is_whitespace) {
                break;
            }
            start = prev;
        }
        if start != self.cursor {
            self.text.replace_range(start..self.cursor, "");
            self.cursor = start;
        }
    }

    /// Apply a special key. Returns true when the key was consumed.
    pub fn press(&mut self, key: SpecialKey) -> bool {
        match key {
            SpecialKey::Enter => true,
            SpecialKey::Backspace => {
                if self.cursor > 0 {
                    let prev = prev_boundary(&self.text, self.cursor);
                    self.text.remove(prev);
                    self.cursor = prev;
                }
                true
            }
            SpecialKey::Delete => {
                if self.cursor < self.text.len() {
                    self.text.remove(self.cursor);
                }
                true
            }
            SpecialKey::Left => {
                if self.cursor > 0 {
                    self.cursor = prev_boundary(&self.text, self.cursor);
                }
                true
            }
            SpecialKey::Right => {
                if self.cursor < self.text.len() {
                    self.cursor = next_boundary(&self.text, self.cursor);
                }
                true
            }
            SpecialKey::Home => {
                self.cursor = 0;
                true
            }
            SpecialKey::End => {
                self.cursor = self.text.len();
                true
            }
        }
    }
}

fn prev_boundary(text: &str, offset: usize) -> usize {
    text[..offset]
        .char_indices()
        .next_back()
        .map(|(index, _)| index)
        .unwrap_or(0)
}

fn next_boundary(text: &str, offset: usize) -> usize {
    text[offset..]
        .chars()
        .next()
        .map(|ch| offset + ch.len_utf8())
        .unwrap_or(text.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inserts_and_backspaces() {
        let mut composer = Composer::default();
        composer.insert_str("hi");
        composer.insert_str("!");
        assert_eq!(composer.text(), "hi!");
        composer.press(SpecialKey::Backspace);
        assert_eq!(composer.text(), "hi");
    }

    #[test]
    fn cursor_moves_on_char_boundaries() {
        let mut composer = Composer::default();
        composer.insert_str("éx");
        composer.press(SpecialKey::Home);
        composer.press(SpecialKey::Right);
        composer.insert_str("-");
        assert_eq!(composer.text(), "é-x");
    }

    #[test]
    fn enter_reports_submission() {
        let mut composer = Composer::default();
        assert!(composer.press(SpecialKey::Enter));
    }

    #[test]
    fn replaces_text_before_cursor_and_keeps_suffix() {
        let mut composer = Composer::default();
        composer.insert_str("check @docs/gu later");
        composer.press(SpecialKey::Home);
        for _ in 0..14 {
            composer.press(SpecialKey::Right);
        }
        composer.replace_before_cursor(8, "@docs/guide.md ");
        assert_eq!(composer.text(), "check @docs/guide.md  later");
        assert_eq!(composer.cursor(), "check @docs/guide.md ".len());
    }

    #[test]
    fn deletes_word_before_cursor() {
        let mut composer = Composer::default();
        composer.insert_str("one two  ");
        composer.delete_word_before_cursor();
        assert_eq!(composer.text(), "one ");
    }

    #[test]
    fn delete_removes_forward() {
        let mut composer = Composer::default();
        composer.insert_str("ab");
        composer.press(SpecialKey::Home);
        composer.press(SpecialKey::Delete);
        assert_eq!(composer.text(), "b");
        assert_eq!(composer.cursor(), 0);
    }
}
