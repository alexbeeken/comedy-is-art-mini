//! Text limits (SPEC section 8). The schema enforces the same numbers with CHECK.
//! Lengths are counted in characters, like SQLite's `length()` on TEXT.

use crate::core::error::ApiError;

pub const QUESTION: usize = 255;
pub const ANSWER: usize = 255;
pub const OBSERVATION: usize = 255;
pub const IDEA: usize = 255;
pub const JOKE: usize = 500;
pub const PITCH: usize = 255;
pub const CUE: usize = 255;
pub const COMMENT: usize = 255;
pub const SCRIPT: usize = 100_000;

pub const TITLE: usize = 255;
pub const NAME: usize = 255;
pub const LABEL: usize = 60;
pub const AUTHOR: usize = 60;
pub const TAG: usize = 60;
pub const PART: usize = 255;
pub const NOTE_BODY: usize = 20_000;
pub const TAPE_NOTE: usize = 1000;
pub const EVENT_NOTES: usize = 2000;
pub const QUOTE: usize = 1000;

/// 422 if `value` is longer than `max` characters.
pub fn max_len(field: &str, value: &str, max: usize) -> Result<(), ApiError> {
    if value.chars().count() > max {
        return Err(ApiError::invalid(format!(
            "{field} must be at most {max} characters."
        )));
    }
    Ok(())
}

/// 422 if `value` is blank or longer than `max` characters.
pub fn required(field: &str, value: &str, max: usize) -> Result<(), ApiError> {
    if value.trim().is_empty() {
        return Err(ApiError::invalid(format!("{field} cannot be empty.")));
    }
    max_len(field, value, max)
}
