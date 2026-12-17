//! `#[tool]`: a function → the function, unchanged, and a companion type implementing `Tool`.
//!
//! The expansion, for `async fn weather(city: String, unit: Option<Unit>) -> Result<String>`:
//!
//! ```text
//! async fn weather(city: String, unit: Option<Unit>) -> Result<String> { .. }  // unchanged
//!
//! /// <the tool's description>
//! #[derive(Clone, Copy, Debug, Default)]
//! pub struct WeatherTool;                    // the one public item
//!
//! const _: () = {                            // everything else, private, through `__private` only
//!     #[derive(Deserialize)] struct Args { city: String, unit: Option<Unit> }
//!     impl Tool for WeatherTool {
//!         fn spec(&self) -> ToolSpec { .. }  // name, description, schema of the parameters
//!         fn call(&self, args, cx) -> impl Future<..> + Send { .. weather(city, unit).await .. }
//!     }
//! };
//! ```

use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote, quote_spanned};
use syn::spanned::Spanned;
use syn::{FnArg, Ident, ItemFn, Pat, ReturnType, Signature, Type};

use crate::attrs::{Marks, ToolArgs, docs, no_description, optional_text};

pub(crate) fn expand(attr: TokenStream, item: TokenStream) -> TokenStream {
    // On an error the item stays as written, so its own uses compile and only the macro's error
    // shows.
    let fallback = item.clone();
    expand_fn(attr, item).unwrap_or_else(|error| {
        let error = error.to_compile_error();
        quote!(#fallback #error)
    })
}

fn expand_fn(attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let args = ToolArgs::parse(attr)?;
    let mut function: ItemFn = syn::parse2(item)?;
    if let Some(receiver) = function.sig.receiver() {
        return Err(syn::Error::new_spanned(
            receiver,
            "`#[tool]` is for free functions; for methods, put `#[tools]` on the `impl` block",
        ));
    }
    let description = args
        .description
        .clone()
        .or_else(|| docs(&function.attrs))
        .ok_or_else(|| no_description(function.sig.ident.span(), "a tool"))?;
    let mut tool = ToolFn::read(&mut function.sig, args.name, description)?;
    tool.marks = args.marks;
    let vis = &function.vis;
    let ident = &function.sig.ident;
    let companion = companion_name(ident);
    let doc = &tool.description;
    let callee = quote!(#ident);
    let body = tool.implement(&quote!(#companion), &callee, &quote!());
    Ok(quote! {
        #function

        #[doc = #doc]
        #[derive(::core::clone::Clone, ::core::marker::Copy, ::core::fmt::Debug, ::core::default::Default)]
        #vis struct #companion;

        const _: () = { #body };
    })
}

/// `weather` → `WeatherTool`, `get_weather` → `GetWeatherTool`.
pub(crate) fn companion_name(ident: &Ident) -> Ident {
    let pascal: String = ident
        .to_string()
        .trim_start_matches("r#")
        .split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut chars = w.chars();
            chars
                .next()
                .map(|c| c.to_ascii_uppercase().to_string() + chars.as_str())
                .unwrap_or_default()
        })
        .collect();
    format_ident!("{pascal}Tool", span = ident.span())
}

/// A function or method as a tool: what the model sees and how a call reaches it.
pub(crate) struct ToolFn {
    pub(crate) name: String,
    pub(crate) description: String,
    params: Vec<Param>,
    /// Where `cx: ToolCx` goes among the arguments, when the function takes it.
    cx: Option<usize>,
    asyncness: bool,
    returns_result: bool,
    /// What `#[tool(..)]` says about how calls run.
    pub(crate) marks: Marks,
}

struct Param {
    ident: Ident,
    ty: Type,
    description: Option<String>,
}

impl ToolFn {
    /// Reads a signature, removing the doc comments of its parameters (Rust allows none there).
    pub(crate) fn read(
        sig: &mut Signature,
        name: Option<String>,
        description: String,
    ) -> syn::Result<Self> {
        if !sig.generics.params.is_empty() {
            return Err(syn::Error::new_spanned(
                &sig.generics,
                "a tool cannot be generic: the model calls one concrete function",
            ));
        }
        let mut params = Vec::new();
        let mut cx = None;
        let mut position = 0;
        for input in &mut sig.inputs {
            let FnArg::Typed(typed) = input else {
                continue;
            };
            let description = docs(&typed.attrs);
            typed.attrs.retain(|attr| !attr.path().is_ident("doc"));
            let Pat::Ident(pat) = &*typed.pat else {
                return Err(syn::Error::new_spanned(
                    &typed.pat,
                    "a tool parameter is a plain name: its name is the argument's name for the model",
                ));
            };
            if is_named(&typed.ty, "ToolCx") {
                cx = Some(position);
            } else {
                if let Type::Reference(reference) = &*typed.ty {
                    return Err(syn::Error::new_spanned(
                        reference,
                        "tool parameters are owned values (`String`, not `&str`): the arguments are deserialized for each call",
                    ));
                }
                if let Type::ImplTrait(_) = &*typed.ty {
                    return Err(syn::Error::new_spanned(
                        &typed.ty,
                        "a tool parameter needs a concrete type implementing `Deserialize` and `agent::Schema`",
                    ));
                }
                params.push(Param {
                    ident: pat.ident.clone(),
                    ty: (*typed.ty).clone(),
                    description,
                });
            }
            position += 1;
        }
        let returns_result = match &sig.output {
            ReturnType::Default => false,
            ReturnType::Type(_, ty) => is_named(ty, "Result"),
        };
        Ok(Self {
            name: name.unwrap_or_else(|| sig.ident.to_string().trim_start_matches("r#").to_owned()),
            description,
            params,
            cx,
            asyncness: sig.asyncness.is_some(),
            returns_result,
            marks: Marks::default(),
        })
    }

    /// `impl Tool for #tool`, calling `#callee(args..)`; `#setup` runs before the future is made
    /// (`#[tools]` clones its shared receiver there).
    pub(crate) fn implement(
        &self,
        tool: &TokenStream,
        callee: &TokenStream,
        setup: &TokenStream,
    ) -> TokenStream {
        let name = &self.name;
        let description = &self.description;
        let idents: Vec<&Ident> = self.params.iter().map(|p| &p.ident).collect();
        let field_names: Vec<String> = idents
            .iter()
            .map(|i| i.to_string().trim_start_matches("r#").to_owned())
            .collect();
        let types: Vec<&Type> = self.params.iter().map(|p| &p.ty).collect();
        let descriptions = self
            .params
            .iter()
            .map(|p| optional_text(p.description.clone()));
        // The arguments in the function's order, `cx` among them where it was written.
        let mut call_args: Vec<TokenStream> = idents.iter().map(|i| quote!(#i)).collect();
        if let Some(at) = self.cx {
            call_args.insert(at, quote!(cx));
        }
        let unused_cx = self.cx.is_none().then(|| quote!(let _ = cx;));
        let call = quote!(#callee(#(#call_args),*));
        let call = if self.asyncness {
            quote!(#call.await)
        } else {
            call
        };
        let result = if self.returns_result {
            quote! {
                match #call {
                    ::core::result::Result::Ok(value) => p::output(value),
                    ::core::result::Result::Err(error) => ::core::result::Result::Err(p::fail(error)),
                }
            }
        } else {
            quote!(p::output(#call))
        };
        // Spans on the user's types, so a missing `Schema` or `Deserialize` points at them.
        let schemas = types
            .iter()
            .map(|ty| quote_spanned!(ty.span()=> <#ty as p::Schema>::schema()));
        let optional = types
            .iter()
            .map(|ty| quote_spanned!(ty.span()=> !<#ty as p::Schema>::optional()));
        let args_ident = Ident::new("__AgentToolArgs", Span::call_site());
        let marks = self.marks.overrides();
        quote! {
            use ::agent::__private as p;

            #[derive(p::serde::Deserialize)]
            #[serde(crate = "::agent::__private::serde")]
            #[allow(non_camel_case_types)]
            struct #args_ident { #( #idents: #types, )* }

            impl p::Tool for #tool {
                fn spec(&self) -> p::ToolSpec {
                    p::ToolSpec::new(
                        #name,
                        #description,
                        p::object(
                            ::std::vec![#(
                                p::Field {
                                    name: #field_names,
                                    schema: #schemas,
                                    description: #descriptions,
                                    required: #optional,
                                },
                            )*],
                            ::core::option::Option::None,
                            false,
                        ),
                    )
                }

                fn call(
                    &self,
                    args: p::Json,
                    cx: p::ToolCx,
                ) -> impl ::core::future::Future<
                    Output = ::core::result::Result<p::Output, p::Error>,
                > + ::core::marker::Send {
                    let parsed = p::parse_args::<#args_ident>(#name, args);
                    #setup
                    async move {
                        let #args_ident { #(#idents),* } = parsed?;
                        #unused_cx
                        #result
                    }
                }
                #marks
            }
        }
    }
}

/// Whether `ty` is a path whose last segment is `name`: `ToolCx`, `agent::ToolCx`, `Result<..>`.
fn is_named(ty: &Type, name: &str) -> bool {
    match ty {
        Type::Path(path) => path
            .path
            .segments
            .last()
            .is_some_and(|segment| segment.ident == name),
        _ => false,
    }
}
