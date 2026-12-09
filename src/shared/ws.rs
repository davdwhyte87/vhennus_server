//! Websocket heartbeat.
//!
//! A phone that loses signal often disappears without closing its socket, so the
//! server never hears from it again. Without a heartbeat its handler waits forever
//! and its `Session` stays registered, which keeps the connection (a file
//! descriptor) open. `next_ws_msg` pings quiet clients and gives up on dead ones.

use std::time::Duration;

use actix_ws::{Message, MessageStream, Session};
use futures_util::StreamExt;

/// Ping a client after this long without hearing from it.
pub const PING_EVERY: Duration = Duration::from_secs(30);
/// Treat a client as gone after this long without any frame (pongs count).
pub const IDLE_LIMIT: Duration = Duration::from_secs(90);

/// Next frame from the client, or `None` when the socket closed, errored or went silent
/// for longer than `IDLE_LIMIT`. Use as `while let Some(msg) = next_ws_msg(..).await`, so
/// the cleanup after the loop always runs.
pub async fn next_ws_msg(session: &mut Session, stream: &mut MessageStream) -> Option<Message> {
    let mut silent = Duration::ZERO;
    loop {
        match actix_web::rt::time::timeout(PING_EVERY, stream.next()).await {
            Ok(Some(Ok(msg))) => return Some(msg),
            Ok(_) => return None, // closed, or a protocol error
            Err(_) => {
                silent += PING_EVERY;
                if silent >= IDLE_LIMIT {
                    return None;
                }
                if session.ping(b"").await.is_err() {
                    return None;
                }
            }
        }
    }
}
