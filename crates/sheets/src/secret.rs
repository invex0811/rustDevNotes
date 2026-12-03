//! The secret key shared by the program and the user's script: the program
//! makes it and writes it into the script code the user copies.

use crate::SCRIPT;

/// The line of `Code.gs` that holds the key, as shipped.
const PLACEHOLDER_LINE: &str = "const SECRET = 'ЗАМЕНИТЕ_НА_СВОЙ_КЛЮЧ';";

/// Letters and digits only: easy to copy, nothing to escape.
const ALPHABET: &[u8; 62] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

/// 24 characters of 62 give about 143 bits.
pub const KEY_LEN: usize = 24;

/// A new random key from the system's secure generator.
pub fn generate_key() -> Result<String, getrandom::Error> {
    // Bytes from 248 up are dropped so every character is equally likely
    // (248 = 4 × 62).
    let limit = u8::try_from(ALPHABET.len() * 4).unwrap_or(u8::MAX);
    let mut key = String::with_capacity(KEY_LEN);
    let mut bytes = [0u8; 2 * KEY_LEN];
    while key.len() < KEY_LEN {
        getrandom::fill(&mut bytes)?;
        for byte in bytes.iter().copied().filter(|&byte| byte < limit) {
            if key.len() == KEY_LEN {
                break;
            }
            key.push(char::from(ALPHABET[usize::from(byte) % ALPHABET.len()]));
        }
    }
    Ok(key)
}

/// The script code with `key` written into `SECRET`.
pub fn script_with_key(key: &str) -> String {
    let mut literal = String::with_capacity(key.len());
    for ch in key.chars() {
        match ch {
            '\\' => literal.push_str("\\\\"),
            '\'' => literal.push_str("\\'"),
            '\n' => literal.push_str("\\n"),
            '\r' => literal.push_str("\\r"),
            _ => literal.push(ch),
        }
    }
    SCRIPT.replacen(PLACEHOLDER_LINE, &format!("const SECRET = '{literal}';"), 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_long_random_letters_and_digits() {
        let first = generate_key().expect("random");
        let second = generate_key().expect("random");
        assert_eq!(first.len(), KEY_LEN);
        assert!(first.bytes().all(|byte| ALPHABET.contains(&byte)));
        assert_ne!(first, second);
    }

    #[test]
    fn the_key_replaces_the_placeholder_once() {
        assert_eq!(SCRIPT.matches(PLACEHOLDER_LINE).count(), 1);
        let script = script_with_key("Abc123");
        assert!(script.contains("const SECRET = 'Abc123';"));
        assert!(!script.contains(PLACEHOLDER_LINE));
        // The check against an unset key stays in the code.
        assert!(script.contains("const SECRET_PLACEHOLDER = 'ЗАМЕНИТЕ_НА_СВОЙ_КЛЮЧ';"));
    }

    #[test]
    fn a_typed_key_cannot_break_the_string() {
        let script = script_with_key("it's\\x");
        assert!(script.contains(r"const SECRET = 'it\'s\\x';"));
    }
}
