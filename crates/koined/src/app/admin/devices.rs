//! Devices: a phone added from a session signed in with the password and
//! the code opens later sessions with a secret of its own, until revoked.

use super::{Admin, AdminError, AdminSession, SignedIn};
use crate::domain::audit::{AuditAction, AuditEvent};
use crate::domain::credentials::digest_eq;
use crate::domain::device::{self, Device, DeviceSecret};
use crate::ports::StoreError;

impl Admin {
    /// Adds a device named `name` for `by`; the secret is returned only
    /// here. A session a device opened cannot add another: revoking the
    /// device would leave that one behind.
    pub fn add_device(
        &self,
        by: &AdminSession,
        name: &str,
    ) -> Result<(Device, DeviceSecret), AdminError> {
        if by.device.is_some() {
            return Err(AdminError::Forbidden(
                "sign in with the password and the code to add a device",
            ));
        }
        let name = device::name(name).map_err(AdminError::Invalid)?;
        if self.devices.devices()?.len() >= device::MAX_DEVICES {
            return Err(AdminError::Invalid(format!(
                "at most {} devices; revoke one first",
                device::MAX_DEVICES
            )));
        }
        let mut id = [0u8; 8];
        self.random.fill(&mut id);
        let mut secret = [0u8; 32];
        self.random.fill(&mut secret);
        let secret = DeviceSecret::from_random(secret);
        let device = Device {
            id: hex::encode(id),
            username: by.username.clone(),
            name: name.to_owned(),
            secret_hash: secret.hash(),
            push_token: None,
            created_at: self.clock.now(),
            last_used_at: None,
        };
        let audit = AuditEvent::new(
            device.created_at,
            AuditAction::DeviceAdded,
            format!("{} {}", device.id, device.name),
            &by.username,
        );
        self.devices.insert_device(&device, &audit)?;
        Ok((device, secret))
    }

    /// Opens a session for a device with its secret. `from` is the client
    /// IP, recorded in the audit trail.
    pub async fn device_login(
        &self,
        id: &str,
        secret: &str,
        from: &str,
    ) -> Result<SignedIn, AdminError> {
        // Held until the session is in: a revocation at the same time either
        // finds it there or makes the device unknown here.
        let mut sessions = self.sessions.lock().await;
        let Some(device) = self.devices.device(id)? else {
            // Not audited: anyone can make ids up and push real entries out.
            tracing::warn!(from, "sign-in for an unknown device");
            return Err(AdminError::Unauthorized);
        };
        let subject = format!("{} {from}", device.id);
        let right =
            DeviceSecret::parse(secret).is_ok_and(|s| digest_eq(&s.hash(), &device.secret_hash));
        if !right {
            self.audit_as(&device.username, AuditAction::DeviceLoginFailed, subject);
            return Err(AdminError::Unauthorized);
        }
        let now = self.clock.now();
        let audit = AuditEvent::new(now, AuditAction::DeviceLogin, subject, &device.username);
        if !self.devices.device_used(&device.id, now, &audit)? {
            return Err(AdminError::Unauthorized);
        }
        let mut session = self.new_session(&device.username, now);
        session.device = Some(device.id);
        let id = self.random_token();
        sessions.insert(id.clone(), session.clone());
        Ok(SignedIn {
            id,
            session,
            recovery_codes: Vec::new(),
            recovery_left: None,
        })
    }

    /// Every device, newest first.
    pub fn list_devices(&self) -> Result<Vec<Device>, AdminError> {
        Ok(self.devices.devices()?)
    }

    /// Revokes a device: its secret stops working, it gets no more
    /// notifications and the sessions it opened end.
    pub async fn revoke_device(&self, by: &AdminSession, id: &str) -> Result<(), AdminError> {
        let device = self
            .devices
            .device(id)?
            .ok_or_else(|| StoreError::NotFound(format!("device {id}")))?;
        let audit = AuditEvent::new(
            self.clock.now(),
            AuditAction::DeviceRevoked,
            format!("{} {}", device.id, device.name),
            &by.username,
        );
        let deleted = self.devices.delete_device(id, &audit)?;
        self.sessions
            .lock()
            .await
            .retain(|_, s| s.device.as_deref() != Some(id));
        if !deleted {
            return Err(StoreError::NotFound(format!("device {id}")).into());
        }
        Ok(())
    }

    /// Sets (`Some`) or clears (`None`) where a device gets notifications.
    /// A device's own session can only do it for itself.
    pub fn set_push_token(
        &self,
        by: &AdminSession,
        id: &str,
        token: Option<&str>,
    ) -> Result<(), AdminError> {
        if by.device.as_deref().is_some_and(|own| own != id) {
            return Err(AdminError::Forbidden("that is another device"));
        }
        let token = token
            .map(device::push_token)
            .transpose()
            .map_err(AdminError::Invalid)?;
        if !self.devices.set_push_token(id, token)? {
            return Err(StoreError::NotFound(format!("device {id}")).into());
        }
        Ok(())
    }
}
