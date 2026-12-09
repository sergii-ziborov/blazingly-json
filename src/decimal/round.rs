use core::cmp::Ordering;

/// How to round the part of a decimal that is dropped. There is no default:
/// every rounding call names a mode.
///
/// The names say what happens to the value, not to the sign: "away from
/// zero" and "toward zero" are the Java `UP` and `DOWN`, and `Ceiling` and
/// `Floor` are the directed modes toward positive and negative infinity.
/// Each variant carries the names other libraries use as a doc alias, so a
/// search for `HALF_UP` or `MidpointNearestEven` finds it.
///
/// Rounding 2.5, -2.5, 1.6 and 1.1 to a whole number:
///
/// | mode | 2.5 | -2.5 | 1.6 | 1.1 |
/// |---|---|---|---|---|
/// | `HalfEven` | 2 | -2 | 2 | 1 |
/// | `HalfAwayFromZero` | 3 | -3 | 2 | 1 |
/// | `HalfTowardZero` | 2 | -2 | 2 | 1 |
/// | `AwayFromZero` | 3 | -3 | 2 | 2 |
/// | `TowardZero` | 2 | -2 | 1 | 1 |
/// | `Ceiling` | 3 | -2 | 2 | 2 |
/// | `Floor` | 2 | -3 | 1 | 1 |
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RoundingMode {
    /// To the nearest value; a tie goes to the even neighbour (banker's
    /// rounding). The only mode that does not drift when many ties are summed.
    #[doc(alias = "HALF_EVEN")]
    #[doc(alias = "ROUND_HALF_EVEN")]
    #[doc(alias = "MidpointNearestEven")]
    #[doc(alias = "ToEven")]
    #[doc(alias = "BankersRounding")]
    HalfEven,
    /// To the nearest value; a tie goes away from zero (what school
    /// arithmetic calls "round half up": 2.5 is 3 and -2.5 is -3).
    #[doc(alias = "HALF_UP")]
    #[doc(alias = "ROUND_HALF_UP")]
    #[doc(alias = "MidpointAwayFromZero")]
    #[doc(alias = "RoundHalfUp")]
    HalfAwayFromZero,
    /// To the nearest value; a tie goes toward zero (2.5 is 2 and -2.5 is -2).
    #[doc(alias = "HALF_DOWN")]
    #[doc(alias = "ROUND_HALF_DOWN")]
    #[doc(alias = "MidpointTowardZero")]
    #[doc(alias = "RoundHalfDown")]
    HalfTowardZero,
    /// Away from zero whenever anything is dropped (a ceiling of the
    /// magnitude): 1.1 is 2 and -1.1 is -2.
    #[doc(alias = "UP")]
    #[doc(alias = "ROUND_UP")]
    #[doc(alias = "RoundUp")]
    AwayFromZero,
    /// Toward zero: the dropped digits are cut off (truncation).
    #[doc(alias = "DOWN")]
    #[doc(alias = "ROUND_DOWN")]
    #[doc(alias = "ToZero")]
    #[doc(alias = "RoundDown")]
    #[doc(alias = "Truncate")]
    TowardZero,
    /// Toward positive infinity: 1.1 is 2 and -1.1 is -1.
    #[doc(alias = "CEILING")]
    #[doc(alias = "ROUND_CEILING")]
    #[doc(alias = "ToPositiveInfinity")]
    Ceiling,
    /// Toward negative infinity: 1.1 is 1 and -1.1 is -2.
    #[doc(alias = "FLOOR")]
    #[doc(alias = "ROUND_FLOOR")]
    #[doc(alias = "ToNegativeInfinity")]
    Floor,
}

impl RoundingMode {
    /// Whether the magnitude of a truncated quotient goes up by one.
    ///
    /// `exact`: nothing was dropped. `half`: the dropped part compared with
    /// half a unit. `odd`: the truncated magnitude is odd. `negative`: the
    /// sign of the value.
    pub(super) fn increments(self, negative: bool, odd: bool, exact: bool, half: Ordering) -> bool {
        if exact {
            return false;
        }
        match self {
            Self::TowardZero => false,
            Self::AwayFromZero => true,
            Self::Ceiling => !negative,
            Self::Floor => negative,
            Self::HalfAwayFromZero => half != Ordering::Less,
            Self::HalfTowardZero => half == Ordering::Greater,
            Self::HalfEven => half == Ordering::Greater || (half == Ordering::Equal && odd),
        }
    }
}
