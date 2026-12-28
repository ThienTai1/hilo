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

#[derive(Debug, Default)]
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
    fn delete_removes_forward() {
        let mut composer = Composer::default();
        composer.insert_str("ab");
        composer.press(SpecialKey::Home);
        composer.press(SpecialKey::Delete);
        assert_eq!(composer.text(), "b");
        assert_eq!(composer.cursor(), 0);
    }
}
