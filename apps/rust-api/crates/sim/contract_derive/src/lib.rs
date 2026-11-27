//! Derives for rb_sim_contract: offsets, stride and fingerprint of the `#[repr(C)]` render layout
//! (runs on the host). The TypeScript side is written by `rb_bin_contract_gen` from the registry.

use proc_macro::TokenStream;
use syn::{DeriveInput, parse_macro_input};

mod enums;
mod layout;

/// `impl rb_sim_contract::layout::Layout` for a `#[repr(C)]` struct of `u32`/`i32`/`f32` fields.
#[proc_macro_derive(Layout)]
pub fn derive_layout(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    layout::expand(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// `impl rb_sim_contract::layout::ContractEnum` for a fieldless `#[repr(u32)]` enum whose
/// variants all have a literal discriminant.
#[proc_macro_derive(ContractEnum)]
pub fn derive_contract_enum(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    enums::expand(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// True when one of the `#[repr(...)]` attributes lists `want`.
fn has_repr(input: &DeriveInput, want: &str) -> bool {
    input
        .attrs
        .iter()
        .filter(|a| a.path().is_ident("repr"))
        .any(|a| {
            let mut found = false;
            // A repr the closure cannot read (`align(8)`) ends the walk; rustc reports a bad one.
            let _ = a.parse_nested_meta(|meta| {
                found |= meta.path.is_ident(want);
                Ok(())
            });
            found
        })
}

/// Collects errors, so one build reports every bad field.
fn push_error(errors: &mut Option<syn::Error>, error: syn::Error) {
    match errors {
        Some(all) => all.combine(error),
        None => *errors = Some(error),
    }
}

#[cfg(test)]
mod tests;
