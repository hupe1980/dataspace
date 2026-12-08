//! Text that must not leak: a data-address token and the other endpoint properties.

use alloc::string::String;
use core::fmt;

use zeroize::Zeroize;

/// A value that never shows in debug output and is cleared from memory when dropped.
///
/// It leaves only through [`Secret::expose`]: the crate calls it when it encodes a message
/// for the peer and when it writes the full snapshot, nowhere else.
///
/// ```
/// use dataspace::Secret;
/// let token = Secret::new("TOKEN-ABCDEFG");
/// assert_eq!(format!("{token:?}"), "Secret(..)");
/// assert_eq!(token.expose(), "TOKEN-ABCDEFG");
/// ```
///
/// It has no `Display` and no `Serialize`: it cannot be formatted or serialized by accident.
///
/// ```compile_fail,E0277
/// let token = dataspace::Secret::new("TOKEN-ABCDEFG");
/// let _ = format!("{token}");
/// ```
///
/// ```compile_fail,E0277
/// let token = dataspace::Secret::new("TOKEN-ABCDEFG");
/// let _ = serde_json::to_string(&token);
/// ```
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    /// Wraps `value`.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The text, for the one place that must use it: a request to the data plane.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}
