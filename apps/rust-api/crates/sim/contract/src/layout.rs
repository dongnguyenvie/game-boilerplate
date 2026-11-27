//! The `Layout`/`ContractEnum` traits the derives implement, and the const FNV-1a 64 helpers that
//! build every fingerprint.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldTy {
    U32,
    I32,
    F32,
}

#[derive(Clone, Copy, Debug)]
pub struct FieldDesc {
    pub name: &'static str,
    pub ty: FieldTy,
    /// Bytes from the start of the struct.
    pub offset: u32,
}

/// A `#[repr(C)]` struct of 4-byte fields, readable from TypeScript by word index.
pub trait Layout: Copy + Default + 'static {
    const NAME: &'static str;
    /// Bytes, a multiple of 4.
    const SIZE: u32;
    /// `SIZE / 4`.
    const WORDS: u32;
    const FIELDS: &'static [FieldDesc];
    const FINGERPRINT: u64;
}

#[derive(Clone, Copy, Debug)]
pub struct VariantDesc {
    pub name: &'static str,
    pub value: u32,
}

/// A `#[repr(u32)]` enum shared with TypeScript.
pub trait ContractEnum: Copy + 'static {
    const NAME: &'static str;
    const VARIANTS: &'static [VariantDesc];
    const FINGERPRINT: u64;
    fn from_u32(v: u32) -> Option<Self>;
    fn to_u32(self) -> u32;
}

#[derive(Clone, Copy, Debug)]
pub struct ConstDesc {
    pub name: &'static str,
    pub value: u32,
}

pub const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x100_0000_01b3;

pub const fn fnv_bytes(mut h: u64, b: &[u8]) -> u64 {
    let mut i = 0;
    while i < b.len() {
        h = (h ^ b[i] as u64).wrapping_mul(FNV_PRIME);
        i += 1;
    }
    h
}

/// Hashes the 4 little-endian bytes of `v`.
pub const fn fnv_u32(h: u64, v: u32) -> u64 {
    fnv_bytes(h, &v.to_le_bytes())
}

pub const fn struct_fingerprint(name: &str, size: u32, fields: &[FieldDesc]) -> u64 {
    let mut h = fnv_bytes(FNV_OFFSET, b"struct");
    h = fnv_bytes(h, name.as_bytes());
    h = fnv_u32(h, size);
    let mut i = 0;
    while i < fields.len() {
        h = fnv_bytes(h, fields[i].name.as_bytes());
        h = fnv_u32(h, fields[i].ty as u32);
        h = fnv_u32(h, fields[i].offset);
        i += 1;
    }
    h
}

pub const fn enum_fingerprint(name: &str, v: &[VariantDesc]) -> u64 {
    let mut h = fnv_bytes(FNV_OFFSET, b"enum");
    h = fnv_bytes(h, name.as_bytes());
    let mut i = 0;
    while i < v.len() {
        h = fnv_bytes(h, v[i].name.as_bytes());
        h = fnv_u32(h, v[i].value);
        i += 1;
    }
    h
}

pub const fn consts_fingerprint(c: &[ConstDesc]) -> u64 {
    let mut h = fnv_bytes(FNV_OFFSET, b"consts");
    let mut i = 0;
    while i < c.len() {
        h = fnv_bytes(h, c[i].name.as_bytes());
        h = fnv_u32(h, c[i].value);
        i += 1;
    }
    h
}

/// Folds fingerprints in order: the low then the high u32 of each.
pub const fn combine(parts: &[u64]) -> u64 {
    let mut h = FNV_OFFSET;
    let mut i = 0;
    while i < parts.len() {
        h = fnv_u32(h, parts[i] as u32);
        h = fnv_u32(h, (parts[i] >> 32) as u32);
        i += 1;
    }
    h
}
