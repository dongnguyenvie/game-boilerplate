//! Entity kinds, the value of `Meta.kind`.

use crate::ContractEnum;

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, ContractEnum)]
pub enum Kind {
    Player = 0,
    Projectile = 1,
    DecoRock = 2,
    DecoTree = 3,
    DecoCrate = 4,
    DecoCrystal = 5,
}
