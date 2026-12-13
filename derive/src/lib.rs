//! `#[derive(JsonObject)]` for `blazingly-json`.
//!
//! Supported container attributes: `deny_unknown_fields`, `rename_all`.
//! Supported field attributes: `rename`, `alias`, `default`, `borrow`, `skip`,
//! `skip_deserializing`, `skip_serializing`, `skip_serializing_if`.
//!
//! Extra `blazingly` field attributes: `nested` (require a nested
//! `JsonObject`) and `serde` (force the Serde fallback).
//!
//! Extra `blazingly` container attributes: `crate = "path"` (the path to this
//! crate in the generated code, for a dependency renamed in `Cargo.toml` or
//! re-exported by another crate; `blazingly_json` by default) and `omit_none`
//! (leave a `None` field out of the encoded object instead of writing `null`).
//!
//! Any other `serde` or `blazingly` attribute is a compile error.
//!
//! # Encoding follows serde
//!
//! `encode_to` writes the same bytes as `serde_json::to_string` for the same
//! struct (and the same `serde` attributes): a `None` field is written as
//! `null`, unless it carries `#[serde(skip_serializing_if = "Option::is_none")]`
//! (or the container carries `#[blazingly(omit_none)]`), and
//! `skip_serializing_if = "path"` calls `path(&self.field)` and leaves the
//! member out, comma included, when it returns `true`.
//!
//! # Limits
//!
//! A struct has at most 64 fields (duplicates are tracked in a 64-bit mask),
//! serde has no such cap; a larger struct needs the serde path
//! (`from_str`, `to_string`), which every `serde` attribute works through.
//!
//! A field typed `Decimal`, or by a path ending in `Decimal` that does not go
//! through `blazingly_json` (`money::Decimal`, `types::Decimal`,
//! `crate::Decimal`), is either `blazingly_json::Decimal` (reached through a
//! `use` or a re-export) or a user's own `JsonObject` type; the derive cannot
//! tell, so the generated code resolves it through
//! `blazingly_json::__private::DecimalOrObject`.

use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{format_ident, quote};
use std::collections::{BTreeSet, HashSet};
use std::fmt::Write as _;
use syn::ext::IdentExt;
use syn::meta::ParseNestedMeta;
use syn::{
    parse_macro_input, Attribute, Data, DeriveInput, Error, Fields, GenericParam, Generics, Ident,
    Lifetime, LitStr, Result, Type,
};

const CONTAINER_SERDE: &[&str] = &["deny_unknown_fields", "rename_all"];
const FIELD_SERDE: &[&str] = &[
    "rename",
    "alias",
    "default",
    "borrow",
    "skip",
    "skip_deserializing",
    "skip_serializing",
    "skip_serializing_if",
];
const CONTAINER_BLAZINGLY: &[&str] = &["deny_unknown_fields", "rename_all", "omit_none", "crate"];
const FIELD_BLAZINGLY: &[&str] = &[
    "rename",
    "alias",
    "default",
    "borrow",
    "skip",
    "skip_deserializing",
    "skip_serializing",
    "skip_serializing_if",
    "nested",
    "serde",
];

#[proc_macro_derive(JsonObject, attributes(serde, blazingly))]
pub fn derive_json_object(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand(input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

fn expand(input: DeriveInput) -> Result<TokenStream2> {
    let container = parse_container_attrs(&input.attrs)?;
    let Data::Struct(data) = &input.data else {
        return Err(Error::new_spanned(
            &input,
            "JsonObject can only be derived for structs",
        ));
    };
    let fields = match &data.fields {
        Fields::Named(fields) => fields
            .named
            .iter()
            .map(|field| parsed_field(field, container.rename_all))
            .collect::<Result<Vec<_>>>()?,
        Fields::Unit => {
            return Err(Error::new_spanned(
                &input,
                "JsonObject does not support unit structs; use an empty named struct",
            ));
        }
        Fields::Unnamed(fields) => {
            return Err(Error::new_spanned(
                fields,
                "JsonObject does not support tuple structs",
            ));
        }
    };
    if fields.len() > 64 {
        return Err(Error::new_spanned(
            &input,
            "JsonObject supports at most 64 fields so duplicates can use a bit mask",
        ));
    }
    check_key_collisions(&fields)?;

    let lifetime = single_lifetime(&input.generics)?;
    let ident = &input.ident;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();
    let extra_lifetime = lifetime.is_none();
    let de_lifetime = lifetime.unwrap_or_else(|| Lifetime::new("'de", Span::call_site()));
    let extra_lifetime = extra_lifetime.then(|| quote!(<#de_lifetime>));

    let krate = &container.krate;
    let decode = decode_object_fn(krate, &fields, container.deny_unknown, &de_lifetime);
    let recognize_str = recognize_fn(krate, &fields, true, &de_lifetime, container.deny_unknown);
    let recognize_slice = recognize_fn(krate, &fields, false, &de_lifetime, container.deny_unknown);
    let encode = encode_fn(krate, &fields, container.omit_none);

    Ok(quote! {
        impl #extra_lifetime #impl_generics #krate::JsonObject<#de_lifetime>
            for #ident #ty_generics
            #where_clause
        {
            #decode
            #recognize_str
            #recognize_slice
            #encode
        }
    })
}

fn single_lifetime(generics: &Generics) -> Result<Option<Lifetime>> {
    let mut lifetimes = generics.params.iter().filter_map(|param| match param {
        GenericParam::Lifetime(lifetime) => Some(lifetime.lifetime.clone()),
        _ => None,
    });
    let first = lifetimes.next();
    if lifetimes.next().is_some() {
        return Err(Error::new(
            Span::call_site(),
            "JsonObject supports at most one lifetime",
        ));
    }
    for param in &generics.params {
        if matches!(param, GenericParam::Type(_) | GenericParam::Const(_)) {
            return Err(Error::new_spanned(
                param,
                "JsonObject does not support type or const generics",
            ));
        }
    }
    Ok(first)
}

fn check_key_collisions(fields: &[ParsedField]) -> Result<()> {
    let mut seen = HashSet::new();
    for field in fields {
        let mut names = vec![&field.key];
        names.extend(field.aliases.iter());
        for name in names {
            if !seen.insert(name) {
                return Err(Error::new_spanned(
                    &field.ident,
                    format!("duplicate JSON object key `{name}`"),
                ));
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum RenameAll {
    CamelCase,
    SnakeCase,
    PascalCase,
    ScreamingSnake,
    Lowercase,
    Uppercase,
    KebabCase,
}

impl RenameAll {
    fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "camelCase" => Self::CamelCase,
            "snake_case" => Self::SnakeCase,
            "PascalCase" => Self::PascalCase,
            "SCREAMING_SNAKE_CASE" => Self::ScreamingSnake,
            "lowercase" => Self::Lowercase,
            "UPPERCASE" => Self::Uppercase,
            "kebab-case" => Self::KebabCase,
            _ => return None,
        })
    }

    fn apply(self, ident: &str) -> String {
        match self {
            Self::SnakeCase => ident.to_string(),
            Self::Lowercase => ident.to_ascii_lowercase(),
            Self::Uppercase | Self::ScreamingSnake => ident.to_ascii_uppercase(),
            Self::KebabCase => ident.replace('_', "-"),
            Self::CamelCase => to_camel(ident, false),
            Self::PascalCase => to_camel(ident, true),
        }
    }
}

fn to_camel(ident: &str, pascal: bool) -> String {
    let mut out = String::new();
    let mut upper = pascal;
    for ch in ident.chars() {
        if ch == '_' {
            upper = true;
        } else if upper {
            out.extend(ch.to_uppercase());
            upper = false;
        } else {
            out.push(ch);
        }
    }
    out
}

/// JSON-encodes a string including the surrounding quotes.
fn json_encode_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", ch as u32);
            }
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

struct ContainerAttrs {
    deny_unknown: bool,
    rename_all: Option<RenameAll>,
    /// Leave an `Option` field that is `None` out of the encoded object
    /// instead of writing `null` (`#[blazingly(omit_none)]`).
    omit_none: bool,
    /// The path the generated code uses for this crate: `blazingly_json`
    /// unless `#[blazingly(crate = "path")]` renames it.
    krate: TokenStream2,
}

impl Default for ContainerAttrs {
    fn default() -> Self {
        Self {
            deny_unknown: false,
            rename_all: None,
            omit_none: false,
            krate: quote!(blazingly_json),
        }
    }
}

#[derive(Default)]
struct FieldAttrs {
    rename: Option<String>,
    aliases: Vec<String>,
    default: bool,
    default_path: Option<syn::Path>,
    skip: bool,
    skip_de: bool,
    skip_ser: bool,
    skip_ser_if: Option<syn::Path>,
    nested: bool,
    serde: bool,
}

struct ParsedField {
    ident: Ident,
    ty: Type,
    key: String,
    key_json: String,
    aliases: Vec<String>,
    optional: bool,
    default: TokenStream2,
    skip_de: bool,
    skip_ser: bool,
    skip_ser_if: Option<syn::Path>,
    kind: FieldKind,
}

#[derive(Clone, Copy)]
enum FieldKind {
    Bool,
    U64,
    I64,
    Str,
    String,
    CowStr,
    RawJson,
    Object,
    Deserialize,
    /// A field typed `Decimal` (or by a path ending in it that does not go
    /// through `blazingly_json`): the crate's `Decimal` or a user's own
    /// `JsonObject` type, told apart by the type checker through
    /// `__private::DecimalOrObject`.
    BareDecimal,
    /// A field typed `Complex<..>` by a path that does not go through
    /// `blazingly_json`: the crate's `Complex`, `num_complex::Complex` (with
    /// the `num-complex` feature) or a user's own `JsonObject` type, told
    /// apart through the hidden `complex::ComplexOrObject`.
    BareComplex,
}

fn parse_container_attrs(attrs: &[Attribute]) -> Result<ContainerAttrs> {
    let mut out = ContainerAttrs::default();
    for attr in attrs {
        if attr.path().is_ident("serde") {
            attr.parse_nested_meta(|meta| parse_container_meta(&mut out, &meta, CONTAINER_SERDE))?;
        } else if attr.path().is_ident("blazingly") {
            attr.parse_nested_meta(|meta| {
                parse_container_meta(&mut out, &meta, CONTAINER_BLAZINGLY)
            })?;
        }
    }
    Ok(out)
}

fn parse_container_meta(
    out: &mut ContainerAttrs,
    meta: &ParseNestedMeta<'_>,
    allowed: &[&str],
) -> Result<()> {
    let name = ident_name(&meta.path)?;
    if !allowed.contains(&name.as_str()) {
        return Err(meta.error(format!(
            "blazingly-json does not support #[{}({name})]; supported: {}",
            "serde/blazingly",
            allowed.join(", ")
        )));
    }
    if name == "deny_unknown_fields" {
        out.deny_unknown = true;
        return Ok(());
    }
    if name == "omit_none" {
        out.omit_none = true;
        return Ok(());
    }
    if name == "crate" {
        let path = meta.value()?.parse::<LitStr>()?.parse::<syn::Path>()?;
        out.krate = quote!(#path);
        return Ok(());
    }
    if name == "rename_all" {
        let value = meta.value()?.parse::<LitStr>()?.value();
        out.rename_all = Some(RenameAll::parse(&value).ok_or_else(|| {
            meta.error(format!(
                "unsupported rename_all `{value}`; supported: camelCase, snake_case, PascalCase, SCREAMING_SNAKE_CASE, lowercase, UPPERCASE, kebab-case"
            ))
        })?);
        return Ok(());
    }
    Ok(())
}

fn parsed_field(field: &syn::Field, rename_all: Option<RenameAll>) -> Result<ParsedField> {
    let ident = field
        .ident
        .clone()
        .ok_or_else(|| Error::new_spanned(field, "expected a named field"))?;
    let attrs = parse_field_attrs(&field.attrs)?;
    if attrs.nested && attrs.serde {
        return Err(Error::new_spanned(
            field,
            "#[blazingly(nested)] and #[blazingly(serde)] cannot be combined",
        ));
    }
    let ident_name = ident.unraw().to_string();
    let key = attrs.rename.clone().unwrap_or_else(|| match rename_all {
        Some(rule) => rule.apply(&ident_name),
        None => ident_name,
    });
    let (optional, inner) = unwrap_option(&field.ty);
    let kind = classify(inner, attrs.nested, attrs.serde)?;
    let skip_de = attrs.skip || attrs.skip_de;
    let default = if let Some(path) = attrs.default_path {
        quote!(#path())
    } else if attrs.default || optional || skip_de {
        quote!(::core::default::Default::default())
    } else {
        quote!()
    };
    Ok(ParsedField {
        ident,
        ty: field.ty.clone(),
        key_json: json_encode_string(&key),
        key,
        aliases: attrs.aliases,
        optional,
        default,
        skip_de,
        skip_ser: attrs.skip || attrs.skip_ser,
        skip_ser_if: attrs.skip_ser_if,
        kind,
    })
}

fn parse_field_attrs(attrs: &[Attribute]) -> Result<FieldAttrs> {
    let mut out = FieldAttrs::default();
    for attr in attrs {
        if attr.path().is_ident("serde") {
            attr.parse_nested_meta(|meta| parse_field_meta(&mut out, &meta, FIELD_SERDE))?;
        } else if attr.path().is_ident("blazingly") {
            attr.parse_nested_meta(|meta| parse_field_meta(&mut out, &meta, FIELD_BLAZINGLY))?;
        }
    }
    Ok(out)
}

fn parse_field_meta(
    out: &mut FieldAttrs,
    meta: &ParseNestedMeta<'_>,
    allowed: &[&str],
) -> Result<()> {
    let name = ident_name(&meta.path)?;
    if !allowed.contains(&name.as_str()) {
        return Err(meta.error(format!(
            "blazingly-json does not support #[serde/blazingly({name})]; supported field attributes: {}",
            allowed.join(", ")
        )));
    }
    match name.as_str() {
        "rename" => out.rename = Some(meta.value()?.parse::<LitStr>()?.value()),
        "alias" => out.aliases.push(meta.value()?.parse::<LitStr>()?.value()),
        "default" => {
            if meta.input.peek(syn::Token![=]) {
                let lit = meta.value()?.parse::<LitStr>()?;
                out.default_path = Some(syn::parse_str(&lit.value())?);
            }
            out.default = true;
        }
        "borrow" => {
            if meta.input.peek(syn::Token![=]) {
                let _ = meta.value()?.parse::<LitStr>()?;
            }
        }
        "skip" => out.skip = true,
        "skip_deserializing" => out.skip_de = true,
        "skip_serializing" => out.skip_ser = true,
        "skip_serializing_if" => {
            let lit = meta.value()?.parse::<LitStr>()?;
            out.skip_ser_if = Some(lit.parse::<syn::Path>()?);
        }
        "nested" => out.nested = true,
        "serde" => out.serde = true,
        _ => {}
    }
    Ok(())
}

fn ident_name(path: &syn::Path) -> Result<String> {
    path.get_ident()
        .map(ToString::to_string)
        .ok_or_else(|| Error::new_spanned(path, "unsupported attribute path"))
}

fn peel(ty: &Type) -> &Type {
    match ty {
        Type::Group(group) => peel(&group.elem),
        Type::Paren(paren) => peel(&paren.elem),
        other => other,
    }
}

fn unwrap_option(ty: &Type) -> (bool, &Type) {
    let ty = peel(ty);
    if let Type::Path(path) = ty {
        if let Some(seg) = path.path.segments.last() {
            if seg.ident == "Option" {
                if let syn::PathArguments::AngleBracketed(args) = &seg.arguments {
                    if let Some(syn::GenericArgument::Type(inner)) = args.args.first() {
                        return (true, peel(inner));
                    }
                }
            }
        }
    }
    (false, ty)
}

fn last_ident(ty: &Type) -> Option<&Ident> {
    match peel(ty) {
        Type::Path(path) => path.path.segments.last().map(|seg| &seg.ident),
        _ => None,
    }
}

fn classify(ty: &Type, nested: bool, serde: bool) -> Result<FieldKind> {
    if nested {
        return Ok(FieldKind::Object);
    }
    if serde {
        return Ok(FieldKind::Deserialize);
    }
    let ty = peel(ty);
    if let Type::Reference(reference) = ty {
        return match last_ident(&reference.elem)
            .map(ToString::to_string)
            .as_deref()
        {
            Some("str") => Ok(FieldKind::Str),
            Some("RawValue") => Ok(FieldKind::Deserialize),
            _ => Err(Error::new_spanned(
                ty,
                "JsonObject only borrows `&str`; use `String`, `Cow<str>`, or #[blazingly(serde)]",
            )),
        };
    }
    let Type::Path(path) = ty else {
        return Err(Error::new_spanned(
            ty,
            "JsonObject does not support this field type; use #[blazingly(serde)] or #[blazingly(nested)]",
        ));
    };
    let Some(seg) = path.path.segments.last() else {
        return Err(Error::new_spanned(ty, "expected a named field type"));
    };
    Ok(match seg.ident.to_string().as_str() {
        "bool" => FieldKind::Bool,
        "u64" => FieldKind::U64,
        "i64" => FieldKind::I64,
        "String" => FieldKind::String,
        "Cow" => FieldKind::CowStr,
        "RawJson" => FieldKind::RawJson,
        "u8" | "u16" | "u32" | "u128" | "i8" | "i16" | "i32" | "i128" | "f32" | "f64" | "usize"
        | "isize" | "Value" | "Number" | "RawValue" | "Vec" | "Map" | "BTreeMap" | "HashMap" => {
            FieldKind::Deserialize
        }
        // A path through `blazingly_json` is the crate's `Decimal`. Any other
        // path or name (`Decimal`, `money::Decimal`, `types::Decimal`,
        // `crate::Decimal`, `Decimal<'a>`) is either that type, reached through
        // a `use` or a re-export, or the user's own `JsonObject` type, and the
        // derive sees only the text: the type checker decides.
        "Decimal" => {
            if path_through_crate(&path.path) {
                FieldKind::Deserialize
            } else {
                FieldKind::BareDecimal
            }
        }
        // The same for `Complex` and its aliases: the crate's type,
        // `num_complex::Complex` (and its `Complex32`/`Complex64`), or the
        // user's own `JsonObject` type of that name.
        "Complex" | "Complex32" | "Complex64" => {
            if path_through_crate(&path.path) {
                FieldKind::Deserialize
            } else {
                FieldKind::BareComplex
            }
        }
        _ => FieldKind::Object,
    })
}

/// Whether the written path names `blazingly_json` itself, so the type is
/// certainly this crate's `Decimal`.
fn path_through_crate(path: &syn::Path) -> bool {
    path.segments
        .iter()
        .any(|seg| seg.ident == "blazingly_json")
}

fn exact_capable(field: &ParsedField) -> bool {
    matches!(
        field.kind,
        FieldKind::Bool
            | FieldKind::U64
            | FieldKind::I64
            | FieldKind::Str
            | FieldKind::String
            | FieldKind::CowStr
            | FieldKind::Object
            | FieldKind::BareDecimal
            | FieldKind::BareComplex
    )
}

fn decode_object_fn(
    krate: &TokenStream2,
    fields: &[ParsedField],
    deny_unknown: bool,
    de_lifetime: &Lifetime,
) -> TokenStream2 {
    let mut bindings = Vec::new();
    let mut arms = Vec::new();
    let mut construct = Vec::new();
    for (index, field) in fields.iter().enumerate() {
        let ident = &field.ident;
        let var = format_ident!("field_{index}");
        let key = &field.key;
        let mut names = vec![field.key.clone()];
        names.extend(field.aliases.iter().cloned());
        let names = names.iter().map(|name| quote!(#name));
        if field.skip_de {
            let default = &field.default;
            construct.push(quote! { #ident: #default });
            continue;
        }
        bindings.push(quote! { let mut #var = None; });
        let read = read_value(krate, field);
        let bit = 1_u64 << index;
        arms.push(quote! {
            #(#names)|* => {
                const BIT: u64 = #bit;
                if seen & BIT != 0 {
                    return Err(#krate::duplicate_field(#key));
                }
                seen |= BIT;
                #var = Some(#read);
            }
        });
        if field.optional || !field.default.is_empty() {
            let default = &field.default;
            construct.push(quote! { #ident: #var.unwrap_or_else(|| #default) });
        } else {
            construct.push(quote! {
                #ident: #var.ok_or_else(|| #krate::missing_field(#key))?
            });
        }
    }

    let unknown = if deny_unknown {
        quote! { other => return Err(#krate::unknown_field(other)), }
    } else {
        quote! { _ => field.skip()?, }
    };

    quote! {
        fn decode_object(
            object: &mut #krate::Object<'_, #de_lifetime>,
        ) -> #krate::Result<Self> {
            let mut seen = 0_u64;
            #(#bindings)*
            while let Some(field) = object.next_field()? {
                match field.name() {
                    #(#arms)*
                    #unknown
                }
            }
            Ok(Self { #(#construct),* })
        }
    }
}

fn read_required(krate: &TokenStream2, field: &ParsedField) -> TokenStream2 {
    match field.kind {
        FieldKind::Bool => quote!(field.boolean()),
        FieldKind::U64 => quote!(field.unsigned()),
        FieldKind::I64 => quote!(field.signed()),
        FieldKind::Str => quote! {
            match field.string()? {
                #krate::__private::Cow::Borrowed(value) => ::core::result::Result::Ok(value),
                #krate::__private::Cow::Owned(_) => {
                    ::core::result::Result::Err(#krate::expected_borrowed_string())
                }
            }
        },
        FieldKind::String => quote!(field
            .string()
            .map(#krate::__private::Cow::into_owned)),
        FieldKind::CowStr => quote!(field.string()),
        FieldKind::RawJson => quote!(field.raw()),
        FieldKind::Object => {
            let ty = inner_type(field);
            quote!(field.object(<#ty as #krate::JsonObject>::decode_object))
        }
        FieldKind::Deserialize => {
            let ty = inner_type(field);
            quote!(field.deserialize::<#ty>())
        }
        FieldKind::BareDecimal => {
            let ty = inner_type(field);
            quote!(<#ty as #krate::__private::DecimalOrObject>::read_field(field))
        }
        FieldKind::BareComplex => {
            let ty = inner_type(field);
            quote!(<#ty as #krate::complex::ComplexOrObject>::read_field(field))
        }
    }
}

fn read_value(krate: &TokenStream2, field: &ParsedField) -> TokenStream2 {
    let inner = read_required(krate, field);
    if field.optional {
        quote!(field.optional(|field| #inner)?)
    } else {
        quote!(#inner?)
    }
}

fn inner_type(field: &ParsedField) -> TokenStream2 {
    let (_, inner) = unwrap_option(&field.ty);
    quote!(#inner)
}

fn recognize_extract(
    krate: &TokenStream2,
    field: &ParsedField,
    string_scanner: bool,
) -> TokenStream2 {
    match field.kind {
        FieldKind::Bool => quote!(scanner.boolean()?),
        FieldKind::U64 => quote!(scanner.unsigned()?),
        FieldKind::I64 => quote!(scanner.signed()?),
        FieldKind::Str => quote!(scanner.plain_string()?),
        FieldKind::String => quote!(#krate::__private::ToOwned::to_owned(
            scanner.plain_string()?
        )),
        FieldKind::CowStr => quote!(#krate::__private::Cow::Borrowed(
            scanner.plain_string()?
        )),
        FieldKind::Object => {
            let ty = inner_type(field);
            if string_scanner {
                quote!(<#ty as #krate::JsonObject>::recognize_value_str(scanner)?)
            } else {
                quote!(<#ty as #krate::JsonObject>::recognize_value_slice(scanner)?)
            }
        }
        FieldKind::BareDecimal => {
            let ty = inner_type(field);
            if string_scanner {
                quote!(<#ty as #krate::__private::DecimalOrObject>::scan_str(scanner)?)
            } else {
                quote!(<#ty as #krate::__private::DecimalOrObject>::scan_slice(scanner)?)
            }
        }
        FieldKind::BareComplex => {
            let ty = inner_type(field);
            if string_scanner {
                quote!(<#ty as #krate::complex::ComplexOrObject>::scan_str(scanner)?)
            } else {
                quote!(<#ty as #krate::complex::ComplexOrObject>::scan_slice(scanner)?)
            }
        }
        FieldKind::RawJson | FieldKind::Deserialize => quote!({
            return None;
        }),
    }
}

fn recognize_fn(
    krate: &TokenStream2,
    fields: &[ParsedField],
    string_scanner: bool,
    de_lifetime: &Lifetime,
    deny_unknown: bool,
) -> TokenStream2 {
    let method = if string_scanner {
        format_ident!("recognize_value_str")
    } else {
        format_ident!("recognize_value_slice")
    };
    let scanner_ty = if string_scanner {
        quote!(#krate::CanonicalScanner<#de_lifetime>)
    } else {
        quote!(#krate::CanonicalBytesScanner<#de_lifetime>)
    };

    let required_ok = fields
        .iter()
        .filter(|field| !field.skip_de && !field.optional)
        .all(exact_capable);
    if !required_ok {
        return quote! {
            #[allow(clippy::inline_always)]
            #[inline(always)]
            fn #method(_scanner: &mut #scanner_ty) -> Option<Self> {
                None
            }
        };
    }

    let compact = recognize_try(krate, fields, string_scanner, deny_unknown, false);
    let spaced = recognize_try(krate, fields, string_scanner, deny_unknown, true);

    quote! {
        #[allow(clippy::inline_always)]
        #[inline(always)]
        fn #method(scanner: &mut #scanner_ty) -> Option<Self> {
            if scanner.is_spaced() {
                #spaced
            } else {
                #compact
            }
        }
    }
}

fn recognize_try(
    krate: &TokenStream2,
    fields: &[ParsedField],
    string_scanner: bool,
    deny_unknown: bool,
    spaced: bool,
) -> TokenStream2 {
    let mut construct = Vec::new();
    let mut body = TokenStream2::new();
    let mut rec_index = 0usize;
    let skip_ws = if spaced {
        quote!(scanner.skip_ws();)
    } else {
        TokenStream2::new()
    };
    let mut key_payloads = BTreeSet::new();
    for field in fields {
        key_payloads.insert(field.key_json.len().saturating_sub(2));
        for alias in &field.aliases {
            key_payloads.insert(json_encode_string(alias).len().saturating_sub(2));
        }
    }
    let key_limits = key_payloads
        .iter()
        .map(|len| quote!(scanner.check_string(#len)?;));
    // A required bare `Decimal` that is the crate's type (not exact-layout)
    // ends the recognizer before it scans anything: the compiler folds the
    // constant, so only the user's own object types keep the fast path.
    let exact_guards = fields
        .iter()
        .filter(|field| {
            !field.skip_de
                && !field.optional
                && matches!(field.kind, FieldKind::BareDecimal | FieldKind::BareComplex)
        })
        .map(|field| {
            let ty = inner_type(field);
            let bridge = if matches!(field.kind, FieldKind::BareComplex) {
                quote!(complex::ComplexOrObject)
            } else {
                quote!(__private::DecimalOrObject)
            };
            quote! {
                if !<#ty as #krate::#bridge>::EXACT {
                    return None;
                }
            }
        });

    for field in fields {
        let ident = &field.ident;
        if field.skip_de || (field.optional && !exact_capable(field)) {
            let default = &field.default;
            construct.push(quote! { #ident: #default });
            continue;
        }

        let var = format_ident!("rec_{rec_index}");
        rec_index += 1;
        let key_json = &field.key_json;
        let fused_key = format!("{key_json}:");
        let fused_comma_key = format!(",{key_json}:");
        let extract = recognize_extract(krate, field, string_scanner);

        if field.optional {
            let default = &field.default;
            if spaced {
                body.extend(quote! {
                    let saved = scanner.remaining();
                    scanner.skip_ws();
                    let matched = if first {
                        scanner.literal(#key_json).is_some()
                    } else if scanner.literal(",").is_some() {
                        scanner.skip_ws();
                        scanner.literal(#key_json).is_some()
                    } else {
                        false
                    };
                    let #var = if matched {
                        scanner.skip_ws();
                        scanner.literal(":")?;
                        members += 1;
                        scanner.check_members(members)?;
                        first = false;
                        scanner.skip_ws();
                        if scanner.literal("null").is_some() {
                            None
                        } else {
                            Some(#extract)
                        }
                    } else {
                        scanner.restore(saved);
                        #default
                    };
                });
            } else {
                body.extend(quote! {
                    let saved = scanner.remaining();
                    let matched = if first {
                        scanner.literal(#fused_key).is_some()
                    } else {
                        scanner.literal(#fused_comma_key).is_some()
                    };
                    let #var = if matched {
                        members += 1;
                        scanner.check_members(members)?;
                        first = false;
                        if scanner.literal("null").is_some() {
                            None
                        } else {
                            Some(#extract)
                        }
                    } else {
                        scanner.restore(saved);
                        #default
                    };
                });
            }
        } else if spaced {
            body.extend(quote! {
                scanner.skip_ws();
                if first {
                    scanner.literal(#key_json)?;
                } else {
                    scanner.literal(",")?;
                    scanner.skip_ws();
                    scanner.literal(#key_json)?;
                }
                scanner.skip_ws();
                scanner.literal(":")?;
                members += 1;
                scanner.check_members(members)?;
                first = false;
                scanner.skip_ws();
                let #var = #extract;
            });
        } else {
            body.extend(quote! {
                if first {
                    scanner.literal(#fused_key)?;
                } else {
                    scanner.literal(#fused_comma_key)?;
                }
                members += 1;
                scanner.check_members(members)?;
                first = false;
                let #var = #extract;
            });
        }
        construct.push(quote! { #ident: #var });
    }

    let mut known_names = Vec::new();
    for field in fields {
        known_names.push(field.key.clone());
        known_names.extend(field.aliases.iter().cloned());
    }
    let known_match = if known_names.is_empty() {
        quote!(false)
    } else {
        let names = known_names.iter().map(|name| quote!(#name));
        quote!(matches!(extra, #(#names)|*))
    };
    let close = if deny_unknown {
        quote! {
            #skip_ws
            scanner.literal("}")?;
        }
    } else {
        quote! {
            loop {
                #skip_ws
                if scanner.literal("}").is_some() {
                    break;
                }
                if !first {
                    scanner.literal(",")?;
                    #skip_ws
                    if scanner.peek_byte() == Some(b'}') {
                        return None;
                    }
                }
                let extra = scanner.plain_string()?;
                if #known_match {
                    return None;
                }
                #skip_ws
                scanner.literal(":")?;
                scanner.skip_value()?;
                members += 1;
                scanner.check_members(members)?;
                first = false;
            }
        }
    };

    quote! {
        #(#exact_guards)*
        #(#key_limits)*
        #skip_ws
        scanner.literal("{")?;
        scanner.enter()?;
        let mut first = true;
        let mut members = 0usize;
        #body
        #close
        scanner.leave();
        Some(Self { #(#construct),* })
    }
}

fn encode_fn(krate: &TokenStream2, fields: &[ParsedField], omit_none: bool) -> TokenStream2 {
    let mut stmts = Vec::new();
    for field in fields.iter().filter(|field| !field.skip_ser) {
        let ident = &field.ident;
        let key_json = &field.key_json;
        let write_value = match (field.optional, field.kind) {
            (false, FieldKind::RawJson) => quote! {
                writer.extend_from_slice(self.#ident.get().as_bytes());
            },
            (true, FieldKind::RawJson) => quote! {
                writer.extend_from_slice(value.get().as_bytes());
            },
            (false, FieldKind::Object) => quote! {
                #krate::JsonObject::encode_to(&self.#ident, writer)?;
            },
            (true, FieldKind::Object) => quote! {
                #krate::JsonObject::encode_to(value, writer)?;
            },
            (false, FieldKind::BareDecimal) => {
                let ty = inner_type(field);
                quote! {
                    <#ty as #krate::__private::DecimalOrObject>::write_value(&self.#ident, writer)?;
                }
            }
            (true, FieldKind::BareDecimal) => {
                let ty = inner_type(field);
                quote! {
                    <#ty as #krate::__private::DecimalOrObject>::write_value(value, writer)?;
                }
            }
            (false, FieldKind::BareComplex) => {
                let ty = inner_type(field);
                quote! {
                    <#ty as #krate::complex::ComplexOrObject>::write_value(&self.#ident, writer)?;
                }
            }
            (true, FieldKind::BareComplex) => {
                let ty = inner_type(field);
                quote! {
                    <#ty as #krate::complex::ComplexOrObject>::write_value(value, writer)?;
                }
            }
            (false, _) => quote! {
                #krate::to_writer(&mut *writer, &self.#ident)?;
            },
            (true, _) => quote! {
                #krate::to_writer(&mut *writer, value)?;
            },
        };
        let header = quote! {
            if !first {
                writer.push(b',');
            }
            first = false;
            writer.extend_from_slice(#key_json.as_bytes());
            writer.push(b':');
        };
        // serde writes a `None` as `null`; `omit_none` leaves it out instead.
        let stmt = if field.optional && omit_none {
            quote! {
                if let Some(ref value) = self.#ident {
                    #header
                    #write_value
                }
            }
        } else if field.optional {
            quote! {
                if let Some(ref value) = self.#ident {
                    #header
                    #write_value
                } else {
                    #header
                    writer.extend_from_slice(b"null");
                }
            }
        } else {
            quote! {
                #header
                #write_value
            }
        };
        // `skip_serializing_if` is called with a reference to the field, like
        // serde does, and the member (key and comma included) is left out when
        // it returns true.
        stmts.push(match &field.skip_ser_if {
            Some(path) => quote! {
                if !#path(&self.#ident) {
                    #stmt
                }
            },
            None => stmt,
        });
    }

    quote! {
        fn encode_to(&self, writer: &mut #krate::__private::Vec<u8>) -> #krate::Result<()> {
            writer.push(b'{');
            let mut first = true;
            #(#stmts)*
            writer.push(b'}');
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::expand;

    fn run(source: &str) -> Result<String, String> {
        let input: syn::DeriveInput = syn::parse_str(source).unwrap();
        expand(input)
            .map(|tokens| tokens.to_string())
            .map_err(|error| error.to_string())
    }

    #[test]
    fn the_default_crate_path_is_blazingly_json() {
        let out = run("struct A { id: u64, n: Option<String>, #[blazingly(nested)] o: Option<B> }")
            .unwrap();
        assert!(
            out.contains("blazingly_json :: JsonObject < 'de > for A"),
            "{out}"
        );
        assert!(out.contains("blazingly_json :: to_writer"), "{out}");
        assert!(!out.contains(":: blazingly_json"), "{out}");
    }

    #[test]
    fn a_renamed_crate_path_replaces_every_use_of_the_default() {
        let out = run(
            r#"#[blazingly(crate = "bj")] struct A<'a> { id: u64, s: &'a str, c: Cow<'a, str>,
               r: RawJson<'a>, v: Vec<u8>, n: Option<String>, d: Decimal, #[blazingly(nested)] o: B }"#,
        )
        .unwrap();
        assert!(out.contains("bj :: JsonObject < 'a > for A"), "{out}");
        assert!(!out.contains("blazingly_json"), "{out}");
        let out = run(r#"#[blazingly(crate = "::my::bj")] struct A { id: u64 }"#).unwrap();
        assert!(out.contains(":: my :: bj :: JsonObject"), "{out}");
        assert!(!out.contains("blazingly_json"), "{out}");
    }

    #[test]
    fn skip_serializing_if_calls_the_path_with_a_reference() {
        for attr in ["serde", "blazingly"] {
            let out = run(&format!(
                r#"struct A {{ #[{attr}(skip_serializing_if = "Option::is_none")] id: Option<u64> }}"#
            ))
            .unwrap();
            assert!(out.contains("Option :: is_none (& self . id)"), "{out}");
        }
    }

    #[test]
    fn omit_none_leaves_a_none_out() {
        let with = run(r#"#[blazingly(omit_none)] struct A { id: Option<u64> }"#).unwrap();
        let without = run(r#"struct A { id: Option<u64> }"#).unwrap();
        assert!(without.contains(r#"b"null""#), "{without}");
        assert!(!with.contains(r#"b"null""#), "{with}");
    }

    #[test]
    fn misuse_is_a_compile_error() {
        for source in [
            // `crate` and `omit_none` are container attributes of `blazingly` only.
            r#"#[serde(crate = "bj")] struct A { id: u64 }"#,
            r#"#[serde(omit_none)] struct A { id: u64 }"#,
            r#"struct A { #[blazingly(omit_none)] id: Option<u64> }"#,
            r#"struct A { #[blazingly(crate = "bj")] id: u64 }"#,
            // The value must be a string holding a path.
            r#"#[blazingly(crate = 5)] struct A { id: u64 }"#,
            r#"#[blazingly(crate)] struct A { id: u64 }"#,
            r#"#[blazingly(crate = "not a path")] struct A { id: u64 }"#,
            r#"struct A { #[serde(skip_serializing_if = 5)] id: u64 }"#,
            r#"struct A { #[serde(skip_serializing_if)] id: u64 }"#,
            r#"struct A { #[serde(skip_serializing_if = "a b")] id: u64 }"#,
            // Still unsupported.
            r#"struct A { #[serde(serialize_with = "f")] id: u64 }"#,
        ] {
            assert!(run(source).is_err(), "{source}");
        }
    }
}
