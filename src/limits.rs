/// Resource limits applied by every parser entry point.
///
/// These bounds are allowed by JSON and exist so a protocol server can reject
/// a document before it becomes an allocation or recursion problem. The same
/// values apply to the Serde deserializer, [`crate::JsonCursor`], raw capture,
/// and generated [`crate::JsonObject`] decoders.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    /// Maximum nesting of arrays and objects. The default is 128.
    pub max_depth: usize,
    /// Maximum accepted input length in bytes.
    pub max_input: usize,
    /// Maximum accepted JSON string **source payload** in bytes — the bytes
    /// between the opening and closing quotes, before escape decoding.
    ///
    /// Materialize, skip, and raw capture all use this unit, and the check
    /// runs before a decoded `String` is allocated.
    pub max_string: usize,
    /// Maximum accepted number token length in bytes.
    ///
    /// A number kept as text (an integer outside the `i64`/`u64` range, and
    /// with the `arbitrary_precision` feature also a float or `-0`) is one
    /// allocation the size of its token in `Value` and `Number`, and none in
    /// `Document`, so a 10 MB digit string becomes a 10 MB allocation: set
    /// this for untrusted input.
    pub max_number: usize,
    /// Maximum accepted array length or object member count.
    pub max_collection: usize,
}

impl Limits {
    /// The crate default: depth 128 and no other finite budgets.
    pub const DEFAULT: Self = Self {
        max_depth: 128,
        max_input: usize::MAX,
        max_string: usize::MAX,
        max_number: usize::MAX,
        max_collection: usize::MAX,
    };

    #[must_use]
    pub const fn max_depth(mut self, value: usize) -> Self {
        self.max_depth = value;
        self
    }

    #[must_use]
    pub const fn max_input(mut self, value: usize) -> Self {
        self.max_input = value;
        self
    }

    #[must_use]
    pub const fn max_string(mut self, value: usize) -> Self {
        self.max_string = value;
        self
    }

    #[must_use]
    pub const fn max_number(mut self, value: usize) -> Self {
        self.max_number = value;
        self
    }

    #[must_use]
    pub const fn max_collection(mut self, value: usize) -> Self {
        self.max_collection = value;
        self
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self::DEFAULT
    }
}
