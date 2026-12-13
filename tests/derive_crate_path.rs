//! `#[blazingly(crate = "path")]`: the generated code names the path it is
//! given instead of `blazingly_json`, so a dependency renamed in `Cargo.toml`
//! (`bj = { package = "blazingly-json" }`) or reached through another crate's
//! re-export compiles.
//!
//! The test has no renamed dependency, so each module below shuts the default
//! name out instead: an empty `mod blazingly_json {}` shadows the extern crate
//! there, which makes every `blazingly_json::...` path in the generated code
//! fail to resolve. A derive that still wrote the default path would not
//! compile in these modules.
#![cfg(feature = "derive")]

mod renamed {
    mod blazingly_json {}

    use ::blazingly_json as bj;
    use bj::JsonObject;
    use std::borrow::Cow;

    #[derive(Debug, PartialEq, JsonObject)]
    #[blazingly(crate = "bj")]
    pub struct Inner {
        pub id: u64,
    }

    #[derive(Debug, PartialEq, JsonObject)]
    #[blazingly(crate = "bj", omit_none)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    pub struct Every<'a> {
        pub flag: bool,
        pub unsigned_count: u64,
        pub signed_count: i64,
        pub text: &'a str,
        pub owned: String,
        pub cow: Cow<'a, str>,
        pub raw: bj::RawJson<'a>,
        pub nested: Inner,
        pub maybe_nested: Option<Inner>,
        pub list: Vec<u8>,
        pub value: bj::Value,
        pub amount: bj::Decimal,
        pub fee: Option<bj::Decimal>,
        pub opt_text: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub tags: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub note: Option<&'a str>,
        #[blazingly(serde)]
        pub forced: Option<u32>,
    }

    #[derive(Debug, PartialEq, JsonObject)]
    #[blazingly(crate = "bj")]
    struct ComplexField {
        value: bj::Complex32,
    }

    #[test]
    fn a_complex_field_uses_the_renamed_crate_path() {
        let value = ComplexField::from_json_str(r#"{"value":[1.5,-2]}"#).unwrap();
        assert_eq!(value.value, bj::Complex32::new(1.5, -2.0));
        assert_eq!(value.encode_string().unwrap(), r#"{"value":[1.5,-2.0]}"#);
    }

    pub const TEXT: &str = concat!(
        r#"{"flag":true,"unsignedCount":7,"signedCount":-2,"text":"t","owned":"o","cow":"c","#,
        r#""raw":[1, 2],"nested":{"id":1},"maybeNested":{"id":2},"list":[1,2],"#,
        r#""value":{"k":null},"amount":1.50,"fee":2,"optText":"x","tags":["a"],"note":"n","forced":9}"#
    );
}

mod absolute {
    mod blazingly_json {}

    use ::blazingly_json::JsonObject as _;

    // An absolute path to the real crate, spelled out.
    #[derive(Debug, PartialEq, ::blazingly_json::JsonObject)]
    #[blazingly(crate = "::blazingly_json")]
    pub struct Absolute<'a> {
        pub method: &'a str,
        pub id: Option<u64>,
    }

    #[test]
    fn an_absolute_path_works_where_the_bare_name_is_shadowed() {
        let value = Absolute::from_json_str(r#"{"method":"m","id":3}"#).unwrap();
        assert_eq!(value.id, Some(3));
        assert_eq!(value.encode_string().unwrap(), r#"{"method":"m","id":3}"#);
    }
}

mod reexport {
    mod blazingly_json {}

    // A crate that re-exports this one (a facade) names its own path.
    mod facade {
        pub use ::blazingly_json as json;
    }

    use ::blazingly_json::JsonObject as _;

    #[derive(Debug, PartialEq, ::blazingly_json::JsonObject)]
    #[blazingly(crate = "facade::json")]
    pub struct ThroughFacade {
        pub name: String,
        pub amount: facade::json::Decimal,
    }

    #[test]
    fn a_facade_re_export_path_works() {
        let value = ThroughFacade::from_json_str(r#"{"name":"n","amount":3.10}"#).unwrap();
        assert_eq!(value.name, "n");
        assert_eq!(
            value.encode_string().unwrap(),
            r#"{"name":"n","amount":"3.10"}"#
        );
    }
}

#[test]
fn every_field_kind_decodes_and_encodes_through_a_renamed_crate() {
    use blazingly_json::JsonObject;
    use renamed::{Every, Inner, TEXT};

    let value = Every::from_json_str(TEXT).unwrap();
    assert!(value.flag);
    assert_eq!(value.unsigned_count, 7);
    assert_eq!(value.signed_count, -2);
    assert_eq!(
        (value.text, value.owned.as_str(), &*value.cow),
        ("t", "o", "c")
    );
    assert_eq!(value.raw.get(), "[1, 2]");
    assert_eq!(value.nested, Inner { id: 1 });
    assert_eq!(value.maybe_nested, Some(Inner { id: 2 }));
    assert_eq!(value.list, [1, 2]);
    assert!(value.amount.is_identical("1.50".parse().unwrap()));
    assert!(value.fee.unwrap().is_identical("2".parse().unwrap()));
    assert_eq!(value.tags, ["a"]);
    assert_eq!(value.note, Some("n"));
    assert_eq!(value.forced, Some(9));
    // The order-independent decoder and the slice reader agree.
    assert_eq!(Every::decode_str(TEXT).unwrap(), value);
    assert_eq!(Every::from_json_slice(TEXT.as_bytes()).unwrap(), value);

    let written = value.encode_string().unwrap();
    assert_eq!(Every::from_json_str(&written).unwrap(), value, "{written}");

    // `omit_none` and the predicates are honoured in the renamed form too.
    let mut bare = value;
    bare.maybe_nested = None;
    bare.fee = None;
    bare.opt_text = None;
    bare.tags = Vec::new();
    bare.note = None;
    bare.forced = None;
    let written = bare.encode_string().unwrap();
    for gone in ["maybeNested", "fee", "optText", "tags", "note", "forced"] {
        assert!(!written.contains(gone), "{written}");
    }
}

#[test]
fn an_exact_layout_input_still_takes_the_fast_path_through_a_renamed_crate() {
    use blazingly_json::JsonObject;

    #[derive(Debug, PartialEq, JsonObject)]
    struct Plain<'a> {
        method: &'a str,
        id: Option<u64>,
    }
    // The same fields, derived with the path spelled out: same behaviour.
    #[derive(Debug, PartialEq, JsonObject)]
    #[blazingly(crate = "blazingly_json")]
    struct Spelled<'a> {
        method: &'a str,
        id: Option<u64>,
    }
    let text = r#"{"method":"m","id":4}"#;
    let plain = Plain::recognize_str(text).unwrap();
    let spelled = Spelled::recognize_str(text).unwrap();
    assert_eq!((plain.method, plain.id), (spelled.method, spelled.id));
    assert_eq!(
        plain.encode_string().unwrap(),
        spelled.encode_string().unwrap()
    );
}
