//! Configurable TUI keybindings and chord parsing.

use serde::{Deserialize, Serialize};

use crate::error::{HiloError, Result};

/// A parsed key shortcut stored as a normalized `modifier+key` string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyChord {
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: String,
}

impl KeyChord {
    /// Parse a shortcut such as `ctrl+f`, `alt+shift+left`, or `f2`. Plain
    /// typing keys are rejected so a binding cannot steal normal input.
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        if raw.is_empty() {
            return None;
        }
        let mut control = false;
        let mut alt = false;
        let mut shift = false;
        let parts: Vec<&str> = raw.split('+').map(str::trim).collect();
        if parts.iter().any(|part| part.is_empty()) {
            return None;
        }
        let key_raw = *parts.last()?;
        for modifier in &parts[..parts.len() - 1] {
            match modifier.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => {
                    if control {
                        return None;
                    }
                    control = true;
                }
                "alt" | "option" | "opt" => {
                    if alt {
                        return None;
                    }
                    alt = true;
                }
                "shift" => {
                    if shift {
                        return None;
                    }
                    shift = true;
                }
                _ => return None,
            }
        }
        let key = key_raw.to_ascii_lowercase();
        let valid_key = key.chars().count() == 1 && key.chars().all(|c| c.is_ascii_alphanumeric())
            || matches!(
                key.as_str(),
                "enter"
                    | "esc"
                    | "tab"
                    | "space"
                    | "backspace"
                    | "delete"
                    | "up"
                    | "down"
                    | "left"
                    | "right"
                    | "home"
                    | "end"
                    | "pageup"
                    | "pagedown"
                    | "f1"
                    | "f2"
                    | "f3"
                    | "f4"
                    | "f5"
                    | "f6"
                    | "f7"
                    | "f8"
                    | "f9"
                    | "f10"
                    | "f11"
                    | "f12"
            );
        if !valid_key {
            return None;
        }
        let is_function_key =
            key.starts_with('f') && key.len() > 1 && key[1..].chars().all(|c| c.is_ascii_digit());
        if !control && !alt && !is_function_key {
            return None;
        }
        Some(Self {
            control,
            alt,
            shift,
            key,
        })
    }
}

impl std::fmt::Display for KeyChord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.control {
            write!(f, "ctrl+")?;
        }
        if self.alt {
            write!(f, "alt+")?;
        }
        if self.shift {
            write!(f, "shift+")?;
        }
        write!(f, "{}", self.key)
    }
}

impl Serialize for KeyChord {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for KeyChord {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "invalid key binding '{raw}' (use modifier+key, e.g. ctrl+f)"
            ))
        })
    }
}

/// User-configurable TUI key bindings stored under `[settings.keybindings]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyBindingsConfig {
    #[serde(default = "default_key_search")]
    pub search: KeyChord,
    #[serde(default = "default_key_copy_latest")]
    pub copy_latest: KeyChord,
    #[serde(default = "default_key_copy_code_block")]
    pub copy_code_block: KeyChord,
    #[serde(default = "default_key_toggle_reasoning")]
    pub toggle_reasoning: KeyChord,
    #[serde(default = "default_key_refresh")]
    pub refresh: KeyChord,
    #[serde(default = "default_key_interrupt")]
    pub interrupt: KeyChord,
    #[serde(default = "default_key_toggle_sidebar")]
    pub toggle_sidebar: KeyChord,
}

impl Default for KeyBindingsConfig {
    fn default() -> Self {
        Self {
            search: default_key_search(),
            copy_latest: default_key_copy_latest(),
            copy_code_block: default_key_copy_code_block(),
            toggle_reasoning: default_key_toggle_reasoning(),
            refresh: default_key_refresh(),
            interrupt: default_key_interrupt(),
            toggle_sidebar: default_key_toggle_sidebar(),
        }
    }
}

impl KeyBindingsConfig {
    pub fn entries(&self) -> [(&'static str, &KeyChord); 7] {
        [
            ("search", &self.search),
            ("copy_latest", &self.copy_latest),
            ("copy_code_block", &self.copy_code_block),
            ("toggle_reasoning", &self.toggle_reasoning),
            ("refresh", &self.refresh),
            ("interrupt", &self.interrupt),
            ("toggle_sidebar", &self.toggle_sidebar),
        ]
    }

    pub fn validate(&self) -> Result<()> {
        for (index, (name, chord)) in self.entries().iter().enumerate() {
            for (other_name, other) in self.entries().iter().skip(index + 1) {
                if chord == other {
                    return Err(HiloError::Config(format!(
                        "keybindings '{name}' and '{other_name}' both use '{chord}'"
                    )));
                }
            }
        }
        Ok(())
    }
}

fn default_key_search() -> KeyChord {
    KeyChord::parse("ctrl+f").expect("valid default key binding")
}

fn default_key_copy_latest() -> KeyChord {
    KeyChord::parse("ctrl+y").expect("valid default key binding")
}

fn default_key_copy_code_block() -> KeyChord {
    KeyChord::parse("ctrl+g").expect("valid default key binding")
}

fn default_key_toggle_reasoning() -> KeyChord {
    KeyChord::parse("ctrl+t").expect("valid default key binding")
}

fn default_key_refresh() -> KeyChord {
    KeyChord::parse("ctrl+l").expect("valid default key binding")
}

fn default_key_interrupt() -> KeyChord {
    KeyChord::parse("ctrl+c").expect("valid default key binding")
}

fn default_key_toggle_sidebar() -> KeyChord {
    KeyChord::parse("ctrl+b").expect("valid default key binding")
}
