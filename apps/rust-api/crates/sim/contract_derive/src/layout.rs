//! `#[derive(Layout)]`: field table, size and fingerprint, plus the no-padding asserts.

use proc_macro2::TokenStream;
use quote::quote;
use syn::ext::IdentExt;
use syn::{Data, DeriveInput, Error, Fields, Ident, Type};

use crate::{has_repr, push_error};

pub(crate) fn expand(input: &DeriveInput) -> syn::Result<TokenStream> {
    let name = &input.ident;
    let Data::Struct(data) = &input.data else {
        return Err(Error::new_spanned(
            name,
            "Layout: only a struct can derive it",
        ));
    };
    let Fields::Named(fields) = &data.fields else {
        return Err(Error::new_spanned(
            name,
            "Layout: the struct needs named fields",
        ));
    };

    let mut errors = None;
    if !has_repr(input, "C") {
        push_error(
            &mut errors,
            Error::new_spanned(name, "Layout: add #[repr(C)]"),
        );
    }
    if !input.generics.params.is_empty() || input.generics.where_clause.is_some() {
        push_error(
            &mut errors,
            Error::new_spanned(&input.generics, "Layout: no generics or lifetimes"),
        );
    }
    if fields.named.is_empty() {
        push_error(
            &mut errors,
            Error::new_spanned(name, "Layout: at least one field"),
        );
    }

    let mut descs = Vec::with_capacity(fields.named.len());
    for field in &fields.named {
        let Some(ident) = &field.ident else { continue };
        let Some(ty) = field_ty(&field.ty) else {
            push_error(
                &mut errors,
                Error::new_spanned(&field.ty, "Layout: every field is exactly u32, i32 or f32"),
            );
            continue;
        };
        let field_name = ident.unraw().to_string();
        descs.push(quote! {
            ::rb_sim_contract::layout::FieldDesc {
                name: #field_name,
                ty: ::rb_sim_contract::layout::FieldTy::#ty,
                offset: ::core::mem::offset_of!(#name, #ident) as u32,
            }
        });
    }
    if let Some(error) = errors {
        return Err(error);
    }

    let type_name = name.unraw().to_string();
    let count = fields.named.len();
    let padding = format!("{type_name}: every field is 4 bytes, no padding");
    Ok(quote! {
        impl ::rb_sim_contract::layout::Layout for #name {
            const NAME: &'static str = #type_name;
            const SIZE: u32 = ::core::mem::size_of::<#name>() as u32;
            const WORDS: u32 = Self::SIZE / 4;
            const FIELDS: &'static [::rb_sim_contract::layout::FieldDesc] = &[#(#descs),*];
            const FINGERPRINT: u64 = ::rb_sim_contract::layout::struct_fingerprint(
                Self::NAME,
                Self::SIZE,
                Self::FIELDS,
            );
        }
        const _: () = {
            assert!(::core::mem::size_of::<#name>() == #count * 4, #padding);
            assert!(::core::mem::align_of::<#name>() == 4);
        };
    })
}

/// The `FieldTy` variant of a one-ident path `u32`, `i32` or `f32`.
fn field_ty(ty: &Type) -> Option<Ident> {
    let Type::Path(path) = ty else { return None };
    if path.qself.is_some() {
        return None;
    }
    let ident = path.path.get_ident()?;
    let variant = match ident.to_string().as_str() {
        "u32" => "U32",
        "i32" => "I32",
        "f32" => "F32",
        _ => return None,
    };
    Some(Ident::new(variant, ident.span()))
}
