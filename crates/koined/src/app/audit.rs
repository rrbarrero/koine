//! Writing the audit trail from the use cases.

use crate::domain::audit::AuditEvent;
use crate::ports::Store;

/// Appends to the audit trail. A failure is logged and never undoes the
/// action it describes.
pub fn record(store: &dyn Store, event: &AuditEvent) {
    if let Err(e) = store.record_event(event) {
        tracing::warn!(
            action = %event.action,
            subject = %event.subject,
            "could not record audit event: {e}"
        );
    }
}
