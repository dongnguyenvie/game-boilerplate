//! Codec errors. Copy enums: decode paths never allocate.

use core::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// The message ends before a field.
    Truncated,
    /// Byte 0 is not the expected or any known tag.
    BadTag,
    /// The length does not match the layout or exceeds the tag's maximum.
    BadLength,
    /// A field holds a value the layout does not allow.
    BadValue,
    /// A postcard body did not decode.
    Postcard,
    /// A delta refers to a baseline the receiver does not have.
    MissingBaseline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncodeError {
    /// The output buffer is too small.
    Overflow,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Truncated => "message truncated",
            Self::BadTag => "bad message tag",
            Self::BadLength => "bad message length",
            Self::BadValue => "bad field value",
            Self::Postcard => "postcard body did not decode",
            Self::MissingBaseline => "delta without baseline",
        })
    }
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("output buffer too small")
    }
}

impl core::error::Error for DecodeError {}
impl core::error::Error for EncodeError {}
