//! `#[tools]`: an `impl` block → the block, unchanged, with every method a tool and the type a
//! `ToolSet`. The value is shared by its tools behind an `Arc`; no public item is generated.

use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::{ImplItem, ItemImpl, Type};

use crate::attrs::{ToolArgs, docs, no_description};
use crate::tool::{ToolFn, companion_name};

pub(crate) fn expand(attr: TokenStream, item: TokenStream) -> TokenStream {
    // On an error the item stays as written, so its own uses compile and only the macro's error
    // shows.
    let fallback = item.clone();
    expand_impl(attr, item).unwrap_or_else(|error| {
        let error = error.to_compile_error();
        quote!(#fallback #error)
    })
}

fn expand_impl(attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    if !attr.is_empty() {
        return Err(syn::Error::new_spanned(
            attr,
            "`#[tools]` takes no arguments; name or describe a method with `#[tool(..)]` on it",
        ));
    }
    let mut block: ItemImpl = syn::parse2(item)?;
    if let Some((_, path, _)) = &block.trait_ {
        return Err(syn::Error::new_spanned(
            path,
            "`#[tools]` goes on an inherent `impl` block, not a trait implementation",
        ));
    }
    if !block.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &block.generics,
            "a tool set cannot be generic: the model calls concrete methods",
        ));
    }
    let self_ty: Type = (*block.self_ty).clone();
    let mut tools = Vec::new();
    for item in &mut block.items {
        let ImplItem::Fn(method) = item else {
            continue;
        };
        let args = ToolArgs::take(&mut method.attrs)?;
        let Some(receiver) = method.sig.receiver() else {
            return Err(syn::Error::new_spanned(
                &method.sig.ident,
                "every method of a `#[tools]` block is a tool and takes `&self`; put other functions in another `impl` block",
            ));
        };
        if receiver.reference.is_none() || receiver.mutability.is_some() {
            return Err(syn::Error::new_spanned(
                receiver,
                "a tool method takes `&self`: its tools share the value, and calls may run at once",
            ));
        }
        let description = args
            .description
            .clone()
            .or_else(|| docs(&method.attrs))
            .ok_or_else(|| no_description(method.sig.ident.span(), "a tool method"))?;
        let mut tool = ToolFn::read(&mut method.sig, args.name, description)?;
        tool.marks = args.marks;
        tools.push((method.sig.ident.clone(), tool));
    }
    let mut structs = Vec::new();
    let mut adds = Vec::new();
    for (method, tool) in &tools {
        let ty = format_ident!("__Agent{}", companion_name(method));
        let body = tool.implement(
            &quote!(#ty),
            &quote!(this.#method),
            &quote!(let this = ::std::sync::Arc::clone(&self.0);),
        );
        structs.push(quote! {
            struct #ty(::std::sync::Arc<#self_ty>);
            const _: () = { #body };
        });
        adds.push(quote!(.tool(#ty(::std::sync::Arc::clone(&shared)))));
    }
    Ok(quote! {
        #block

        const _: () = {
            use ::agent::__private as p;

            #(#structs)*

            impl p::ToolSet for #self_ty {
                fn add_to(self, tools: p::Tools) -> p::Tools {
                    let shared = ::std::sync::Arc::new(self);
                    let _ = &shared;
                    tools #(#adds)*
                }
            }
        };
    })
}
