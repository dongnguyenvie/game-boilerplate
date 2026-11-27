//! The SoA state. Every array is sized in `World::new` and never resized.

mod decos;
mod events;
mod players;
mod projectiles;

pub(crate) use decos::{BOB_AMPLITUDE, BOB_BASE, DECO_MARGIN};
pub use decos::{DecoRange, Decos};
pub use events::EventBuf;
pub use players::{NO_TARGET, PLAYERS, Players};
pub use projectiles::Projectiles;
