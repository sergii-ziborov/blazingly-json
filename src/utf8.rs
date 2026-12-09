//! UTF-8 validation of whole inputs and string slices.
//!
//! One function, so the optional `simdutf8` feature changes a single place.
//! Its result is the one of [`core::str::from_utf8`], error position included.

/// Validates `bytes` as UTF-8, like [`core::str::from_utf8`].
///
/// With the `simdutf8` feature the success path runs the SIMD validator. That
/// crate's basic API only says that the input is invalid, not where, so the
/// failure path asks `core` again: the reported [`Utf8Error`] (`valid_up_to`
/// and `error_len`) is exactly the one of a build without the feature.
///
/// [`Utf8Error`]: core::str::Utf8Error
#[inline]
pub(crate) fn from_utf8(bytes: &[u8]) -> Result<&str, core::str::Utf8Error> {
    #[cfg(feature = "simdutf8")]
    {
        match simdutf8::basic::from_utf8(bytes) {
            Ok(text) => Ok(text),
            Err(_) => failed(bytes),
        }
    }
    #[cfg(not(feature = "simdutf8"))]
    {
        core::str::from_utf8(bytes)
    }
}

/// The error path of [`from_utf8`]: out of line, so the success path stays small.
#[cfg(feature = "simdutf8")]
#[cold]
#[inline(never)]
fn failed(bytes: &[u8]) -> Result<&str, core::str::Utf8Error> {
    core::str::from_utf8(bytes)
}
