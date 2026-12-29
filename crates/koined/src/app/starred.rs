//! The operator's starred messages, and a feed of their changes for the
//! panel and the app. Like the favorite chats, they are not audited.

use std::sync::Arc;

use koine_protocol::AttachmentKey;
use tokio::sync::broadcast;

use crate::domain::favorite::Favorite;
use crate::domain::operator::ChatEntry;
use crate::domain::starred::{MessageContext, MessageRef, StarChange};
use crate::ports::{Clock, Store, StoreError};

/// Messages shown at each side of the one opened.
pub const CONTEXT_EACH_SIDE: u32 = 50;

/// Starred messages.
pub struct Starred {
    store: Arc<dyn Store>,
    clock: Arc<dyn Clock>,
    changes: broadcast::Sender<StarChange>,
}

impl Starred {
    /// Stars kept in `store`.
    pub fn new(store: Arc<dyn Store>, clock: Arc<dyn Clock>) -> Self {
        Self {
            store,
            clock,
            changes: broadcast::channel(64).0,
        }
    }

    /// Every starred message, or those of `chat`; the latest message first.
    pub fn list(&self, chat: Option<&Favorite>) -> Result<Vec<ChatEntry>, StoreError> {
        self.store.starred_messages(chat)
    }

    /// `message` among those around it; `NotFound` if it is not kept.
    pub fn context(&self, message: &MessageRef) -> Result<MessageContext, StoreError> {
        self.store.message_context(message, CONTEXT_EACH_SIDE)
    }

    /// Stars `message`; again does nothing.
    pub fn add(&self, message: &MessageRef) -> Result<(), StoreError> {
        let change = self.store.star_message(message, self.clock.now())?;
        self.announce(change);
        Ok(())
    }

    /// Removes the star of `message`, if it has one.
    pub fn remove(&self, message: &MessageRef) -> Result<(), StoreError> {
        let change = self.store.unstar_message(message)?;
        self.announce(change);
        Ok(())
    }

    fn announce(&self, change: Option<StarChange>) {
        if let Some(change) = change {
            // No receivers is fine: nobody is looking.
            let _ = self.changes.send(change);
        }
    }

    /// Each change.
    pub fn follow(&self) -> broadcast::Receiver<StarChange> {
        self.changes.subscribe()
    }

    /// Whether the file `key` of a kept message can still be downloaded.
    pub fn file_available(&self, key: &AttachmentKey) -> Result<bool, StoreError> {
        let now = self.clock.now();
        Ok(self
            .store
            .attachment(key)?
            .is_some_and(|stored| now < stored.expires_at))
    }
}
