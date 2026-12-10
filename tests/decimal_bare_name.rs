//! A `#[derive(JsonObject)]` field typed by the bare name `Decimal`, with no
//! attribute, is either the crate's `Decimal` (strict, through serde) or a
//! user's own `JsonObject` type of that name (a nested object, exactly as in
//! 0.2.0): the generated code dispatches through a hidden trait and the type
//! checker picks, so neither needs `#[blazingly(nested)]`.
#![cfg(feature = "derive")]

use blazingly_json::JsonObject;

// The user's own type, in another module, imported below by its bare name.
mod money {
    use blazingly_json::JsonObject;
    use serde::{Deserialize, Serialize};

    #[derive(Debug, PartialEq, JsonObject, Serialize, Deserialize)]
    pub struct Decimal {
        pub units: i64,
        pub scale: u64,
    }

    // A user type with a lifetime, also called `Decimal`.
    #[derive(Debug, PartialEq, JsonObject)]
    pub struct Borrowed<'a> {
        pub text: &'a str,
    }
}

// (b) The user's type, bare name, no attribute: every form 0.2.0 supported.
mod user {
    use super::money::Decimal;
    use blazingly_json::JsonObject;

    #[derive(Debug, PartialEq, JsonObject)]
    pub struct Payment {
        pub amount: Decimal,
        pub fee: Option<Decimal>,
        pub tip: Option<Decimal>,
        pub many: Vec<Decimal>,
    }

    // Object fields only: the canonical fast path serves it, as in 0.2.0.
    #[derive(Debug, PartialEq, JsonObject)]
    pub struct Flat {
        pub amount: Decimal,
        pub fee: Option<Decimal>,
        pub id: u64,
    }

    #[derive(Debug, PartialEq, JsonObject)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    pub struct Renamed {
        pub gross_total: Decimal,
        #[serde(default)]
        pub net_value: Option<Decimal>,
        #[serde(alias = "extra")]
        pub extra_fee: Decimal,
    }

    // A struct holding structs that hold the bare name, two levels down.
    #[derive(Debug, PartialEq, JsonObject)]
    pub struct Outer {
        pub flat: Flat,
        pub inner: Option<Inner>,
    }

    #[derive(Debug, PartialEq, JsonObject)]
    pub struct Inner {
        pub amount: Decimal,
    }

    // The explicit forms keep working on the bare name.
    #[derive(Debug, PartialEq, JsonObject)]
    pub struct Explicit {
        #[blazingly(nested)]
        pub nested: Decimal,
        #[blazingly(nested)]
        pub nested_opt: Option<Decimal>,
        #[blazingly(serde)]
        pub forced: Decimal,
    }

    // A user type with a lifetime and a name that is not the bare path.
    #[derive(Debug, PartialEq, JsonObject)]
    pub struct Lifetimes<'a> {
        pub borrowed: super::money::Borrowed<'a>,
        pub qualified: super::money::Decimal,
    }
}

// (a) The crate's type, bare name, no attribute.
mod ours {
    use blazingly_json::{Decimal, JsonObject};

    #[derive(Debug, PartialEq, JsonObject)]
    pub struct P {
        pub amount: Decimal,
        pub opt: Option<Decimal>,
        pub many: Vec<Decimal>,
    }

    #[derive(Debug, PartialEq, JsonObject)]
    pub struct Flat {
        pub id: u64,
        pub amount: Decimal,
        pub opt: Option<Decimal>,
    }

    #[derive(Debug, PartialEq, JsonObject)]
    #[serde(rename_all = "camelCase")]
    pub struct Renamed {
        pub gross_amount: Decimal,
        #[serde(default)]
        pub net_amount: Option<Decimal>,
    }

    #[derive(Debug, PartialEq, JsonObject)]
    pub struct Outer {
        #[blazingly(nested)]
        pub inner: Flat,
        pub total: Decimal,
    }
}

// The 0.2.0 output of the same shapes, from equivalent serde structs.
mod twin {
    use super::money::Decimal;
    use serde::{Deserialize, Serialize};

    #[derive(Serialize, Deserialize)]
    pub struct Payment {
        pub amount: Decimal,
        pub fee: Option<Decimal>,
        pub tip: Option<Decimal>,
        pub many: Vec<Decimal>,
    }
}

fn dec(text: &str) -> blazingly_json::Decimal {
    text.parse().unwrap()
}

fn money(units: i64, scale: u64) -> money::Decimal {
    money::Decimal { units, scale }
}

fn payment() -> user::Payment {
    user::Payment {
        amount: money(1990, 2),
        fee: Some(money(5, 1)),
        tip: None,
        many: vec![money(1, 0), money(-2, 3)],
    }
}

const PAYMENT_JSON: &str = r#"{"amount":{"units":1990,"scale":2},"fee":{"units":5,"scale":1},"tip":null,"many":[{"units":1,"scale":0},{"units":-2,"scale":3}]}"#;

#[test]
fn user_decimal_encodes_exactly_as_0_2_0_did() {
    let payment = payment();
    // Written out by hand: declaration order, an object per Decimal, `null`
    // for an absent option, the serde array for the Vec.
    assert_eq!(payment.encode_string().unwrap(), PAYMENT_JSON);
    assert_eq!(payment.encode_vec().unwrap(), PAYMENT_JSON.as_bytes());
    // And as the equivalent serde struct writes it.
    let twin = twin::Payment {
        amount: money(1990, 2),
        fee: Some(money(5, 1)),
        tip: None,
        many: vec![money(1, 0), money(-2, 3)],
    };
    assert_eq!(blazingly_json::to_string(&twin).unwrap(), PAYMENT_JSON);
    assert_eq!(serde_json::to_string(&twin).unwrap(), PAYMENT_JSON);
}

#[test]
fn user_decimal_decodes_every_form() {
    let payment = user::Payment::from_json_str(PAYMENT_JSON).unwrap();
    assert_eq!(payment, self::payment());
    assert_eq!(
        user::Payment::from_json_slice(PAYMENT_JSON.as_bytes()).unwrap(),
        self::payment()
    );
    // Key order, whitespace, an absent option and a present null.
    let text = r#" { "many" : [ ] , "amount" : { "scale" : 2 , "units" : 7 } } "#;
    let payment = user::Payment::from_json_str(text).unwrap();
    assert_eq!(payment.amount, money(7, 2));
    assert_eq!(payment.fee, None);
    assert_eq!(payment.many.len(), 0);
    // A Decimal that is a number, a string or null is not an object.
    for bad in [
        r#"{"amount":19.90,"many":[]}"#,
        r#"{"amount":"19.90","many":[]}"#,
        r#"{"amount":null,"many":[]}"#,
        r#"{"amount":{"units":1},"many":[]}"#,
        r#"{"amount":{"units":1,"scale":2},"fee":5,"many":[]}"#,
    ] {
        let error = user::Payment::from_json_str(bad).unwrap_err();
        assert_eq!(
            error.category(),
            blazingly_json::ErrorCategory::Data,
            "{bad}: {error}"
        );
    }
    let error = user::Payment::from_json_str(r#"{"many":[]}"#).unwrap_err();
    assert!(error.to_string().contains("amount"), "{error}");
}

#[test]
fn user_decimal_keeps_the_canonical_fast_path() {
    // Object fields only: the exact-layout recognizer reads it (as in 0.2.0),
    // compact and with whitespace, from a str and from bytes.
    let text = r#"{"amount":{"units":1990,"scale":2},"fee":{"units":5,"scale":1},"id":9}"#;
    let expected = user::Flat {
        amount: money(1990, 2),
        fee: Some(money(5, 1)),
        id: 9,
    };
    assert_eq!(user::Flat::recognize_str(text), Some(expected));
    assert!(user::Flat::recognize_slice(text.as_bytes()).is_some());
    let spaced = r#"{ "amount" : { "units" : 1 , "scale" : 0 } , "fee" : null , "id" : 1 }"#;
    let flat = user::Flat::recognize_str(spaced).unwrap();
    assert_eq!(flat.amount, money(1, 0));
    assert_eq!(flat.fee, None);
    assert!(user::Flat::recognize_slice(spaced.as_bytes()).is_some());
    // An absent optional Decimal is recognized too.
    assert!(user::Flat::recognize_str(r#"{"amount":{"units":1,"scale":0},"id":1}"#).is_some());
    // The Vec (a serde field) is what takes the Payment off the fast path.
    assert!(user::Payment::recognize_str(PAYMENT_JSON).is_none());
    assert!(user::Payment::from_json_str(PAYMENT_JSON).is_ok());
    // A mismatch falls back to the general decoder, which reports the error.
    assert!(user::Flat::recognize_str(r#"{"amount":19.90,"id":1}"#).is_none());
    assert!(user::Flat::from_json_str(r#"{"amount":19.90,"id":1}"#).is_err());
}

#[test]
fn user_decimal_round_trips_in_modules_and_nested_structs() {
    let outer = user::Outer {
        flat: user::Flat {
            amount: money(1, 2),
            fee: None,
            id: 3,
        },
        inner: Some(user::Inner {
            amount: money(4, 5),
        }),
    };
    let text = outer.encode_string().unwrap();
    assert_eq!(
        text,
        r#"{"flat":{"amount":{"units":1,"scale":2},"fee":null,"id":3},"inner":{"amount":{"units":4,"scale":5}}}"#
    );
    assert_eq!(user::Outer::from_json_str(&text).unwrap(), outer);
    assert!(user::Outer::recognize_str(&text).is_some());

    let renamed = user::Renamed {
        gross_total: money(10, 1),
        net_value: Some(money(9, 1)),
        extra_fee: money(1, 1),
    };
    let text = renamed.encode_string().unwrap();
    assert_eq!(
        text,
        r#"{"grossTotal":{"units":10,"scale":1},"netValue":{"units":9,"scale":1},"extraFee":{"units":1,"scale":1}}"#
    );
    assert_eq!(user::Renamed::from_json_str(&text).unwrap(), renamed);
    let aliased = r#"{"grossTotal":{"units":10,"scale":1},"extra":{"units":1,"scale":1}}"#;
    assert_eq!(
        user::Renamed::from_json_str(aliased).unwrap().net_value,
        None
    );
    assert!(user::Renamed::from_json_str(
        r#"{"grossTotal":{"units":1,"scale":1},"extraFee":{"units":1,"scale":1},"x":1}"#
    )
    .is_err());
}

#[test]
fn explicit_attributes_still_work_on_the_bare_name() {
    let explicit = user::Explicit {
        nested: money(1, 0),
        nested_opt: Some(money(2, 1)),
        forced: money(3, 2),
    };
    // `serde` writes the struct through serde: the same object.
    let text = explicit.encode_string().unwrap();
    assert_eq!(
        text,
        r#"{"nested":{"units":1,"scale":0},"nested_opt":{"units":2,"scale":1},"forced":{"units":3,"scale":2}}"#
    );
    assert_eq!(user::Explicit::from_json_str(&text).unwrap(), explicit);
}

#[test]
fn a_user_type_with_a_lifetime_and_a_qualified_name_are_objects() {
    let text = r#"{"borrowed":{"text":"hi"},"qualified":{"units":1,"scale":2}}"#;
    let value = user::Lifetimes::from_json_str(text).unwrap();
    assert_eq!(value.borrowed.text, "hi");
    assert_eq!(value.qualified, money(1, 2));
    assert_eq!(value.encode_string().unwrap(), text);
}

#[test]
fn the_crates_decimal_by_bare_name_reads_strictly() {
    let p = ours::P::from_json_str(r#"{"amount":19.90,"opt":0.50,"many":[1.0,2,3.250]}"#).unwrap();
    assert!(p.amount.is_identical(dec("19.90")));
    assert!(p.opt.unwrap().is_identical(dec("0.50")));
    assert_eq!(p.many.len(), 3);
    assert!(p.many[0].is_identical(dec("1.0")));
    assert!(p.many[2].is_identical(dec("3.250")));
    // A plain string and a big integer, exactly.
    let p = ours::P::from_json_slice(br#"{"many":[],"opt":null,"amount":"1.000000000000000001"}"#)
        .unwrap();
    assert!(p.amount.is_identical(dec("1.000000000000000001")));
    assert_eq!(p.opt, None);
    let p =
        ours::P::from_json_str(r#"{"amount":99999999999999999999999999999999999999,"many":[]}"#)
            .unwrap();
    assert_eq!(p.amount.to_string(), "9".repeat(38));
    // Anything else is a data error, never a rounded value.
    for bad in [
        r#"{"amount":null,"many":[]}"#,
        r#"{"amount":[],"many":[]}"#,
        r#"{"amount":{"units":1,"scale":2},"many":[]}"#,
        r#"{"amount":"1e5","many":[]}"#,
        r#"{"amount":1e999999,"many":[]}"#,
        r#"{"amount":999999999999999999999999999999999999999,"many":[]}"#,
        r#"{"amount":1,"opt":"x","many":[]}"#,
        r#"{"amount":1,"many":[null]}"#,
    ] {
        let error = ours::P::from_json_str(bad).unwrap_err();
        assert_eq!(
            error.category(),
            blazingly_json::ErrorCategory::Data,
            "{bad}: {error}"
        );
    }
    let error = ours::P::from_json_str(r#"{"many":[]}"#).unwrap_err();
    assert!(error.to_string().contains("amount"), "{error}");
}

#[test]
fn the_crates_decimal_by_bare_name_writes_strings() {
    let p = ours::P {
        amount: dec("19.90"),
        opt: Some(dec("0.50")),
        many: vec![dec("1.0"), dec("2")],
    };
    let text = p.encode_string().unwrap();
    assert_eq!(
        text,
        r#"{"amount":"19.90","opt":"0.50","many":["1.0","2"]}"#
    );
    assert_eq!(ours::P::from_json_str(&text).unwrap(), p);
    let none = ours::P {
        amount: dec("-1"),
        opt: None,
        many: Vec::new(),
    };
    assert_eq!(
        none.encode_string().unwrap(),
        r#"{"amount":"-1","opt":null,"many":[]}"#
    );
}

#[test]
fn the_crates_decimal_is_not_on_the_fast_path_and_falls_back() {
    // Required field: the recognizer steps aside at once; the decoder reads it.
    let text = r#"{"id":1,"amount":19.90,"opt":0.50}"#;
    assert!(ours::Flat::recognize_str(text).is_none());
    assert!(ours::Flat::recognize_slice(text.as_bytes()).is_none());
    let flat = ours::Flat::from_json_str(text).unwrap();
    assert!(flat.amount.is_identical(dec("19.90")));
    let flat = ours::Flat::from_json_slice(br#"{"id":1,"amount":7}"#).unwrap();
    assert_eq!(flat.opt, None);

    let text = r#"{"grossAmount":1.10,"netAmount":1.00}"#;
    let renamed = ours::Renamed::from_json_str(text).unwrap();
    assert!(renamed.gross_amount.is_identical(dec("1.10")));
    assert!(renamed.net_amount.unwrap().is_identical(dec("1.00")));
    assert_eq!(
        renamed.encode_string().unwrap(),
        r#"{"grossAmount":"1.10","netAmount":"1.00"}"#
    );

    let outer =
        ours::Outer::from_json_str(r#"{"inner":{"id":2,"amount":0.5},"total":"3.00"}"#).unwrap();
    assert!(outer.total.is_identical(dec("3.00")));
    assert!(outer.inner.amount.is_identical(dec("0.5")));
}
