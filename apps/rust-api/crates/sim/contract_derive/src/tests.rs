//! T2: every `compile_error!` rule of both derives. The expansions are plain functions of the
//! parsed input, so this needs no trybuild and no compiler-version-dependent `.stderr` files.

use proc_macro2::TokenStream;
use syn::{DeriveInput, parse_str};

use crate::{enums, layout};

type Expand = fn(&DeriveInput) -> syn::Result<TokenStream>;

fn errors(expand: Expand, source: &str) -> Vec<String> {
    match expand(&parse_str(source).unwrap()) {
        Ok(tokens) => panic!("accepted: {source}\n{tokens}"),
        Err(e) => e.into_iter().map(|e| e.to_string()).collect(),
    }
}

#[test]
fn layout_accepts_a_repr_c_struct_of_words() {
    let input = parse_str("#[repr(C)] struct A { a: u32, b: i32, c: f32 }").unwrap();
    assert!(layout::expand(&input).is_ok());
}

#[test]
fn layout_rejects_bad_input() {
    for (source, want) in [
        (
            "#[repr(u32)] enum A { B = 1 }",
            "Layout: only a struct can derive it",
        ),
        (
            "#[repr(C)] struct A(u32);",
            "Layout: the struct needs named fields",
        ),
        (
            "#[repr(C)] struct A;",
            "Layout: the struct needs named fields",
        ),
        ("struct A { a: u32 }", "Layout: add #[repr(C)]"),
        (
            "#[repr(C)] struct A<T> { a: u32 }",
            "Layout: no generics or lifetimes",
        ),
        ("#[repr(C)] struct A {}", "Layout: at least one field"),
        (
            "#[repr(C)] struct A { a: u64 }",
            "Layout: every field is exactly u32, i32 or f32",
        ),
        (
            "#[repr(C)] struct A { a: u8 }",
            "Layout: every field is exactly u32, i32 or f32",
        ),
        (
            "#[repr(C)] struct A { a: [u32; 2] }",
            "Layout: every field is exactly u32, i32 or f32",
        ),
        (
            "#[repr(C)] struct A { a: usize }",
            "Layout: every field is exactly u32, i32 or f32",
        ),
    ] {
        assert_eq!(errors(layout::expand, source), [want], "{source}");
    }
}

#[test]
fn layout_reports_every_bad_field_at_once() {
    assert_eq!(
        errors(layout::expand, "struct A { a: u8, b: u16 }").len(),
        3
    );
}

#[test]
fn contract_enum_rejects_bad_input() {
    for (source, want) in [
        (
            "#[repr(C)] struct A { a: u32 }",
            "ContractEnum: only an enum can derive it",
        ),
        ("enum A { B = 1 }", "ContractEnum: add #[repr(u32)]"),
        (
            "#[repr(u32)] enum A<T> { B = 1 }",
            "ContractEnum: no generics or lifetimes",
        ),
        (
            "#[repr(u32)] enum A {}",
            "ContractEnum: at least one variant",
        ),
        (
            "#[repr(u32)] enum A { B(u32) = 1 }",
            "ContractEnum: variants have no fields",
        ),
        (
            "#[repr(u32)] enum A { B }",
            "ContractEnum: every variant needs a literal u32 discriminant",
        ),
        (
            "#[repr(u32)] enum A { B = 1 + 1 }",
            "ContractEnum: every variant needs a literal u32 discriminant",
        ),
    ] {
        assert_eq!(errors(enums::expand, source), [want], "{source}");
    }
}
