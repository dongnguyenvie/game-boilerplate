use rb_sim_netcode::{Inbound, InputFrame, SessionId};

use crate::jitter::{InputBuffer, LeadWindow};
use crate::outbox::Outbox;

pub struct JoinRequest {
    pub slot: u8,
    pub session: SessionId,
    pub user_id: [u8; 16],
    /// `Hello.resume_tick`: the client keeps its world at this confirmed tick (session resume).
    pub resume_tick: Option<u32>,
    pub input: rtrb::Consumer<Inbound>,
    pub outbox: Box<dyn Outbox>,
}

/// A session's endpoints, moved out of the room on disconnect so the shard never drops them (D1).
pub struct SessionParts {
    pub session: SessionId,
    pub input: rtrb::Consumer<Inbound>,
    pub outbox: Box<dyn Outbox>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Link {
    /// Never joined, or left the world.
    Empty,
    Connected,
    Disconnected {
        since: u32,
    },
}

pub(crate) struct Player {
    pub link: Link,
    pub parts: Option<SessionParts>,
    pub user_id: Option<[u8; 16]>,
    /// Present in the world (a Join was applied, no Leave since).
    pub in_world: bool,
    /// A Join or Leave for this slot waits in the system queue.
    pub sys_queued: bool,
    pub needs_state: bool,
    pub welcome_pending: bool,
    /// The join resumes a session: the Welcome carries no state, the relay starts after this tick.
    pub resume_from: Option<u32>,
    /// The full state sent must be after this tick (the join or the resync request).
    pub want_from: u32,
    /// Full-state transfer in progress: next chunk offset.
    pub xfer: Option<u32>,
    pub sent_upto: u32,
    pub buffer: InputBuffer,
    pub lead: LeadWindow,
    pub last_input: InputFrame,
    pub missing: u32,
    pub overflow: bool,
    pub drop_since: Option<u32>,
    pub last_desync: Option<u32>,
    pub ended_sent: bool,
}

impl Player {
    pub fn new(user_id: Option<[u8; 16]>) -> Self {
        Self {
            link: Link::Empty,
            parts: None,
            user_id,
            in_world: false,
            sys_queued: false,
            needs_state: false,
            welcome_pending: false,
            resume_from: None,
            want_from: 0,
            xfer: None,
            sent_upto: 0,
            buffer: InputBuffer::default(),
            lead: LeadWindow::default(),
            last_input: InputFrame::default(),
            missing: 0,
            overflow: false,
            drop_since: None,
            last_desync: None,
            ended_sent: false,
        }
    }

    pub fn session(&self) -> Option<SessionId> {
        self.parts.as_ref().map(|p| p.session)
    }
}
