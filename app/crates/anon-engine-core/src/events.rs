//! Subscription to engine events.
//!
//! The stream hides the channel implementation. A subscriber that falls behind
//! learns exactly that: [`EventStreamError::Lagged`] reports how many events it
//! missed, and the caller refreshes from [`Snapshot`](crate::Snapshot), which
//! carries the matching sequence number.

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use tokio::sync::broadcast;

use crate::{EngineEvent, EngineEventKind};

/// How many events a slow subscriber may fall behind before it is told that it
/// lost some. Snapshot refresh is the recovery path.
pub(crate) const EVENT_CAPACITY: usize = 256;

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

/// Sequence numbers plus the broadcast channel, shared by the engine service
/// and the task that forwards backend notifications.
pub(crate) struct EventBus {
    sequence: AtomicU64,
    sender: Mutex<Option<broadcast::Sender<EngineEvent>>>,
}

impl EventBus {
    pub(crate) fn new() -> EventBus {
        let (sender, _) = broadcast::channel(EVENT_CAPACITY);
        EventBus {
            sequence: AtomicU64::new(0),
            sender: Mutex::new(Some(sender)),
        }
    }

    pub(crate) fn publish(&self, kind: EngineEventKind) {
        let sequence = self.sequence.fetch_add(1, Ordering::SeqCst) + 1;
        let sender = self.sender.lock().unwrap_or_else(PoisonError::into_inner);
        // No subscriber and a closed bus are both normal.
        if let Some(sender) = sender.as_ref() {
            let _ = sender.send(EngineEvent { sequence, kind });
        }
    }

    pub(crate) fn subscribe(&self) -> EventStream {
        let sender = self.sender.lock().unwrap_or_else(PoisonError::into_inner);
        match sender.as_ref() {
            Some(sender) => EventStream::new(sender.subscribe()),
            None => {
                let (sender, receiver) = broadcast::channel(1);
                drop(sender);
                EventStream::new(receiver)
            }
        }
    }

    /// Closes every stream once the queued events have been read.
    pub(crate) fn close(&self) {
        let sender = self
            .sender
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        drop(sender);
    }

    pub(crate) fn sequence(&self) -> u64 {
        self.sequence.load(Ordering::SeqCst)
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
