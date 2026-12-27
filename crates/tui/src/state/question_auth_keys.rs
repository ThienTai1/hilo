//! Question and authentication prompt key handling.

use super::*;

impl TuiState {
    pub(super) fn question_key(&mut self, k: KeyEvent) -> Action {
        if let Some(action) =
            crate::tui::keymap::global_action(k, self.running, &self.settings.values.keybindings)
        {
            return action;
        }

        let mut submit = false;
        let mut dismiss = false;
        {
            let Some(p) = self.question.as_mut() else {
                return Action::None;
            };
            let multi = p.current().multi_select;
            let custom_row = p.is_custom_row();

            if p.editing {
                match k.code {
                    KeyCode::Esc => {
                        p.editing = false;
                        p.input.clear();
                        p.cursor = 0;
                        p.notice = None;
                    }
                    KeyCode::Enter => {
                        let text = p.input.trim().to_string();
                        if text.is_empty() {
                            if multi {
                                p.custom[p.index] = None;
                                p.editing = false;
                                p.input.clear();
                                p.cursor = 0;
                                p.notice = None;
                            } else {
                                p.notice =
                                    Some("type an answer or press Esc to choose an option".into());
                            }
                        } else {
                            p.custom[p.index] = Some(text);
                            p.editing = false;
                            p.input.clear();
                            p.cursor = 0;
                            p.notice = None;
                            if !multi && p.advance() {
                                submit = true;
                            }
                        }
                    }
                    KeyCode::Backspace => {
                        if p.cursor > 0 {
                            let index = p
                                .input
                                .char_indices()
                                .nth(p.cursor - 1)
                                .map(|(index, _)| index)
                                .unwrap_or(0);
                            let width = p.input[index..].chars().next().map_or(0, char::len_utf8);
                            p.input.replace_range(index..index + width, "");
                            p.cursor -= 1;
                        }
                    }
                    KeyCode::Delete if p.cursor < p.input.chars().count() => {
                        let index = p
                            .input
                            .char_indices()
                            .nth(p.cursor)
                            .map(|(index, _)| index)
                            .unwrap_or(p.input.len());
                        let width = p.input[index..].chars().next().map_or(0, char::len_utf8);
                        p.input.replace_range(index..index + width, "");
                    }
                    KeyCode::Left => p.cursor = p.cursor.saturating_sub(1),
                    KeyCode::Right => {
                        p.cursor = (p.cursor + 1).min(p.input.chars().count());
                    }
                    KeyCode::Home => p.cursor = 0,
                    KeyCode::End => p.cursor = p.input.chars().count(),
                    KeyCode::Char(c)
                        if !k
                            .modifiers
                            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                            && p.input.chars().count() < 500 =>
                    {
                        let index = p
                            .input
                            .char_indices()
                            .nth(p.cursor)
                            .map(|(index, _)| index)
                            .unwrap_or(p.input.len());
                        p.input.insert(index, c);
                        p.cursor += 1;
                        p.notice = None;
                    }
                    _ => {}
                }
            } else {
                match k.code {
                    KeyCode::Esc => dismiss = true,
                    KeyCode::Up => {
                        p.selected = p.selected.saturating_sub(1);
                        p.notice = None;
                    }
                    KeyCode::Down => {
                        p.selected = (p.selected + 1).min(p.row_count().saturating_sub(1));
                        p.notice = None;
                    }
                    KeyCode::Char(' ') if multi && !custom_row => {
                        if let Some(checked) = p.checked[p.index].get_mut(p.selected) {
                            *checked = !*checked;
                        }
                        p.notice = None;
                    }
                    KeyCode::Enter if custom_row => {
                        p.editing = true;
                        p.input = p.custom[p.index].clone().unwrap_or_default();
                        p.cursor = p.input.chars().count();
                        p.notice = None;
                    }
                    KeyCode::Enter if multi => {
                        if let Some(checked) = p.checked[p.index].get_mut(p.selected) {
                            *checked = !*checked;
                        }
                        p.notice = None;
                    }
                    KeyCode::Enter => {
                        for (index, checked) in p.checked[p.index].iter_mut().enumerate() {
                            *checked = index == p.selected;
                        }
                        p.notice = None;
                        if p.advance() {
                            submit = true;
                        }
                    }
                    KeyCode::Right | KeyCode::Tab if multi => {
                        let answered = p.checked[p.index].iter().any(|checked| *checked)
                            || p.custom[p.index].is_some();
                        if !answered {
                            p.notice =
                                Some("select at least one option or add a custom answer".into());
                        } else {
                            p.notice = None;
                            if p.advance() {
                                submit = true;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        if dismiss {
            if let Some(pending) = self.question.take() {
                let _ = pending.respond.send(None);
            }
        } else if submit && let Some(pending) = self.question.take() {
            let response = pending.answer();
            let _ = pending.respond.send(Some(response));
        }
        Action::None
    }

    pub(super) fn auth_prompt_key(&mut self, k: KeyEvent) -> Action {
        let is_select = matches!(
            self.auth_prompt.as_ref().map(|pending| &pending.prompt),
            Some(AuthPrompt::Select { .. })
        );
        if is_select {
            match k.code {
                KeyCode::Esc => {
                    if let Some(pending) = self.auth_prompt.take() {
                        let _ = pending
                            .respond
                            .send(Err(HiloError::Auth("cancelled".to_string())));
                    }
                }
                KeyCode::Up => {
                    if let Some(pending) = self.auth_prompt.as_mut() {
                        pending.selected = pending.selected.saturating_sub(1);
                    }
                }
                KeyCode::Down => {
                    if let Some(pending) = self.auth_prompt.as_mut()
                        && let AuthPrompt::Select { options, .. } = &pending.prompt
                    {
                        pending.selected =
                            (pending.selected + 1).min(options.len().saturating_sub(1));
                    }
                }
                KeyCode::Enter => {
                    let answer = self.auth_prompt.as_ref().map(|pending| {
                        if let AuthPrompt::Select {
                            options, default, ..
                        } = &pending.prompt
                        {
                            options
                                .get(pending.selected)
                                .map(|option| option.id.clone())
                                .or_else(|| default.clone())
                                .unwrap_or_default()
                        } else {
                            String::new()
                        }
                    });
                    if let Some(pending) = self.auth_prompt.take()
                        && let Some(answer) = answer
                    {
                        let _ = pending.respond.send(Ok(answer));
                    }
                }
                _ => {}
            }
            return Action::None;
        }

        match k.code {
            KeyCode::Esc => {
                if let Some(pending) = self.auth_prompt.take() {
                    let _ = pending
                        .respond
                        .send(Err(HiloError::Auth("cancelled".to_string())));
                }
            }
            KeyCode::Enter => {
                if let Some(pending) = self.auth_prompt.take() {
                    let value = pending.input.trim().to_string();
                    let _ = pending.respond.send(Ok(value));
                }
            }
            KeyCode::Backspace => {
                if let Some(pending) = self.auth_prompt.as_mut() {
                    pending.input.pop();
                }
            }
            KeyCode::Char(c) => {
                if let Some(pending) = self.auth_prompt.as_mut() {
                    pending.input.push(c);
                }
            }
            _ => {}
        }
        Action::None
    }
}
