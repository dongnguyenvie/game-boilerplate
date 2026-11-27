//! `rb_kernel_core`: the vocabulary every crate shares.
//!
//! - [`error`] / [`problem`]: [`AppError`] and the `application/problem+json` body ([`Problem`]),
//!   with no HTTP framework dependency (`kernel/http` maps it to a response).
//! - [`codes`]: the stable error code strings.
//! - [`ids`]: UUID v7 row ids.
//! - [`paging`]: cursor (keyset) pages, `first` / `after` in, `{ data, pageInfo }` out.
//! - [`clock`]: the [`Clock`] trait with system and fixed clocks.
//! - [`validate`]: input checks a schema cannot express.
//! - [`enums`]: the shared enums and their persisted string values.

pub mod clock;
pub mod codes;
pub mod enums;
pub mod error;
pub mod ids;
pub mod paging;
pub mod problem;
pub mod validate;

pub use clock::{Clock, FixedClock, SystemClock};
pub use error::{AppError, FieldError};
pub use paging::{Page, PageInfo, PageInput};
pub use problem::Problem;
