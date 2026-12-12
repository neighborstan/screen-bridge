//! Типы и функции для безопасного отображения secret values.

use std::fmt;

use serde::Deserialize;

const MASK: &str = "********";

#[derive(Clone, Deserialize, Eq, Hash, PartialEq)]
#[serde(transparent)]
/// Secret value, который нельзя случайно вывести целиком через `Display` или
/// `Debug`.
pub struct Secret(String);

impl Secret {
    /// Создает secret value из строки.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Возвращает исходное значение для кода, которому нужен настоящий token.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Возвращает замаскированное значение для логов и diagnostic output.
    pub fn masked(&self) -> String {
        mask_token(&self.0)
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_tuple("Secret").field(&MASK).finish()
    }
}

impl fmt::Display for Secret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(MASK)
    }
}

impl From<&str> for Secret {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl From<String> for Secret {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

/// Скрывает содержимое и длину токена.
pub fn mask_token(_token: &str) -> String {
    MASK.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_should_not_depend_on_secret_length_or_content() {
        for token in ["", "short", "change-me-please-16", "символы и пробелы"] {
            assert_eq!(mask_token(token), "********");
        }
    }

    #[test]
    fn display_should_not_expose_full_token() {
        // Given
        let token = Secret::new("valid-token-1234");

        // When
        let result = token.to_string();

        // Then
        assert!(!result.contains(token.as_str()));
        assert_eq!(result, "********");
    }

    #[test]
    fn debug_should_not_expose_full_token() {
        // Given
        let token = Secret::new("valid-token-1234");

        // When
        let result = format!("{token:?}");

        // Then
        assert!(!result.contains(token.as_str()));
        assert_eq!(result, "Secret(\"********\")");
    }
}
