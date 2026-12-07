// These tiny methods are a cross-crate code-generation primitive. Benchmarks
// show a material protocol-path regression when LLVM does not inline them.
#![allow(clippy::inline_always)]

use crate::Limits;

/// A zero-allocation recognizer for one expected compact JSON layout.
///
/// **Canonical here means the frequent on-the-wire form of a message**, not
/// cryptographic JSON canonicalization (RFC 8785 / JCS) and not a format for
/// signatures. The scanner matches one exact layout: field order, separators,
/// and unescaped strings. Generated [`crate::JsonObject`] codecs try this path
/// first and fall back to the order-independent decoder on any mismatch.
///
/// This is not a general JSON parser. Every successful recognizer must consume
/// and check the complete input.
#[derive(Clone, Copy, Debug)]
pub struct CanonicalScanner<'a> {
    remaining: &'a str,
    limits: Limits,
    depth: usize,
    spaced: bool,
}

/// A zero-allocation expected-layout recognizer over raw bytes.
///
/// Same meaning of "canonical" as [`CanonicalScanner`]: one frequent compact
/// form, not a signature format.
///
/// Unlike converting the complete input with [`core::str::from_utf8`] first,
/// this scanner validates only captured string fields. Structural fragments
/// are matched as ASCII bytes. A successful recognizer still proves that the
/// complete accepted layout is valid UTF-8 JSON because every byte is either
/// an exact ASCII literal, an ASCII number/boolean, or part of a validated
/// string.
#[derive(Clone, Copy, Debug)]
pub struct CanonicalBytesScanner<'a> {
    remaining: &'a [u8],
    limits: Limits,
    depth: usize,
    spaced: bool,
}

impl<'a> CanonicalScanner<'a> {
    /// Starts matching an already UTF-8-validated string.
    #[must_use]
    #[inline(always)]
    pub const fn new(input: &'a str) -> Self {
        Self::new_with(input, Limits::DEFAULT)
    }

    /// Starts matching with an explicit limit budget.
    #[must_use]
    #[inline(always)]
    pub const fn new_with(input: &'a str, limits: Limits) -> Self {
        Self {
            remaining: input,
            limits,
            depth: 0,
            spaced: false,
        }
    }

    /// Consumes an exact string fragment.
    ///
    /// Returns `None` without advancing when the sequence does not match.
    #[inline(always)]
    pub fn literal(&mut self, expected: &str) -> Option<()> {
        self.remaining = self.remaining.strip_prefix(expected)?;
        Some(())
    }

    /// Consumes a JSON string with no escapes and returns its borrowed value.
    ///
    /// Escaped strings deliberately return `None` so the caller can use the
    /// general parser instead.
    #[inline(always)]
    pub fn plain_string(&mut self) -> Option<&'a str> {
        let input = self.remaining.strip_prefix('"')?;
        let end = memchr::memchr(b'"', input.as_bytes())?;
        let value = &input[..end];
        if value
            .as_bytes()
            .iter()
            .any(|byte| *byte == b'\\' || *byte < 0x20)
        {
            return None;
        }
        self.check_string(value.len())?;
        self.remaining = &input[end + 1..];
        Some(value)
    }

    /// Consumes one unsigned JSON integer.
    #[inline(always)]
    pub fn unsigned(&mut self) -> Option<u64> {
        let bytes = self.remaining.as_bytes();
        let first = *bytes.first()?;
        if !first.is_ascii_digit() {
            return None;
        }
        if first == b'0' && bytes.get(1).is_some_and(u8::is_ascii_digit) {
            return None;
        }

        let mut value = 0_u64;
        let mut length = 0;
        for &digit in bytes {
            if !digit.is_ascii_digit() {
                break;
            }
            value = value
                .checked_mul(10)?
                .checked_add(u64::from(digit - b'0'))?;
            length += 1;
        }
        self.check_number(length)?;
        self.remaining = &self.remaining[length..];
        Some(value)
    }

    /// Consumes a signed JSON integer that fits in `i64`.
    #[inline(always)]
    pub fn signed(&mut self) -> Option<i64> {
        let saved = self.remaining;
        let negative = if let Some(rest) = self.remaining.strip_prefix('-') {
            self.remaining = rest;
            true
        } else {
            false
        };
        let Some(magnitude) = self.unsigned() else {
            self.remaining = saved;
            return None;
        };
        if self
            .check_number(saved.len().saturating_sub(self.remaining.len()))
            .is_none()
        {
            self.remaining = saved;
            return None;
        }
        if negative {
            if magnitude == (i64::MAX as u64) + 1 {
                Some(i64::MIN)
            } else if let Ok(value) = i64::try_from(magnitude) {
                Some(-value)
            } else {
                self.remaining = saved;
                None
            }
        } else if let Ok(value) = i64::try_from(magnitude) {
            Some(value)
        } else {
            self.remaining = saved;
            None
        }
    }

    /// Consumes `true` or `false`.
    #[inline(always)]
    pub fn boolean(&mut self) -> Option<bool> {
        if let Some(remaining) = self.remaining.strip_prefix("true") {
            self.remaining = remaining;
            Some(true)
        } else if let Some(remaining) = self.remaining.strip_prefix("false") {
            self.remaining = remaining;
            Some(false)
        } else {
            None
        }
    }

    /// Skips space, tab, CR, and LF.
    #[inline(always)]
    pub fn skip_ws(&mut self) {
        let bytes = self.remaining.as_bytes();
        let mut index = 0;
        while index < bytes.len() && matches!(bytes[index], b' ' | b'\t' | b'\n' | b'\r') {
            index += 1;
        }
        if index != 0 {
            self.remaining = &self.remaining[index..];
        }
    }

    /// Restores a previous [`Self::remaining`] snapshot.
    #[inline(always)]
    pub fn restore(&mut self, remaining: &'a str) {
        self.remaining = remaining;
    }

    /// Captures input position and nesting so a failed compact try can rewind.
    #[must_use]
    #[inline(always)]
    pub const fn mark(&self) -> (&'a str, usize) {
        (self.remaining, self.depth)
    }

    /// Restores [`Self::mark`].
    #[inline(always)]
    pub fn rewind(&mut self, mark: (&'a str, usize)) {
        self.remaining = mark.0;
        self.depth = mark.1;
    }

    /// Selects the whitespace-tolerant generated layout after a compact miss.
    #[inline(always)]
    pub fn set_spaced(&mut self, spaced: bool) {
        self.spaced = spaced;
    }

    /// True when nested recognizers must allow whitespace around tokens.
    #[must_use]
    #[inline(always)]
    pub const fn is_spaced(&self) -> bool {
        self.spaced
    }

    /// Rejects a string token whose source payload exceeds `max_string`.
    #[must_use]
    #[inline(always)]
    pub fn check_string(&self, len: usize) -> Option<()> {
        (len <= self.limits.max_string).then_some(())
    }

    /// Rejects an object or array that exceeded `max_collection`.
    #[must_use]
    #[inline(always)]
    pub fn check_members(&self, count: usize) -> Option<()> {
        (count <= self.limits.max_collection).then_some(())
    }

    /// Next raw byte, without skipping whitespace.
    #[must_use]
    #[inline(always)]
    pub fn peek_byte(&self) -> Option<u8> {
        self.remaining.as_bytes().first().copied()
    }

    /// Enters one array or object. Fails when `max_depth` is exhausted.
    #[inline(always)]
    pub fn enter(&mut self) -> Option<()> {
        if self.depth >= self.limits.max_depth {
            return None;
        }
        self.depth += 1;
        Some(())
    }

    /// Leaves the current array or object.
    #[inline(always)]
    pub fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    #[inline(always)]
    fn check_number(&self, len: usize) -> Option<()> {
        (len <= self.limits.max_number).then_some(())
    }

    /// Skips one `key: value` member, including escaped strings and nesting.
    #[inline(always)]
    pub fn skip_member(&mut self) -> Option<()> {
        self.skip_ws();
        self.skip_string()?;
        self.skip_ws();
        self.literal(":")?;
        self.skip_value()
    }

    /// Skips one JSON value using the same budgets as the general parser.
    #[inline(always)]
    pub fn skip_value(&mut self) -> Option<()> {
        self.skip_ws();
        match self.peek_byte()? {
            b'"' => self.skip_string(),
            b't' => self.literal("true"),
            b'f' => self.literal("false"),
            b'n' => self.literal("null"),
            b'-' | b'0'..=b'9' => self.skip_number(),
            b'{' => self.skip_object(),
            b'[' => self.skip_array(),
            _ => None,
        }
    }

    fn skip_string(&mut self) -> Option<()> {
        let consumed = skip_json_string(self.remaining.as_bytes())?;
        self.check_string(consumed.saturating_sub(2))?;
        self.remaining = &self.remaining[consumed..];
        Some(())
    }

    fn skip_number(&mut self) -> Option<()> {
        let bytes = self.remaining.as_bytes();
        let end = compact_number_end(bytes, 0)?;
        self.check_number(end)?;
        self.remaining = &self.remaining[end..];
        Some(())
    }

    fn skip_object(&mut self) -> Option<()> {
        self.literal("{")?;
        self.enter()?;
        self.skip_ws();
        if self.literal("}").is_some() {
            self.leave();
            return Some(());
        }
        let mut members = 0usize;
        loop {
            self.skip_member()?;
            members += 1;
            self.check_members(members)?;
            self.skip_ws();
            if self.literal("}").is_some() {
                self.leave();
                return Some(());
            }
            self.literal(",")?;
            self.skip_ws();
            if self.peek_byte() == Some(b'}') {
                return None;
            }
        }
    }

    fn skip_array(&mut self) -> Option<()> {
        self.literal("[")?;
        self.enter()?;
        self.skip_ws();
        if self.literal("]").is_some() {
            self.leave();
            return Some(());
        }
        let mut members = 0usize;
        loop {
            self.skip_value()?;
            members += 1;
            self.check_members(members)?;
            self.skip_ws();
            if self.literal("]").is_some() {
                self.leave();
                return Some(());
            }
            self.literal(",")?;
            self.skip_ws();
            if self.peek_byte() == Some(b']') {
                return None;
            }
        }
    }

    /// Returns the unmatched suffix.
    #[must_use]
    #[inline(always)]
    pub const fn remaining(&self) -> &'a str {
        self.remaining
    }

    /// Returns true only when the recognizer consumed the complete input.
    #[must_use]
    #[inline(always)]
    pub const fn is_finished(&self) -> bool {
        self.remaining.is_empty()
    }
}

impl<'a> CanonicalBytesScanner<'a> {
    /// Starts matching a byte slice without a full-input UTF-8 pre-pass.
    #[must_use]
    #[inline(always)]
    pub const fn new(input: &'a [u8]) -> Self {
        Self::new_with(input, Limits::DEFAULT)
    }

    /// Starts matching with an explicit limit budget.
    #[must_use]
    #[inline(always)]
    pub const fn new_with(input: &'a [u8], limits: Limits) -> Self {
        Self {
            remaining: input,
            limits,
            depth: 0,
            spaced: false,
        }
    }

    /// Consumes an exact ASCII JSON fragment.
    #[inline(always)]
    pub fn literal(&mut self, expected: &str) -> Option<()> {
        self.remaining = self.remaining.strip_prefix(expected.as_bytes())?;
        Some(())
    }

    /// Consumes a JSON string with no escapes and validates only its payload.
    #[inline(always)]
    pub fn plain_string(&mut self) -> Option<&'a str> {
        let input = self.remaining.strip_prefix(b"\"")?;
        let end = memchr::memchr(b'"', input)?;
        let value = &input[..end];
        if value.iter().any(|byte| *byte == b'\\' || *byte < 0x20) {
            return None;
        }
        let value = core::str::from_utf8(value).ok()?;
        self.check_string(value.len())?;
        self.remaining = &input[end + 1..];
        Some(value)
    }

    /// Consumes an unescaped ASCII JSON string and returns its bytes.
    ///
    /// This is the fastest byte-input path for protocol identifiers and other
    /// fields whose canonical form is ASCII. Non-ASCII input returns `None` so
    /// the caller can fall back to [`Self::plain_string`] or a general parser.
    #[inline(always)]
    pub fn plain_ascii_string(&mut self) -> Option<&'a [u8]> {
        let input = self.remaining.strip_prefix(b"\"")?;
        let end = memchr::memchr(b'"', input)?;
        let value = &input[..end];
        if value
            .iter()
            .any(|byte| !byte.is_ascii() || *byte == b'\\' || *byte < 0x20)
        {
            return None;
        }
        self.check_string(value.len())?;
        self.remaining = &input[end + 1..];
        Some(value)
    }

    /// Consumes one unsigned JSON integer.
    #[inline(always)]
    pub fn unsigned(&mut self) -> Option<u64> {
        let first = *self.remaining.first()?;
        if !first.is_ascii_digit() {
            return None;
        }
        if first == b'0' && self.remaining.get(1).is_some_and(u8::is_ascii_digit) {
            return None;
        }

        let mut value = 0_u64;
        let mut length = 0;
        for &digit in self.remaining {
            if !digit.is_ascii_digit() {
                break;
            }
            value = value
                .checked_mul(10)?
                .checked_add(u64::from(digit - b'0'))?;
            length += 1;
        }
        self.check_number(length)?;
        self.remaining = &self.remaining[length..];
        Some(value)
    }

    /// Consumes a signed JSON integer that fits in `i64`.
    #[inline(always)]
    pub fn signed(&mut self) -> Option<i64> {
        let saved = self.remaining;
        let negative = if let Some(rest) = self.remaining.strip_prefix(b"-") {
            self.remaining = rest;
            true
        } else {
            false
        };
        let Some(magnitude) = self.unsigned() else {
            self.remaining = saved;
            return None;
        };
        if self
            .check_number(saved.len().saturating_sub(self.remaining.len()))
            .is_none()
        {
            self.remaining = saved;
            return None;
        }
        if negative {
            if magnitude == (i64::MAX as u64) + 1 {
                Some(i64::MIN)
            } else if let Ok(value) = i64::try_from(magnitude) {
                Some(-value)
            } else {
                self.remaining = saved;
                None
            }
        } else if let Ok(value) = i64::try_from(magnitude) {
            Some(value)
        } else {
            self.remaining = saved;
            None
        }
    }

    /// Consumes `true` or `false`.
    #[inline(always)]
    pub fn boolean(&mut self) -> Option<bool> {
        if let Some(remaining) = self.remaining.strip_prefix(b"true") {
            self.remaining = remaining;
            Some(true)
        } else if let Some(remaining) = self.remaining.strip_prefix(b"false") {
            self.remaining = remaining;
            Some(false)
        } else {
            None
        }
    }

    /// Skips space, tab, CR, and LF.
    #[inline(always)]
    pub fn skip_ws(&mut self) {
        let mut index = 0;
        while index < self.remaining.len()
            && matches!(self.remaining[index], b' ' | b'\t' | b'\n' | b'\r')
        {
            index += 1;
        }
        if index != 0 {
            self.remaining = &self.remaining[index..];
        }
    }

    /// Restores a previous [`Self::remaining`] snapshot.
    #[inline(always)]
    pub fn restore(&mut self, remaining: &'a [u8]) {
        self.remaining = remaining;
    }

    /// Captures input position and nesting so a failed compact try can rewind.
    #[must_use]
    #[inline(always)]
    pub const fn mark(&self) -> (&'a [u8], usize) {
        (self.remaining, self.depth)
    }

    /// Restores [`Self::mark`].
    #[inline(always)]
    pub fn rewind(&mut self, mark: (&'a [u8], usize)) {
        self.remaining = mark.0;
        self.depth = mark.1;
    }

    /// Selects the whitespace-tolerant generated layout after a compact miss.
    #[inline(always)]
    pub fn set_spaced(&mut self, spaced: bool) {
        self.spaced = spaced;
    }

    /// True when nested recognizers must allow whitespace around tokens.
    #[must_use]
    #[inline(always)]
    pub const fn is_spaced(&self) -> bool {
        self.spaced
    }

    /// Rejects a string token whose source payload exceeds `max_string`.
    #[must_use]
    #[inline(always)]
    pub fn check_string(&self, len: usize) -> Option<()> {
        (len <= self.limits.max_string).then_some(())
    }

    /// Next raw byte, without skipping whitespace.
    #[must_use]
    #[inline(always)]
    pub fn peek_byte(&self) -> Option<u8> {
        self.remaining.first().copied()
    }

    /// Enters one array or object. Fails when `max_depth` is exhausted.
    #[inline(always)]
    pub fn enter(&mut self) -> Option<()> {
        if self.depth >= self.limits.max_depth {
            return None;
        }
        self.depth += 1;
        Some(())
    }

    /// Leaves the current array or object.
    #[inline(always)]
    pub fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    /// Rejects an object or array that exceeded `max_collection`.
    #[must_use]
    #[inline(always)]
    pub fn check_members(&self, count: usize) -> Option<()> {
        (count <= self.limits.max_collection).then_some(())
    }

    #[inline(always)]
    fn check_number(&self, len: usize) -> Option<()> {
        (len <= self.limits.max_number).then_some(())
    }

    /// Skips one `key: value` member, including escaped strings and nesting.
    #[inline(always)]
    pub fn skip_member(&mut self) -> Option<()> {
        self.skip_ws();
        self.skip_string()?;
        self.skip_ws();
        self.literal(":")?;
        self.skip_value()
    }

    /// Skips one JSON value using the same budgets as the general parser.
    #[inline(always)]
    pub fn skip_value(&mut self) -> Option<()> {
        self.skip_ws();
        match self.peek_byte()? {
            b'"' => self.skip_string(),
            b't' => self.literal("true"),
            b'f' => self.literal("false"),
            b'n' => self.literal("null"),
            b'-' | b'0'..=b'9' => self.skip_number(),
            b'{' => self.skip_object(),
            b'[' => self.skip_array(),
            _ => None,
        }
    }

    fn skip_string(&mut self) -> Option<()> {
        let consumed = skip_json_string(self.remaining)?;
        self.check_string(consumed.saturating_sub(2))?;
        self.remaining = &self.remaining[consumed..];
        Some(())
    }

    fn skip_number(&mut self) -> Option<()> {
        let end = compact_number_end(self.remaining, 0)?;
        self.check_number(end)?;
        self.remaining = &self.remaining[end..];
        Some(())
    }

    fn skip_object(&mut self) -> Option<()> {
        self.literal("{")?;
        self.enter()?;
        self.skip_ws();
        if self.literal("}").is_some() {
            self.leave();
            return Some(());
        }
        let mut members = 0usize;
        loop {
            self.skip_member()?;
            members += 1;
            self.check_members(members)?;
            self.skip_ws();
            if self.literal("}").is_some() {
                self.leave();
                return Some(());
            }
            self.literal(",")?;
            self.skip_ws();
            if self.peek_byte() == Some(b'}') {
                return None;
            }
        }
    }

    fn skip_array(&mut self) -> Option<()> {
        self.literal("[")?;
        self.enter()?;
        self.skip_ws();
        if self.literal("]").is_some() {
            self.leave();
            return Some(());
        }
        let mut members = 0usize;
        loop {
            self.skip_value()?;
            members += 1;
            self.check_members(members)?;
            self.skip_ws();
            if self.literal("]").is_some() {
                self.leave();
                return Some(());
            }
            self.literal(",")?;
            self.skip_ws();
            if self.peek_byte() == Some(b']') {
                return None;
            }
        }
    }

    /// Returns the unmatched suffix.
    #[must_use]
    #[inline(always)]
    pub const fn remaining(&self) -> &'a [u8] {
        self.remaining
    }

    /// Returns true only when the recognizer consumed the complete input.
    #[must_use]
    #[inline(always)]
    pub const fn is_finished(&self) -> bool {
        self.remaining.is_empty()
    }
}

/// Returns the number of bytes consumed, including both quotes.
///
/// Escape and surrogate rules match the general parser. The payload between
/// quotes must be valid UTF-8 so a byte scanner cannot accept `\xFF` in an
/// extra field that the decoder would reject.
fn skip_json_string(bytes: &[u8]) -> Option<usize> {
    if bytes.first().copied() != Some(b'"') {
        return None;
    }
    let mut index = 1;
    while index < bytes.len() {
        match bytes[index] {
            b'"' => {
                core::str::from_utf8(&bytes[1..index]).ok()?;
                return Some(index + 1);
            }
            b'\\' => {
                index += 1;
                let escaped = *bytes.get(index)?;
                index += 1;
                match escaped {
                    b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => {}
                    b'u' => {
                        let code = hex_quad(bytes.get(index..)?)?;
                        index += 4;
                        if (0xD800..=0xDBFF).contains(&code) {
                            if bytes.get(index..index + 2) != Some(b"\\u") {
                                return None;
                            }
                            index += 2;
                            let low = hex_quad(bytes.get(index..)?)?;
                            index += 4;
                            if !(0xDC00..=0xDFFF).contains(&low) {
                                return None;
                            }
                        } else if (0xDC00..=0xDFFF).contains(&code) {
                            return None;
                        }
                    }
                    _ => return None,
                }
            }
            byte if byte < 0x20 => return None,
            _ => index += 1,
        }
    }
    None
}

fn hex_quad(bytes: &[u8]) -> Option<u16> {
    if bytes.len() < 4 {
        return None;
    }
    let mut value = 0_u16;
    for &digit in &bytes[..4] {
        value <<= 4;
        value |= match digit {
            b'0'..=b'9' => u16::from(digit - b'0'),
            b'a'..=b'f' => u16::from(digit - b'a' + 10),
            b'A'..=b'F' => u16::from(digit - b'A' + 10),
            _ => return None,
        };
    }
    Some(value)
}

fn compact_number_end(bytes: &[u8], mut index: usize) -> Option<usize> {
    if bytes.get(index) == Some(&b'-') {
        index += 1;
    }

    match bytes.get(index).copied()? {
        b'0' => {
            index += 1;
            if bytes.get(index).is_some_and(u8::is_ascii_digit) {
                return None;
            }
        }
        b'1'..=b'9' => {
            index += 1;
            while bytes.get(index).is_some_and(u8::is_ascii_digit) {
                index += 1;
            }
        }
        _ => return None,
    }

    if bytes.get(index) == Some(&b'.') {
        index += 1;
        let fraction_start = index;
        while bytes.get(index).is_some_and(u8::is_ascii_digit) {
            index += 1;
        }
        if index == fraction_start {
            return None;
        }
    }

    if matches!(bytes.get(index), Some(b'e' | b'E')) {
        index += 1;
        if matches!(bytes.get(index), Some(b'+' | b'-')) {
            index += 1;
        }
        let exponent_start = index;
        while bytes.get(index).is_some_and(u8::is_ascii_digit) {
            index += 1;
        }
        if index == exponent_start {
            return None;
        }
    }

    Some(index)
}
