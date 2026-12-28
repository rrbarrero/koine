//! The operator's favorite chats, and a feed of their changes for the panel
//! and the app. Like what has been read, they are not audited.

use std::sync::Arc;

use tokio::sync::broadcast;

use crate::domain::favorite::Favorite;
use crate::ports::{Clock, Store, StoreError};

/// Favorite chats.
pub struct Favorites {
    store: Arc<dyn Store>,
    clock: Arc<dyn Clock>,
    changes: broadcast::Sender<()>,
}

impl Favorites {
    /// Favorites kept in `store`.
    pub fn new(store: Arc<dyn Store>, clock: Arc<dyn Clock>) -> Self {
        Self {
            store,
            clock,
            changes: broadcast::channel(16).0,
        }
    }

    /// Every favorite, in the order they were added.
    pub fn list(&self) -> Result<Vec<Favorite>, StoreError> {
        self.store.favorites()
    }

    /// Adds `chat`; adding it again does nothing.
    pub fn add(&self, chat: &Favorite) -> Result<(), StoreError> {
        if self.store.add_favorite(chat, self.clock.now())? {
            self.changed();
        }
        Ok(())
    }

    /// Removes `chat`, if it is there.
    pub fn remove(&self, chat: &Favorite) -> Result<(), StoreError> {
        if self.store.remove_favorite(chat)? {
            self.changed();
        }
        Ok(())
    }

    /// Something that may have taken favorites with it happened: an agent,
    /// a group or a namespace was deleted.
    pub fn changed(&self) {
        // No receivers is fine: nobody is looking.
        let _ = self.changes.send(());
    }

    /// A tick after each change.
    pub fn follow(&self) -> broadcast::Receiver<()> {
        self.changes.subscribe()
    }
}
