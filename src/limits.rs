/// Resource limits applied by every parser entry point.
///
/// These bounds are allowed by JSON and exist so a protocol server can reject
/// a document before it becomes an allocation or recursion problem. The same
/// values apply to the Serde deserializer, [`crate::JsonCursor`], raw capture,
/// and generated [`crate::JsonObject`] decoders.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    /// Maximum nesting of arrays and objects. The default is 128.
    ///
    /// Parsing into a [`Value`](crate::Value) (and any recursive `Deserialize`
    /// type) recurses once per level, and this limit is what bounds the stack
    /// it can take. The recursion costs about 150 bytes a level on a 32-bit
    /// embedded target built for size (measured: 160 bytes on `thumbv7em` and
    /// 144 on `riscv32imc` at `opt-level = "z"`) and around 400 on a 64-bit host
    /// built for speed, so the default of 128 can take 20 KB of stack, more than
    /// a typical microcontroller task has. On a small stack, set a limit that
    /// fits it, for example `Limits::DEFAULT.max_depth(16)`: payloads for such a
    /// device are rarely nested deeper, and a deeper one is then a
    /// [`ErrorCategory::Limit`](crate::ErrorCategory::Limit) error instead of a
    /// stack overflow, which on a chip without a stack guard corrupts memory.
    /// [`Document`](crate::Document) parses (and drops) without recursion, so
    /// parsing's stack use does not depend on the depth of the input; the limit
    /// still applies. Converting a `Document` with
    /// [`Document::to_value`](crate::Document::to_value) or serializing its
    /// [`DocValue`](crate::DocValue) recurses once per level again, so raising
    /// this limit for a `Document` that will be converted or written out
    /// brings the stack problem back.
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
