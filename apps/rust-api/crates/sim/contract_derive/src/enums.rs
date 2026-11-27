//! `#[derive(ContractEnum)]`: variant table, fingerprint and the u32 conversions.

use proc_macro2::TokenStream;
use quote::quote;
use syn::ext::IdentExt;
use syn::{Data, DeriveInput, Error, Expr, ExprLit, Fields, Lit};

use crate::{has_repr, push_error};

pub(crate) fn expand(input: &DeriveInput) -> syn::Result<TokenStream> {
    let name = &input.ident;
    let Data::Enum(data) = &input.data else {
        return Err(Error::new_spanned(
            name,
            "ContractEnum: only an enum can derive it",
        ));
    };

    let mut errors = None;
    if !has_repr(input, "u32") {
        push_error(
            &mut errors,
            Error::new_spanned(name, "ContractEnum: add #[repr(u32)]"),
        );
    }
    if !input.generics.params.is_empty() || input.generics.where_clause.is_some() {
        push_error(
            &mut errors,
            Error::new_spanned(&input.generics, "ContractEnum: no generics or lifetimes"),
        );
    }
    if data.variants.is_empty() {
        push_error(
            &mut errors,
            Error::new_spanned(name, "ContractEnum: at least one variant"),
        );
    }

    let mut descs = Vec::with_capacity(data.variants.len());
    let mut arms = Vec::with_capacity(data.variants.len());
    for variant in &data.variants {
        if !matches!(variant.fields, Fields::Unit) {
            push_error(
                &mut errors,
                Error::new_spanned(variant, "ContractEnum: variants have no fields"),
            );
            continue;
        }
        let Some(value) = variant
            .discriminant
            .as_ref()
            .and_then(|(_, e)| literal_u32(e))
        else {
            push_error(
                &mut errors,
                Error::new_spanned(
                    variant,
                    "ContractEnum: every variant needs a literal u32 discriminant",
                ),
            );
            continue;
        };
        let ident = &variant.ident;
        let variant_name = ident.unraw().to_string();
        descs.push(quote! {
            ::rb_sim_contract::layout::VariantDesc { name: #variant_name, value: #value }
        });
        arms.push(quote! { #value => ::core::option::Option::Some(Self::#ident), });
    }
    if let Some(error) = errors {
        return Err(error);
    }

    let type_name = name.unraw().to_string();
    Ok(quote! {
        impl ::rb_sim_contract::layout::ContractEnum for #name {
            const NAME: &'static str = #type_name;
            const VARIANTS: &'static [::rb_sim_contract::layout::VariantDesc] = &[#(#descs),*];
            const FINGERPRINT: u64 =
                ::rb_sim_contract::layout::enum_fingerprint(Self::NAME, Self::VARIANTS);

            fn from_u32(v: u32) -> ::core::option::Option<Self> {
                match v {
                    #(#arms)*
                    _ => ::core::option::Option::None,
                }
            }

            fn to_u32(self) -> u32 {
                self as u32
            }
        }
    })
}

fn literal_u32(expr: &Expr) -> Option<u32> {
    let Expr::Lit(ExprLit {
        lit: Lit::Int(int), ..
    }) = expr
    else {
        return None;
    };
    int.base10_parse::<u32>().ok()
}
