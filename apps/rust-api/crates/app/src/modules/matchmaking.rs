//! Registration of `rb_mod_matchmaking` (`docs/specs/server.md` §5.9).

use rb_kernel_platform::{Deps, Module};
use rb_mod_matchmaking::MatchmakingModule;

pub(super) fn module(deps: &Deps) -> Box<dyn Module> {
    Box::new(MatchmakingModule::new(deps))
}
