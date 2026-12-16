//! `#[derive(Schema)]`: the JSON Schema of what serde deserializes into the type.
//!
//! Followed serde attributes: `rename_all` and `deny_unknown_fields` on the type; `rename`,
//! `default` and `skip` / `skip_deserializing` on fields and variants. Any other serde attribute
//! that changes the shape (`flatten`, `tag`, `untagged`, `with`, …) is a compile error rather than
//! a schema that lies.

use proc_macro2::TokenStream;
use quote::{quote, quote_spanned};
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::{
    Attribute, Data, DataEnum, DeriveInput, Expr, ExprLit, Fields, FieldsNamed, Lit, Meta, Token,
};

use crate::attrs::{docs, optional_text};
use crate::case;

pub(crate) fn expand(item: TokenStream) -> TokenStream {
    expand_type(item).unwrap_or_else(syn::Error::into_compile_error)
}

/// What one `#[serde(..)]` list says that matters to the schema.
#[derive(Default)]
struct Serde {
    rename: Option<String>,
    rename_all: Option<String>,
    default: bool,
    skip: bool,
    closed: bool,
}

/// Keys that change the shape of what deserializes, which this derive does not follow.
const UNSUPPORTED: &[&str] = &[
    "flatten",
    "tag",
    "content",
    "untagged",
    "with",
    "deserialize_with",
    "from",
    "try_from",
    "transparent",
    "alias",
    "other",
];

fn serde(attrs: &[Attribute]) -> syn::Result<Serde> {
    let mut out = Serde::default();
    for attr in attrs.iter().filter(|a| a.path().is_ident("serde")) {
        let metas = attr.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)?;
        for meta in metas {
            let path = meta.path();
            let key = path
                .get_ident()
                .map(ToString::to_string)
                .unwrap_or_default();
            match (key.as_str(), &meta) {
                ("rename", Meta::NameValue(nv)) => out.rename = Some(string(&nv.value)?),
                ("rename_all", Meta::NameValue(nv)) => out.rename_all = Some(string(&nv.value)?),
                ("default", _) => out.default = true,
                ("skip" | "skip_deserializing", _) => out.skip = true,
                ("deny_unknown_fields", _) => out.closed = true,
                (key, _) if UNSUPPORTED.contains(&key) => {
                    return Err(syn::Error::new_spanned(
                        &meta,
                        format!(
                            "`#[serde({key})]` changes what deserializes in a way `#[derive(Schema)]` does not describe yet; implement `agent::Schema` by hand"
                        ),
                    ));
                }
                // `skip_serializing_if`, `bound`, … do not change what deserializes.
                _ => {}
            }
        }
    }
    Ok(out)
}

fn string(expr: &Expr) -> syn::Result<String> {
    match expr {
        Expr::Lit(ExprLit {
            lit: Lit::Str(text),
            ..
        }) => Ok(text.value()),
        other => Err(syn::Error::new_spanned(other, "expected a string literal")),
    }
}

fn renamed(
    ident: &syn::Ident,
    own: Option<String>,
    rule: Option<&String>,
    variant: bool,
) -> syn::Result<String> {
    if let Some(name) = own {
        return Ok(name);
    }
    let name = ident.to_string().trim_start_matches("r#").to_owned();
    match rule {
        None => Ok(name),
        Some(rule) => case::rename(&name, rule, variant).ok_or_else(|| {
            syn::Error::new_spanned(ident, format!("unknown `rename_all` rule `{rule}`"))
        }),
    }
}

fn expand_type(item: TokenStream) -> syn::Result<TokenStream> {
    let input: DeriveInput = syn::parse2(item)?;
    let container = serde(&input.attrs)?;
    let ident = &input.ident;
    let description = optional_text(docs(&input.attrs));
    let schema = match &input.data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(named) => object(named, &container, &description)?,
            Fields::Unnamed(unnamed) if unnamed.unnamed.len() == 1 => {
                let ty = &unnamed.unnamed[0].ty;
                quote_spanned!(ty.span()=> <#ty as p::Schema>::schema())
            }
            _ => {
                return Err(syn::Error::new_spanned(
                    ident,
                    "`#[derive(Schema)]` supports structs with named fields and newtype structs",
                ));
            }
        },
        Data::Enum(data) => one_of(data, &container, &description)?,
        Data::Union(_) => {
            return Err(syn::Error::new_spanned(
                ident,
                "`#[derive(Schema)]` does not support unions",
            ));
        }
    };
    let mut generics = input.generics.clone();
    for param in generics.type_params_mut() {
        param
            .bounds
            .push(syn::parse_quote!(::agent::__private::Schema));
    }
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();
    Ok(quote! {
        const _: () = {
            use ::agent::__private as p;
            impl #impl_generics p::Schema for #ident #ty_generics #where_clause {
                fn schema() -> p::JsonSchema {
                    #schema
                }
            }
        };
    })
}

/// A struct of named fields: an object whose properties are what deserializes.
fn object(
    fields: &FieldsNamed,
    container: &Serde,
    description: &TokenStream,
) -> syn::Result<TokenStream> {
    let mut out = Vec::new();
    for field in &fields.named {
        let attrs = serde(&field.attrs)?;
        let Some(field_ident) = &field.ident else {
            continue;
        };
        if attrs.skip {
            continue;
        }
        let name = renamed(
            field_ident,
            attrs.rename,
            container.rename_all.as_ref(),
            false,
        )?;
        let ty = &field.ty;
        let field_description = optional_text(docs(&field.attrs));
        let required = if attrs.default || container.default {
            quote!(false)
        } else {
            quote_spanned!(ty.span()=> !<#ty as p::Schema>::optional())
        };
        let schema = quote_spanned!(ty.span()=> <#ty as p::Schema>::schema());
        out.push(quote! {
            p::Field {
                name: #name,
                schema: #schema,
                description: #field_description,
                required: #required,
            }
        });
    }
    let closed = container.closed;
    Ok(quote!(p::object(::std::vec![#(#out),*], #description, #closed)))
}

/// An enum of unit variants: a string from a fixed set.
fn one_of(
    data: &DataEnum,
    container: &Serde,
    description: &TokenStream,
) -> syn::Result<TokenStream> {
    let mut values = Vec::new();
    for variant in &data.variants {
        if !matches!(variant.fields, Fields::Unit) {
            return Err(syn::Error::new_spanned(
                variant,
                "`#[derive(Schema)]` supports enums of unit variants (a string from a fixed set); implement `agent::Schema` by hand for others",
            ));
        }
        let attrs = serde(&variant.attrs)?;
        if attrs.skip {
            continue;
        }
        values.push(renamed(
            &variant.ident,
            attrs.rename,
            container.rename_all.as_ref(),
            true,
        )?);
    }
    Ok(quote!(p::one_of(&[#(#values),*], #description)))
}
