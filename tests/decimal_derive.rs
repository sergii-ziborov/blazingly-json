//! `#[derive(JsonObject)]` with `Decimal` fields: the type is read through the
//! serde path (the exact number token), in a field, an `Option` and a `Vec`.
#![cfg(feature = "derive")]

use blazingly_json::{Decimal, ErrorCategory, JsonObject};

fn dec(text: &str) -> Decimal {
    text.parse().unwrap()
}

#[derive(Debug, PartialEq, JsonObject)]
#[serde(rename_all = "camelCase")]
struct Invoice<'a> {
    id: &'a str,
    amount: Decimal,
    #[serde(default)]
    fee_total: Option<Decimal>,
    #[serde(default)]
    lines: Vec<Decimal>,
}

#[derive(Debug, PartialEq, JsonObject)]
struct Wrapper<'a> {
    #[blazingly(nested)]
    invoice: Invoice<'a>,
    #[blazingly(serde)]
    total: Decimal,
}

#[test]
fn reads_numbers_exactly_with_their_scale() {
    let invoice = Invoice::from_json_str(
        r#"{"id":"a","amount":19.90,"feeTotal":0.50,"lines":[1.0,2,3.250]}"#,
    )
    .unwrap();
    assert_eq!(invoice.id, "a");
    assert!(invoice.amount.is_identical(dec("19.90")));
    assert!(invoice.fee_total.unwrap().is_identical(dec("0.50")));
    assert_eq!(invoice.lines.len(), 3);
    assert!(invoice.lines[0].is_identical(dec("1.0")));
    assert!(invoice.lines[2].is_identical(dec("3.250")));
}

#[test]
fn reads_strings_and_big_amounts_exactly() {
    let invoice =
        Invoice::from_json_slice(br#"{"amount":"1.000000000000000001","id":"b","feeTotal":null}"#)
            .unwrap();
    assert!(invoice.amount.is_identical(dec("1.000000000000000001")));
    assert_eq!(invoice.fee_total, None);
    assert_eq!(invoice.lines.len(), 0);
    let invoice =
        Invoice::from_json_str(r#"{"id":"c","amount":99999999999999999999999999999999999999}"#)
            .unwrap();
    assert_eq!(invoice.amount.to_string(), "9".repeat(38));
}

#[test]
fn a_bad_amount_is_a_data_error() {
    for bad in [
        r#"{"id":"a","amount":null}"#,
        r#"{"id":"a","amount":[]}"#,
        r#"{"id":"a","amount":"1e5"}"#,
        r#"{"id":"a","amount":1e999999}"#,
        r#"{"id":"a","amount":999999999999999999999999999999999999999}"#,
    ] {
        let error = Invoice::from_json_str(bad).unwrap_err();
        assert_eq!(error.category(), ErrorCategory::Data, "{bad}: {error}");
    }
    let error = Invoice::from_json_str(r#"{"id":"a"}"#).unwrap_err();
    assert!(error.to_string().contains("amount"), "{error}");
}

#[test]
fn encodes_the_string_form_and_reads_it_back() {
    let invoice = Invoice {
        id: "a",
        amount: dec("19.90"),
        fee_total: Some(dec("0.50")),
        lines: vec![dec("1.0"), dec("2")],
    };
    let text = invoice.encode_string().unwrap();
    assert_eq!(
        text,
        r#"{"id":"a","amount":"19.90","feeTotal":"0.50","lines":["1.0","2"]}"#
    );
    assert_eq!(Invoice::from_json_str(&text).unwrap(), invoice);
}

#[test]
fn decimal_is_not_on_the_canonical_fast_path() {
    // A `Decimal` field is read through serde, so the canonical scanner steps
    // aside and the general decoder runs: the result is the same.
    let text = r#"{"id":"a","amount":19.90,"feeTotal":0.50,"lines":[]}"#;
    assert!(Invoice::recognize_str(text).is_none());
    assert!(Invoice::from_json_str(text).is_ok());
}

#[test]
fn nested_and_forced_serde_fields() {
    let wrapper =
        Wrapper::from_json_str(r#"{"total":120.00,"invoice":{"id":"a","amount":19.90}}"#).unwrap();
    assert!(wrapper.total.is_identical(dec("120.00")));
    assert!(wrapper.invoice.amount.is_identical(dec("19.90")));
}

// A user's own `#[derive(JsonObject)]` type that happens to be called
// `Decimal` keeps working as a field, as it did in 0.2.0.
mod money {
    use blazingly_json::JsonObject;

    #[derive(Debug, PartialEq, JsonObject)]
    pub struct Decimal {
        pub units: i64,
        pub scale: u64,
    }
}

#[derive(Debug, PartialEq, JsonObject)]
struct Order {
    price: money::Decimal,
    maybe: Option<money::Decimal>,
}

#[derive(Debug, PartialEq, JsonObject)]
struct OrderOurs {
    price: blazingly_json::Decimal,
    other: ::blazingly_json::Decimal,
}

mod bare {
    use super::money::Decimal;
    use blazingly_json::JsonObject;

    // A bare `Decimal` imported from a user module: no attribute needed, the
    // compiler picks the user's object type (tests/decimal_bare_name.rs has
    // the full matrix). `#[blazingly(nested)]` is still accepted.
    #[derive(Debug, PartialEq, JsonObject)]
    pub struct Order {
        pub price: Decimal,
        pub maybe: Option<Decimal>,
        #[blazingly(nested)]
        pub explicit: Decimal,
    }
}

#[test]
fn a_users_own_type_named_decimal_is_still_an_object() {
    let order =
        Order::from_json_str(r#"{"price":{"units":1990,"scale":2},"maybe":{"units":1,"scale":0}}"#)
            .unwrap();
    assert_eq!(order.price.units, 1990);
    assert_eq!(order.price.scale, 2);
    assert_eq!(order.maybe.map(|d| d.units), Some(1));
    // The canonical fast path still serves a type with only object fields.
    let text = r#"{"price":{"units":1990,"scale":2},"maybe":null}"#;
    assert!(Order::from_json_str(text).is_ok());
}

#[test]
fn a_path_through_blazingly_json_is_the_crates_decimal() {
    let order = OrderOurs::from_json_str(r#"{"price":19.90,"other":-0.50}"#).unwrap();
    assert!(order.price.is_identical(dec("19.90")));
    assert!(order.other.is_identical(dec("-0.50")));
}

#[test]
fn a_bare_user_type_named_decimal_needs_no_attribute() {
    let text = r#"{"price":{"units":5,"scale":1},"maybe":null,"explicit":{"units":6,"scale":0}}"#;
    let order = bare::Order::from_json_str(text).unwrap();
    assert_eq!(order.price.units, 5);
    assert_eq!(order.maybe, None);
    assert_eq!(order.explicit.units, 6);
    assert_eq!(order.encode_string().unwrap(), text);
}
