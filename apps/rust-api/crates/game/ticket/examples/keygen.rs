//! Prints a fresh ticket key pair for `.env`: the seed (API, `MATCHMAKING_TICKET_KEY`) and the
//! public key (game node, `GAME_TICKET_KEYS=<kid>:<public>`).

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rb_game_ticket::TicketSigner;

fn main() {
    let seed: [u8; 32] = rand::random();
    let signer = TicketSigner::from_seed(1, &seed);
    println!("MATCHMAKING_TICKET_KEY={}", STANDARD.encode(seed));
    println!(
        "GAME_TICKET_KEYS=1:{}",
        STANDARD.encode(signer.public_key())
    );
}
