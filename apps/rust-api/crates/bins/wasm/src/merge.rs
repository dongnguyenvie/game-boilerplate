//! Merges the commands that arrived since the last tick into one batch for `World::apply`.

use rb_sim_contract::{Command, CommandKind, MAX_PLAYERS};

const PLAYERS: usize = MAX_PLAYERS as usize;
/// Join, Leave and commands the world will reject, in arrival order.
pub const SYSTEM_CAP: usize = 64;

/// Keeps the newest `Input` per player with the buttons of every input since the last drain OR-ed
/// in, so a click shorter than one tick is not lost. Everything else queues in arrival order.
pub struct InputMerger {
    latest: [Option<Command>; PLAYERS],
    buttons_or: [u32; PLAYERS],
    system: [Command; SYSTEM_CAP],
    system_len: u32,
    /// System commands dropped because the queue was full.
    pub dropped: u32,
}

impl Default for InputMerger {
    fn default() -> Self {
        Self {
            latest: [None; PLAYERS],
            buttons_or: [0; PLAYERS],
            system: [Command::default(); SYSTEM_CAP],
            system_len: 0,
            dropped: 0,
        }
    }
}

impl InputMerger {
    pub fn push(&mut self, c: Command) {
        let p = c.player() as usize;
        if c.kind() == Some(CommandKind::Input) && p < PLAYERS {
            self.latest[p] = Some(c);
            self.buttons_or[p] |= c.buttons;
            return;
        }
        // Join, Leave, and invalid commands: the world validates and counts the last ones.
        let at = self.system_len as usize;
        if at < SYSTEM_CAP {
            self.system[at] = c;
            self.system_len += 1;
        } else {
            self.dropped = self.dropped.saturating_add(1);
        }
    }

    /// System commands first, then one `Input` per player. `out` has room for
    /// `SYSTEM_CAP + MAX_PLAYERS` commands, so nothing here allocates.
    pub fn drain(&mut self, out: &mut Vec<Command>) {
        out.clear();
        out.extend_from_slice(&self.system[..self.system_len as usize]);
        self.system_len = 0;
        for p in 0..PLAYERS {
            if let Some(mut c) = self.latest[p].take() {
                c.buttons = self.buttons_or[p];
                out.push(c);
            }
            self.buttons_or[p] = 0;
        }
    }
}
