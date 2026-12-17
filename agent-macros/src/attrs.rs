//! Reading attributes: doc comments, and the arguments of `#[tool]`: `name`, `description`,
//! `needs_approval`, `exclusive`, `replay`.

use proc_macro2::{Span, TokenStream};
use syn::parse::Parser;
use syn::punctuated::Punctuated;
use syn::{Attribute, Expr, ExprLit, Lit, Meta, Token};

/// The text of the `///` comments in `attrs`: one line per comment, the single leading space each
/// comment has removed, blank lines at the ends dropped. `None` when there is none.
pub(crate) fn docs(attrs: &[Attribute]) -> Option<String> {
    let lines: Vec<String> = attrs
        .iter()
        .filter(|attr| attr.path().is_ident("doc"))
        .filter_map(|attr| match &attr.meta {
            Meta::NameValue(nv) => match &nv.value {
                Expr::Lit(ExprLit {
                    lit: Lit::Str(text),
                    ..
                }) => Some(text.value()),
                _ => None,
            },
            _ => None,
        })
        .flat_map(|text| {
            text.lines()
                .map(|line| line.strip_prefix(' ').unwrap_or(line).trim_end().to_owned())
                .collect::<Vec<_>>()
        })
        .collect();
    let text = lines.join("\n").trim().to_owned();
    (!text.is_empty()).then_some(text)
}

/// The arguments of `#[tool(name = "..", description = "..", needs_approval, exclusive,
/// replay = "safe")]`.
#[derive(Default)]
pub(crate) struct ToolArgs {
    pub(crate) name: Option<String>,
    pub(crate) description: Option<String>,
    pub(crate) marks: Marks,
}

/// What `#[tool]` says about how calls run: the `Tool` methods the expansion overrides.
#[derive(Clone, Copy, Default)]
pub(crate) struct Marks {
    /// `needs_approval`: every call goes to the `approve` hook.
    pub(crate) needs_approval: bool,
    /// `exclusive`: a call runs alone.
    pub(crate) exclusive: bool,
    /// `replay = "safe"`.
    pub(crate) replay_safe: bool,
}

impl Marks {
    /// The `Tool` methods these marks override, inside the generated `impl Tool`.
    pub(crate) fn overrides(self) -> TokenStream {
        let approval = self.needs_approval.then(|| {
            quote::quote! {
                fn approval_rule(&self) -> ::core::option::Option<p::ApprovalRule> {
                    ::core::option::Option::Some(p::always())
                }
            }
        });
        let exclusive = self.exclusive.then(|| {
            quote::quote!(
                fn is_exclusive(&self) -> bool {
                    true
                }
            )
        });
        let replay = self.replay_safe.then(|| {
            quote::quote!(
                fn replay(&self) -> p::Replay {
                    p::Replay::Safe
                }
            )
        });
        quote::quote!(#approval #exclusive #replay)
    }
}

const EXPECTED: &str = "expected `name = \"..\"`, `description = \"..\"`, `needs_approval`, `exclusive` or `replay = \"safe\"`";

impl ToolArgs {
    pub(crate) fn parse(tokens: TokenStream) -> syn::Result<Self> {
        let mut args = Self::default();
        let metas = Punctuated::<Meta, Token![,]>::parse_terminated.parse2(tokens)?;
        for meta in metas {
            if let Meta::Path(path) = &meta {
                if path.is_ident("needs_approval") {
                    args.marks.needs_approval = true;
                } else if path.is_ident("exclusive") {
                    args.marks.exclusive = true;
                } else {
                    return Err(syn::Error::new_spanned(
                        path,
                        format!("unknown argument: {EXPECTED}"),
                    ));
                }
                continue;
            }
            let Meta::NameValue(nv) = &meta else {
                return Err(syn::Error::new_spanned(&meta, EXPECTED));
            };
            let Expr::Lit(ExprLit {
                lit: Lit::Str(text),
                ..
            }) = &nv.value
            else {
                return Err(syn::Error::new_spanned(
                    &nv.value,
                    "expected a string literal",
                ));
            };
            if nv.path.is_ident("name") {
                args.name = Some(text.value());
            } else if nv.path.is_ident("description") {
                args.description = Some(text.value());
            } else if nv.path.is_ident("replay") {
                args.marks.replay_safe = match text.value().as_str() {
                    "safe" => true,
                    "never" => false,
                    _ => {
                        return Err(syn::Error::new_spanned(
                            text,
                            "`replay` is `\"safe\"` or `\"never\"`",
                        ));
                    }
                };
            } else {
                return Err(syn::Error::new_spanned(
                    &nv.path,
                    format!("unknown argument: {EXPECTED}"),
                ));
            }
        }
        Ok(args)
    }

    /// The `#[tool(..)]` attribute among `attrs`, removed from them: how `#[tools]` reads a method's.
    pub(crate) fn take(attrs: &mut Vec<Attribute>) -> syn::Result<Self> {
        let Some(at) = attrs.iter().position(|attr| attr.path().is_ident("tool")) else {
            return Ok(Self::default());
        };
        let attr = attrs.remove(at);
        match attr.meta {
            Meta::Path(_) => Ok(Self::default()),
            Meta::List(list) => Self::parse(list.tokens),
            Meta::NameValue(nv) => Err(syn::Error::new_spanned(nv, "expected `#[tool(..)]`")),
        }
    }
}

/// The error of a tool with no description, at `span`.
pub(crate) fn no_description(span: Span, what: &str) -> syn::Error {
    syn::Error::new(
        span,
        format!(
            "{what} needs a description for the model: add a `///` doc comment, or `#[tool(description = \"..\")]`"
        ),
    )
}

/// `Some("text")` or `None`, as tokens of an `Option<&'static str>`.
pub(crate) fn optional_text(text: Option<String>) -> TokenStream {
    text.map_or_else(
        || quote::quote!(::core::option::Option::None),
        |text| quote::quote!(::core::option::Option::Some(#text)),
    )
}
