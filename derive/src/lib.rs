//! `#[derive(JsonObject)]` for `blazingly-json`.
//!
//! Supported container attributes: `deny_unknown_fields`, `rename_all`.
//! Supported field attributes: `rename`, `alias`, `default`, `borrow`, `skip`,
//! `skip_deserializing`, `skip_serializing`.
//!
//! Any other `serde` or `blazingly` attribute is a compile error.

use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{format_ident, quote};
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

    let lifetime = single_lifetime(&input.generics)?;
    let ident = &input.ident;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();
    let extra_lifetime = lifetime.is_none();
    let de_lifetime = lifetime.unwrap_or_else(|| Lifetime::new("'de", Span::call_site()));
    let extra_lifetime = extra_lifetime.then(|| quote!(<#de_lifetime>));

    let decode = decode_object_fn(&fields, container.deny_unknown, &de_lifetime);
    let recognize_str = recognize_fn(&fields, true, &de_lifetime);
    let recognize_slice = recognize_fn(&fields, false, &de_lifetime);
    let encode = encode_fn(&fields);

    Ok(quote! {
        impl #extra_lifetime #impl_generics blazingly_json::JsonObject<#de_lifetime>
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

#[derive(Default)]
struct ContainerAttrs {
    deny_unknown: bool,
    rename_all: Option<RenameAll>,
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
}

struct ParsedField {
    ident: Ident,
    ty: Type,
    key: String,
    aliases: Vec<String>,
    optional: bool,
    default: TokenStream2,
    skip_de: bool,
    skip_ser: bool,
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
}

fn parse_container_attrs(attrs: &[Attribute]) -> Result<ContainerAttrs> {
    let mut out = ContainerAttrs::default();
    for attr in attrs {
        if attr.path().is_ident("serde") {
            attr.parse_nested_meta(|meta| parse_container_meta(&mut out, &meta, CONTAINER_SERDE))?;
        } else if attr.path().is_ident("blazingly") {
            attr.parse_nested_meta(|meta| {
                parse_container_meta(&mut out, &meta, &["deny_unknown_fields", "rename_all"])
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
    let key = attrs.rename.clone().unwrap_or_else(|| match rename_all {
        Some(rule) => rule.apply(&ident.to_string()),
        None => ident.to_string(),
    });
    let (optional, inner) = unwrap_option(&field.ty);
    let kind = classify(inner);
    let skip_de = attrs.skip || attrs.skip_de;
    let default = if skip_de {
        quote!(::core::default::Default::default())
    } else if let Some(path) = attrs.default_path {
        quote!(#path())
    } else if attrs.default || optional {
        quote!(::core::default::Default::default())
    } else {
        quote!()
    };
    Ok(ParsedField {
        ident,
        ty: field.ty.clone(),
        key,
        aliases: attrs.aliases,
        optional,
        default,
        skip_de,
        skip_ser: attrs.skip || attrs.skip_ser,
        kind,
    })
}

fn parse_field_attrs(attrs: &[Attribute]) -> Result<FieldAttrs> {
    let mut out = FieldAttrs::default();
    for attr in attrs {
        if attr.path().is_ident("serde") || attr.path().is_ident("blazingly") {
            attr.parse_nested_meta(|meta| parse_field_meta(&mut out, &meta))?;
        }
    }
    Ok(out)
}

fn parse_field_meta(out: &mut FieldAttrs, meta: &ParseNestedMeta<'_>) -> Result<()> {
    let name = ident_name(&meta.path)?;
    if !FIELD_SERDE.contains(&name.as_str()) {
        return Err(meta.error(format!(
            "blazingly-json does not support #[serde({name})]; supported field attributes: {}",
            FIELD_SERDE.join(", ")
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
        _ => {}
    }
    Ok(())
}

fn ident_name(path: &syn::Path) -> Result<String> {
    path.get_ident()
        .map(ToString::to_string)
        .ok_or_else(|| Error::new_spanned(path, "unsupported attribute path"))
}

fn unwrap_option(ty: &Type) -> (bool, &Type) {
    if let Type::Path(path) = ty {
        if let Some(seg) = path.path.segments.last() {
            if seg.ident == "Option" {
                if let syn::PathArguments::AngleBracketed(args) = &seg.arguments {
                    if let Some(syn::GenericArgument::Type(inner)) = args.args.first() {
                        return (true, inner);
                    }
                }
            }
        }
    }
    (false, ty)
}

fn classify(ty: &Type) -> FieldKind {
    if matches!(ty, Type::Reference(_)) {
        return FieldKind::Str;
    }
    let Type::Path(path) = ty else {
        return FieldKind::Deserialize;
    };
    let Some(seg) = path.path.segments.last() else {
        return FieldKind::Deserialize;
    };
    match seg.ident.to_string().as_str() {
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
        _ => FieldKind::Object,
    }
}

fn exact_capable(field: &ParsedField) -> bool {
    !field.skip_de
        && matches!(
            field.kind,
            FieldKind::Bool | FieldKind::U64 | FieldKind::I64 | FieldKind::Str | FieldKind::Object
        )
}

fn decode_object_fn(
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
        let read = read_value(field);
        let bit = 1_u64 << index;
        arms.push(quote! {
            #(#names)|* => {
                const BIT: u64 = #bit;
                if seen & BIT != 0 {
                    return Err(blazingly_json::duplicate_field(#key));
                }
                seen |= BIT;
                #var = Some(#read);
            }
        });
        if field.optional {
            construct.push(quote! { #ident: #var });
        } else if !field.default.is_empty() {
            let default = &field.default;
            construct.push(quote! { #ident: #var.unwrap_or_else(|| #default) });
        } else {
            construct.push(quote! {
                #ident: #var.ok_or_else(|| blazingly_json::missing_field(#key))?
            });
        }
    }

    let unknown = if deny_unknown {
        quote! { other => return Err(blazingly_json::unknown_field(other)), }
    } else {
        quote! { _ => field.skip()?, }
    };

    quote! {
        fn decode_object(
            object: &mut blazingly_json::Object<'_, #de_lifetime>,
        ) -> blazingly_json::Result<Self> {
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

fn read_value(field: &ParsedField) -> TokenStream2 {
    let inner = match field.kind {
        FieldKind::Bool => quote!(field.deserialize::<bool>()?),
        FieldKind::U64 => quote!(field.deserialize::<u64>()?),
        FieldKind::I64 => quote!(field.deserialize::<i64>()?),
        FieldKind::Str => quote! {{
            match field.string()? {
                ::std::borrow::Cow::Borrowed(value) => value,
                ::std::borrow::Cow::Owned(_) => {
                    return Err(blazingly_json::expected_borrowed_string());
                }
            }
        }},
        FieldKind::String => quote!(field.string()?.into_owned()),
        FieldKind::CowStr => quote!(field.string()?),
        FieldKind::RawJson => quote!(field.raw()?),
        FieldKind::Object => {
            let ty = inner_type(field);
            quote!(field.object(<#ty as blazingly_json::JsonObject>::decode_object)?)
        }
        FieldKind::Deserialize => {
            let ty = inner_type(field);
            quote!(field.deserialize::<#ty>()?)
        }
    };
    if field.optional {
        quote!(#inner)
    } else {
        inner
    }
}

fn inner_type(field: &ParsedField) -> TokenStream2 {
    let (_, inner) = unwrap_option(&field.ty);
    quote!(#inner)
}

fn recognize_fn(
    fields: &[ParsedField],
    string_scanner: bool,
    de_lifetime: &Lifetime,
) -> TokenStream2 {
    let method = if string_scanner {
        format_ident!("recognize_value_str")
    } else {
        format_ident!("recognize_value_slice")
    };
    let scanner_ty = if string_scanner {
        quote!(blazingly_json::CanonicalScanner<#de_lifetime>)
    } else {
        quote!(blazingly_json::CanonicalBytesScanner<#de_lifetime>)
    };
    let active: Vec<_> = fields
        .iter()
        .filter(|field| !field.skip_de && !field.optional)
        .collect();
    if active.is_empty() {
        let construct = fields.iter().map(|field| {
            let ident = &field.ident;
            let default = &field.default;
            quote!(#ident: #default)
        });
        return quote! {
            fn #method(scanner: &mut #scanner_ty) -> Option<Self> {
                scanner.literal("{}")?;
                Some(Self { #(#construct),* })
            }
        };
    }
    if !active.iter().all(|field| exact_capable(field)) {
        return quote! {
            fn #method(_scanner: &mut #scanner_ty) -> Option<Self> {
                None
            }
        };
    }

    let mut lits = Vec::new();
    let mut reads = Vec::new();
    let mut construct = Vec::new();
    for (index, field) in active.iter().enumerate() {
        let ident = &field.ident;
        let var = format_ident!("rec_{index}");
        let prefix = if index == 0 {
            format!("{{\"{}\":", field.key)
        } else {
            format!(",\"{}\":", field.key)
        };
        lits.push(prefix);
        reads.push((var.clone(), field.kind, field.optional));
        construct.push(quote! { #ident: #var });
    }
    for field in fields
        .iter()
        .filter(|field| field.skip_de || field.optional)
    {
        let ident = &field.ident;
        let default = &field.default;
        construct.push(quote! { #ident: #default });
    }

    let mut body = TokenStream2::new();
    for (index, ((var, kind, optional), lit)) in reads.iter().zip(lits.iter()).enumerate() {
        let _ = index;
        let extract = match kind {
            FieldKind::Bool => quote!(scanner.boolean()?),
            FieldKind::U64 => quote!(scanner.unsigned()?),
            FieldKind::I64 => quote!(scanner.signed()?),
            FieldKind::Str => quote!(scanner.plain_string()?),
            FieldKind::Object => {
                let field = &active[reads.iter().position(|(name, _, _)| name == var).unwrap()];
                let ty = inner_type(field);
                if string_scanner {
                    quote!(<#ty as blazingly_json::JsonObject>::recognize_value_str(scanner)?)
                } else {
                    quote!(<#ty as blazingly_json::JsonObject>::recognize_value_slice(scanner)?)
                }
            }
            _ => quote!(return None),
        };
        let assign = if *optional {
            quote!(let #var = Some(#extract);)
        } else {
            quote!(let #var = #extract;)
        };
        body.extend(quote! {
            scanner.literal(#lit)?;
            #assign
        });
    }

    quote! {
        fn #method(scanner: &mut #scanner_ty) -> Option<Self> {
            #body
            scanner.literal("}")?;
            Some(Self { #(#construct),* })
        }
    }
}

fn encode_fn(fields: &[ParsedField]) -> TokenStream2 {
    let mut stmts = Vec::new();
    for field in fields.iter().filter(|field| !field.skip_ser) {
        let ident = &field.ident;
        let key = &field.key;
        let write_value = match (field.optional, field.kind) {
            (false, FieldKind::RawJson) => quote! {
                writer.extend_from_slice(self.#ident.get().as_bytes());
            },
            (true, FieldKind::RawJson) => quote! {
                writer.extend_from_slice(value.get().as_bytes());
            },
            (false, FieldKind::Object) => quote! {
                blazingly_json::JsonObject::encode_to(&self.#ident, writer)?;
            },
            (true, FieldKind::Object) => quote! {
                blazingly_json::JsonObject::encode_to(value, writer)?;
            },
            (false, _) => quote! {
                blazingly_json::to_writer(&mut *writer, &self.#ident)?;
            },
            (true, _) => quote! {
                blazingly_json::to_writer(&mut *writer, value)?;
            },
        };
        let header = quote! {
            if !first {
                writer.push(b',');
            }
            first = false;
            blazingly_json::to_writer(&mut *writer, #key)?;
            writer.push(b':');
        };
        if field.optional {
            stmts.push(quote! {
                if let Some(ref value) = self.#ident {
                    #header
                    #write_value
                }
            });
        } else {
            stmts.push(quote! {
                #header
                #write_value
            });
        }
    }

    quote! {
        fn encode_to(&self, writer: &mut Vec<u8>) -> blazingly_json::Result<()> {
            writer.push(b'{');
            let mut first = true;
            #(#stmts)*
            writer.push(b'}');
            Ok(())
        }
    }
}
