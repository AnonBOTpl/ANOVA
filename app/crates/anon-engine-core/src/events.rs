//! Subscription to engine events.
//!
//! The stream hides the channel implementation. A subscriber that falls behind
//! learns exactly that: [`EventStreamError::Lagged`] reports how many events it
//! missed, and the caller refreshes from [`Snapshot`](crate::Snapshot), which
//! carries the matching sequence number.

use std::fmt;

use tokio::sync::broadcast;

use crate::EngineEvent;

pub struct EventStream {
    receiver: broadcast::Receiver<EngineEvent>,
}

impl EventStream {
    pub(crate) fn new(receiver: broadcast::Receiver<EngineEvent>) -> EventStream {
        EventStream { receiver }
    }

    /// Waits for the next event. After `Lagged` the stream stays usable.
    pub async fn recv(&mut self) -> Result<EngineEvent, EventStreamError> {
        match self.receiver.recv().await {
            Ok(event) => Ok(event),
            Err(broadcast::error::RecvError::Lagged(count)) => Err(EventStreamError::Lagged(count)),
            Err(broadcast::error::RecvError::Closed) => Err(EventStreamError::Closed),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventStreamError {
    /// This many events were dropped for this subscriber; refresh the snapshot.
    Lagged(u64),
    Closed,
}

impl fmt::Display for EventStreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EventStreamError::Lagged(count) => {
                write!(f, "{count} engine events were lost; refresh the snapshot")
            }
            EventStreamError::Closed => f.write_str("the engine event stream is closed"),
        }
    }
}

impl std::error::Error for EventStreamError {}
