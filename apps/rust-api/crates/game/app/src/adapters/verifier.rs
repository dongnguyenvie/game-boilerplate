use rb_game_host::JoinVerifier;
use rb_game_ticket::{JoinClaims, TicketError, TicketVerifier};
use rb_sim_netcode::RejectCode;

pub struct TicketJoinVerifier(pub TicketVerifier);

impl JoinVerifier for TicketJoinVerifier {
    fn verify(&self, ticket: &[u8], now_unix_ms: u64) -> Result<JoinClaims, RejectCode> {
        self.0.verify(ticket, now_unix_ms).map_err(|e| match e {
            TicketError::Expired => RejectCode::TicketExpired,
            TicketError::WrongServer => RejectCode::WrongServer,
            TicketError::Malformed
            | TicketError::UnknownKid
            | TicketError::BadSignature
            | TicketError::BadKey => RejectCode::BadTicket,
        })
    }
}
