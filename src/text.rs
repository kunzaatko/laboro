//! Shared text sanitization for user-facing rendering and diagnostics.
//!
//! These helpers strip control characters so untrusted or child-process-derived
//! text cannot corrupt terminal output. They deliberately do **not** redact
//! secrets: arbitrary bytes cannot be redacted reliably, so callers must first
//! reduce untrusted input to a fixed vocabulary or validated identifiers before
//! formatting it.

/// Replace control characters with spaces.
pub(crate) fn safe_text(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect()
}

/// Sanitize `value` and bound it to `max_bytes` without splitting a UTF-8
/// scalar.
pub(crate) fn safe_text_bounded(value: &str, max_bytes: usize) -> String {
    let mut bounded = safe_text(value);
    if bounded.len() > max_bytes {
        let mut end = max_bytes;
        while !bounded.is_char_boundary(end) {
            end -= 1;
        }
        bounded.truncate(end);
    }
    bounded
}
