//! The sign-in flow the verify and provider use cases share: finding, linking or
//! creating the member, the session and the consent standing. Provider sign-ins go
//! through [`UseCases::sign_in`] too.

use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use rb_infra_observability::analytics::Props;
use rb_kernel_core::enums::{AuthProvider, ConsentDocument, MemberStatus};
use rb_kernel_core::{AppError, ids};
use rb_kernel_db::ConstraintKind;
use rb_mod_auth_port::{AuthPayload, ClientMeta, DeviceInput, SignedUp};
use rb_mod_users_port::{AuthMember, CreateAuthMemberError};

use super::{LegalVersions, UseCases};
use crate::domain::{
    Consent, DELETION_GRACE_DAYS, Identity, RESTORE_TOKEN_TTL, account_pending_deletion,
    assert_sign_in_allowed, identity_in_use, invalid_id_token, new_opaque_token, non_empty,
    phone_user_email, restore_key, to_auth_user,
};

/// The consent, device and client of a sign-in.
#[derive(Debug, Clone)]
pub struct SignInContext {
    pub consent: Option<LegalVersions>,
    pub device: DeviceInput,
    pub meta: ClientMeta,
}

/// A verified identity to sign in.
#[derive(Debug, Clone)]
pub(crate) struct VerifiedSignIn {
    pub provider: AuthProvider,
    pub subject: String,
    pub email: Option<String>,
    pub email_verified: bool,
    pub name: Option<String>,
}

impl VerifiedSignIn {
    /// A checked provider token to sign in.
    pub(crate) fn from_identity(
        provider: AuthProvider,
        v: rb_mod_auth_port::VerifiedIdentity,
    ) -> Self {
        Self {
            provider,
            subject: v.subject,
            email: v.email,
            email_verified: v.email_verified,
            name: v.name,
        }
    }
}

/// A failure of resolving the member: a lost race of two first sign-ins is retried once.
enum Resolve {
    Conflict,
    Failed(AppError),
}

impl From<AppError> for Resolve {
    fn from(e: AppError) -> Self {
        Self::Failed(e)
    }
}

impl From<rb_kernel_db::DbError> for Resolve {
    fn from(e: rb_kernel_db::DbError) -> Self {
        if e.constraint_kind() == Some(ConstraintKind::Unique) {
            Self::Conflict
        } else {
            Self::Failed(e.into())
        }
    }
}

impl From<CreateAuthMemberError> for Resolve {
    fn from(e: CreateAuthMemberError) -> Self {
        match e {
            CreateAuthMemberError::Conflict => Self::Conflict,
            CreateAuthMemberError::Other(e) => Self::Failed(e),
        }
    }
}

/// A time in JSON (RFC 3339, UTC).
fn wire_time(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::AutoSi, true)
}

impl UseCases {
    /// Signs a verified identity in: the member found, linked or created, and a new session.
    pub(crate) async fn sign_in(
        &self,
        v: &VerifiedSignIn,
        sc: &SignInContext,
    ) -> Result<AuthPayload, AppError> {
        // Two first sign-ins raced: the loser finds the winner's rows on the second pass.
        let (member, is_new) = match self.resolve_member(v, sc).await {
            Ok(r) => r,
            Err(Resolve::Failed(e)) => return Err(e),
            Err(Resolve::Conflict) => match self.resolve_member(v, sc).await {
                Ok(r) => r,
                Err(Resolve::Failed(e)) => return Err(e),
                Err(Resolve::Conflict) => return Err(identity_in_use()),
            },
        };

        let mut tx = self.db.begin().await?;
        let issued = self
            .create_session(&mut tx, &member.id, &sc.device, &sc.meta)
            .await?;
        tx.commit().await?;
        let method = v.provider.as_str().to_lowercase();
        if is_new {
            let mut props = Props::new();
            props.insert("method".into(), method.clone().into());
            self.analytics.capture(&member.id, "signed_up", props);
        }
        let needs_consent = if is_new {
            false
        } else {
            !self.consents.has(&member.id).await?
        };
        tracing::info!(user_id = %member.id, provider = %v.provider.as_str(), new = is_new, "member_sign_in");
        Ok(AuthPayload {
            access_token: issued.access.value,
            refresh_token: issued.refresh_token,
            access_token_expires_at: issued.access.expires_at,
            user: to_auth_user(&member),
            is_new_user: is_new,
            needs_consent,
        })
    }

    /// Finds the member of the identity, links by verified email or creates one.
    /// A Facebook email never links: an unknown Facebook identity whose email belongs to
    /// a member is `IDENTITY_IN_USE`.
    async fn resolve_member(
        &self,
        v: &VerifiedSignIn,
        sc: &SignInContext,
    ) -> Result<(AuthMember, bool), Resolve> {
        let conn = self.db.conn();
        let identity = self
            .repo
            .find_identity(conn, v.provider.as_str(), &v.subject)
            .await?;
        let mut member = match &identity {
            Some(i) => self.members.find(self.db.conn(), &i.user_id).await?,
            None => None,
        };
        let facebook = v.provider == AuthProvider::Facebook;
        if member.is_none()
            && facebook
            && let Some(email) = &v.email
            && self.member_by_verified_email(email).await?.is_some()
        {
            return Err(identity_in_use().into());
        }
        if member.is_none()
            && v.email_verified
            && !facebook
            && let Some(email) = &v.email
        {
            member = self.member_by_verified_email(email).await?;
        }
        let now = self.clock.now();
        let Some(mut member) = member else {
            return self.create_member(v, sc, now).await;
        };
        if member.status == MemberStatus::Deleted.as_str() {
            return Err(self.refuse_deleted(&member, now).await.into());
        }
        assert_sign_in_allowed(&member, now)?;
        if identity.is_none() {
            self.repo
                .create_identity(self.db.conn(), &new_identity(&member.id, v, now))
                .await?;
        }
        if member.name.is_none()
            && let Some(name) = &v.name
        {
            self.members
                .set_name(self.db.conn(), &member.id, name)
                .await?;
            member.name = Some(name.clone());
        }
        Ok((member, false))
    }

    async fn member_by_verified_email(&self, email: &str) -> Result<Option<AuthMember>, AppError> {
        let Some(identity) = self
            .repo
            .find_identity_by_verified_email(self.db.conn(), email)
            .await?
        else {
            return Ok(None);
        };
        self.members.find(self.db.conn(), &identity.user_id).await
    }

    /// Inserts the member, its identity and the consent rows in one transaction and publishes
    /// `auth.signedUp` in its own savepoint: a lost event never fails the sign-in.
    async fn create_member(
        &self,
        v: &VerifiedSignIn,
        sc: &SignInContext,
        now: DateTime<Utc>,
    ) -> Result<(AuthMember, bool), Resolve> {
        // No member row without the current consent.
        self.consents.assert_current(sc.consent.as_ref()).await?;
        let Some(versions) = sc.consent.as_ref() else {
            return Err(invalid_id_token().into());
        };
        let is_phone = v.provider == AuthProvider::Phone;
        if v.email.is_none() && !is_phone {
            return Err(invalid_id_token().into());
        }
        let id = ids::new_string();
        // A phone-only member has no email; users.email is required and unique.
        let email = v.email.clone().unwrap_or_else(|| phone_user_email(&id));
        let m = AuthMember {
            id: id.clone(),
            email,
            phone: is_phone.then(|| v.subject.clone()),
            name: v.name.clone(),
            status: MemberStatus::Onboarding.as_str().to_owned(),
            suspended_until: None,
            deleted_at: None,
            purge_after: None,
            purged_at: None,
            onboarding_completed_at: None,
            created_at: now,
            updated_at: now,
        };
        let consent = |document: ConsentDocument, version: &str| Consent {
            id: ids::new_string(),
            user_id: id.clone(),
            document: document.as_str().to_owned(),
            version: version.to_owned(),
            accepted_at: now,
            ip: non_empty(&sc.meta.ip),
            user_agent: non_empty(&sc.meta.user_agent),
            platform: non_empty(&sc.device.platform),
            app_version: sc.device.app_version.as_deref().and_then(non_empty),
            created_at: now,
        };
        let rows = [
            consent(ConsentDocument::Terms, &versions.terms),
            consent(ConsentDocument::Privacy, &versions.privacy),
        ];

        let mut tx = self.db.begin().await?;
        self.members.create(tx.conn(), &m).await?;
        self.repo
            .create_identity(tx.conn(), &new_identity(&id, v, now))
            .await?;
        self.repo.create_consents(tx.conn(), &rows).await?;
        let event = SignedUp {
            user_id: id.clone(),
            method: v.provider.as_str().to_lowercase(),
        };
        if let Err(e) = self.publish_in_savepoint(&mut tx, &event).await {
            tracing::error!(user_id = %id, error = %e, "auth: auth.signedUp not stored");
        }
        tx.commit().await?;
        Ok((m, true))
    }

    async fn publish_in_savepoint(
        &self,
        tx: &mut rb_kernel_db::Tx<'_>,
        event: &SignedUp,
    ) -> Result<(), AppError> {
        let mut sp = tx.nested().await?;
        self.publish_signed_up(&mut sp, event).await?;
        sp.commit().await?;
        Ok(())
    }

    /// `ACCOUNT_PENDING_DELETION` with a restore token for `restoreAccount`.
    async fn refuse_deleted(&self, m: &AuthMember, now: DateTime<Utc>) -> AppError {
        let grace = TimeDelta::days(DELETION_GRACE_DAYS);
        let purge_at = m
            .purge_after
            .or_else(|| m.deleted_at.map(|d| d + grace))
            .unwrap_or(now + grace);
        let mut token = None;
        if m.purged_at.is_none() && purge_at > now {
            let t = new_opaque_token();
            match self
                .cache
                .set(&restore_key(&t), m.id.as_bytes(), RESTORE_TOKEN_TTL)
                .await
            {
                Ok(()) => token = Some(t),
                // The client cannot offer restore this time; signing in again retries.
                Err(e) => tracing::warn!(error = %e, "auth: restore token not issued"),
            }
        }
        account_pending_deletion()
            .with_extra("purgeAt", wire_time(purge_at))
            .with_extra("restoreToken", token)
    }
}

fn new_identity(user_id: &str, v: &VerifiedSignIn, now: DateTime<Utc>) -> Identity {
    Identity {
        id: ids::new_string(),
        user_id: user_id.to_owned(),
        provider: v.provider.as_str().to_owned(),
        provider_user_id: v.subject.clone(),
        email: v.email.clone(),
        email_verified: v.email_verified,
        refresh_token_enc: None,
        client_id: None,
        created_at: now,
        updated_at: now,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::testing::{Harness, member, sign_in_ctx};
    use rb_kernel_core::Clock;
    use rb_mod_auth_port::SIGNED_UP;
    use std::sync::atomic::Ordering;

    fn email(addr: &str) -> VerifiedSignIn {
        VerifiedSignIn {
            provider: AuthProvider::Email,
            subject: addr.into(),
            email: Some(addr.into()),
            email_verified: true,
            name: None,
        }
    }

    fn identity(user: &str, provider: &str, subject: &str, mail: &str) -> Identity {
        let now = Utc::now();
        Identity {
            id: format!("i-{user}-{provider}"),
            user_id: user.into(),
            provider: provider.into(),
            provider_user_id: subject.into(),
            email: Some(mail.into()),
            email_verified: true,
            refresh_token_enc: None,
            client_id: None,
            created_at: now,
            updated_at: now,
        }
    }

    #[tokio::test]
    async fn sign_up() {
        let Some(h) = Harness::with_db() else {
            return;
        };
        let ctx = sign_in_ctx("d1");
        let p = h.cases.sign_in(&email("a@x.io"), &ctx).await.unwrap();
        assert!(p.is_new_user);
        assert!(!p.needs_consent);
        let rows = h.members.rows.lock().unwrap().clone();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].status, "ONBOARDING");
        assert_eq!(rows[0].email, "a@x.io");
        assert_eq!(p.user.id, rows[0].id);
        let ids = h.repo.identities.lock().unwrap().clone();
        assert_eq!(ids.len(), 1);
        assert_eq!(
            (ids[0].provider.as_str(), ids[0].user_id.as_str()),
            ("EMAIL", rows[0].id.as_str())
        );
        let mut docs: Vec<(String, String)> = h
            .repo
            .consents
            .lock()
            .unwrap()
            .iter()
            .map(|c| (c.document.clone(), c.version.clone()))
            .collect();
        docs.sort();
        assert_eq!(
            docs,
            vec![
                ("PRIVACY".to_owned(), "p1".to_owned()),
                ("TERMS".to_owned(), "t1".to_owned())
            ]
        );
        assert_eq!(h.repo.sessions.lock().unwrap().len(), 1);
        h.until("auth.signedUp", || h.events.topics() == vec![SIGNED_UP])
            .await;
        // the next sign-in is the same member
        let again = h.cases.sign_in(&email("a@x.io"), &ctx).await.unwrap();
        assert!(!again.is_new_user);
        assert!(!again.needs_consent);
        assert_eq!(again.user.id, p.user.id);
        assert_eq!(h.members.rows.lock().unwrap().len(), 1);
        // no consent given and none on record: the first sign-in is refused
        let mut none = sign_in_ctx("d2");
        none.consent = None;
        let e = h.cases.sign_in(&email("b@x.io"), &none).await.unwrap_err();
        assert_eq!(e.code(), "CONSENT_REQUIRED");
    }

    #[tokio::test]
    async fn link_by_email() {
        let Some(h) = Harness::with_db() else {
            return;
        };
        let ctx = sign_in_ctx("d1");
        h.members.put(member("u1", "a@x.io", "ACTIVE"));
        h.repo
            .identities
            .lock()
            .unwrap()
            .push(identity("u1", "EMAIL", "a@x.io", "a@x.io"));
        let google = VerifiedSignIn {
            provider: AuthProvider::Google,
            subject: "g1".into(),
            email: Some("a@x.io".into()),
            email_verified: true,
            name: Some("Ada".into()),
        };
        let p = h.cases.sign_in(&google, &ctx).await.unwrap();
        assert_eq!(p.user.id, "u1");
        assert!(!p.is_new_user);
        assert_eq!(h.repo.identities.lock().unwrap().len(), 2);
        // the missing name is filled from the provider
        assert_eq!(
            h.members.rows.lock().unwrap()[0].name.as_deref(),
            Some("Ada")
        );
        // Facebook never links by email
        let fb = VerifiedSignIn {
            provider: AuthProvider::Facebook,
            subject: "f1".into(),
            email: Some("a@x.io".into()),
            email_verified: true,
            name: None,
        };
        let e = h.cases.sign_in(&fb, &ctx).await.unwrap_err();
        assert_eq!((e.status(), e.code()), (409, "IDENTITY_IN_USE"));
        assert_eq!(h.repo.identities.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn deleted_pending() {
        let h = Harness::new();
        let ctx = sign_in_ctx("d1");
        let mut m = member("u1", "a@x.io", "DELETED");
        m.deleted_at = Some(h.clock.now() - TimeDelta::days(1));
        h.members.put(m);
        h.repo
            .identities
            .lock()
            .unwrap()
            .push(identity("u1", "EMAIL", "a@x.io", "a@x.io"));
        let e = h.cases.sign_in(&email("a@x.io"), &ctx).await.unwrap_err();
        assert_eq!(e.code(), "ACCOUNT_PENDING_DELETION");
        let extra = format!("{:?}", e.extra());
        assert!(extra.contains("purgeAt"), "{extra}");
        assert!(extra.contains("restoreToken"), "{extra}");
        // the purge date is deletion + 30 days
        let want =
            wire_time(h.clock.now() - TimeDelta::days(1) + TimeDelta::days(DELETION_GRACE_DAYS));
        assert!(extra.contains(&want), "{want} in {extra}");
        // the token restores the member once
        let token = extra.split("restoreToken").nth(1).unwrap();
        let token = token.split('"').nth(2).unwrap().to_owned();
        let a = h.accounts();
        assert_eq!(
            a.redeem_restore_token(&token).await.unwrap().as_deref(),
            Some("u1")
        );
        // a purged member gets no token
        let h = Harness::new();
        let mut m = member("u1", "a@x.io", "DELETED");
        m.deleted_at = Some(h.clock.now() - TimeDelta::days(40));
        m.purged_at = Some(h.clock.now() - TimeDelta::days(1));
        h.members.put(m);
        h.repo
            .identities
            .lock()
            .unwrap()
            .push(identity("u1", "EMAIL", "a@x.io", "a@x.io"));
        let e = h.cases.sign_in(&email("a@x.io"), &ctx).await.unwrap_err();
        assert_eq!(e.code(), "ACCOUNT_PENDING_DELETION");
    }

    #[tokio::test]
    async fn lost_race() {
        let Some(h) = Harness::with_db() else {
            return;
        };
        let ctx = sign_in_ctx("d1");
        // the other sign-in wins: its member and identity exist on the second pass
        h.members.conflicts.store(1, Ordering::SeqCst);
        *h.members.winner.lock().unwrap() = Some(member("u9", "a@x.io", "ONBOARDING"));
        h.repo
            .identities
            .lock()
            .unwrap()
            .push(identity("u9", "EMAIL", "a@x.io", "a@x.io"));
        let p = h.cases.sign_in(&email("a@x.io"), &ctx).await.unwrap();
        assert_eq!(p.user.id, "u9");
        assert!(!p.is_new_user);
        assert_eq!(h.members.creates.load(Ordering::SeqCst), 1);
        // two lost races in a row: IDENTITY_IN_USE
        let h = Harness::with_db().unwrap();
        h.members.conflicts.store(2, Ordering::SeqCst);
        let e = h.cases.sign_in(&email("c@x.io"), &ctx).await.unwrap_err();
        assert_eq!((e.status(), e.code()), (409, "IDENTITY_IN_USE"));
        assert_eq!(h.members.creates.load(Ordering::SeqCst), 2);
    }
}
