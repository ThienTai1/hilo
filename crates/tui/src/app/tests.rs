//! Terminal keyboard-enhancement tests.

use super::tests_prelude::*;

#[test]
fn keyboard_enhancement_restores_exactly_once() {
    let mut keyboard = KeyboardEnhancement { active: true };
    let mut restores = 0;
    keyboard.disable_with(|| restores += 1);
    keyboard.disable_with(|| restores += 1);
    assert_eq!(restores, 1);
    assert!(!keyboard.active);
}

#[test]
fn disabled_keyboard_enhancement_is_a_noop() {
    let mut keyboard = KeyboardEnhancement { active: false };
    let mut restores = 0;
    keyboard.disable_with(|| restores += 1);
    assert_eq!(restores, 0);
}
