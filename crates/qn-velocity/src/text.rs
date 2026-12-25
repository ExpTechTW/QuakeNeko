//! What the text table formats of [`crate::global`] and
//! [`crate::depth_phases`] have in common.

use crate::error::VelocityError;

/// The lines with content, trimmed, and their 1-based numbers: blank lines
/// and `#` comments are left out.
pub(crate) fn content_lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.lines()
        .enumerate()
        .map(|(i, line)| (i + 1, line.trim()))
        .filter(|(_, line)| !line.is_empty() && !line.starts_with('#'))
}

/// `field` as a finite number.
pub(crate) fn finite(origin: &str, line: usize, field: &str) -> Result<f64, VelocityError> {
    match field.parse::<f64>() {
        Ok(v) if v.is_finite() => Ok(v),
        _ => {
            let msg = format!("{field:?} is not a finite number");
            Err(VelocityError::parse(origin, line, msg))
        }
    }
}
