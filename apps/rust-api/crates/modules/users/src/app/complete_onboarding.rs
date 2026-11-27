use chrono::{DateTime, Utc};
use rb_kernel_core::AppError;
use rb_kernel_core::enums::OnboardingStep;
use rb_kernel_db::Tx;
use rb_mod_users_port::Onboarded;
use serde_json::json;

use super::{Me, UseCases};
use crate::domain::{onboarding_incomplete_consent, onboarding_incomplete_step, onboarding_status};

impl UseCases {
    /// The name saved plus the current consent make the member ACTIVE; the
    /// `users.onboarded` event is published in the same transaction.
    pub async fn complete_onboarding(&self, user_id: &str) -> Result<Me, AppError> {
        let member = self.own_row(user_id).await?;
        if member.onboarding_completed_at.is_some() {
            return self.me(user_id).await;
        }
        let status = onboarding_status(&member);
        if status.next_step != OnboardingStep::Done {
            return Err(onboarding_incomplete_step(status.next_step));
        }
        if !self.consumers.consent.has_current_consent(user_id).await? {
            return Err(onboarding_incomplete_consent());
        }
        // Read the clock once per run.
        let now = self.clock.now();
        // `in_tx` cannot borrow `self` in its closure, so the transaction is driven here: commit
        // on success, roll back on any error (the dropped `Tx` rolls back too).
        let mut tx = self.db.begin().await?;
        let done = match self.complete_in(&mut tx, user_id, now).await {
            Ok(done) => done,
            Err(err) => {
                let _ = tx.rollback().await;
                return Err(err);
            }
        };
        tx.commit().await?;
        if done {
            let seconds = (now - member.created_at).num_milliseconds() as f64 / 1000.0;
            let mut props = serde_json::Map::new();
            props.insert(
                "seconds_since_sign_up".into(),
                json!(seconds.round().max(0.0) as i64),
            );
            self.analytics
                .capture(user_id, "onboarding_completed", props);
        }
        self.me(user_id).await
    }
}

impl UseCases {
    /// The writes of the transaction: the row, then the event.
    async fn complete_in(
        &self,
        tx: &mut Tx<'_>,
        user_id: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        let done = self
            .repo
            .complete_onboarding(tx.conn(), user_id, now)
            .await?;
        if done {
            let event = Onboarded {
                user_id: user_id.to_owned(),
            };
            self.publish_onboarded(tx, &event).await?;
        }
        Ok(done)
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::*;
    #[tokio::test]
    async fn complete_onboarding_refusals() {
        let h = Harness::new();
        let mut nameless = user("n1");
        nameless.first_name = None;
        nameless.onboarding_completed_at = None;
        nameless.status = "ONBOARDING".into();
        h.repo.put(nameless);
        let e = h.cases.complete_onboarding("n1").await.unwrap_err();
        assert_eq!(e.code(), rb_kernel_core::codes::ONBOARDING_INCOMPLETE);
        assert_eq!(e.extra().get("nextStep"), Some(&serde_json::json!("NAME")));

        let mut named = user("c1");
        named.onboarding_completed_at = None;
        named.status = "ONBOARDING".into();
        h.repo.put(named);
        h.consent
            .0
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let e = h.cases.complete_onboarding("c1").await.unwrap_err();
        assert_eq!(e.code(), rb_kernel_core::codes::ONBOARDING_INCOMPLETE);
        assert_eq!(
            e.extra().get("consentRequired"),
            Some(&serde_json::json!(true))
        );

        // already completed: answered as is, nothing checked again
        h.repo.put(user("done"));
        assert!(
            h.cases
                .complete_onboarding("done")
                .await
                .unwrap()
                .onboarding
                .completed
        );
    }

    #[tokio::test]
    async fn complete_onboarding_publishes() {
        use rb_mod_users_port::ONBOARDED;
        let Some((h, db)) = Harness::pg() else { return };
        let id =
            rb_kernel_testkit::seed_user_with(&db, &rb_kernel_testkit::email("onb"), "ONBOARDING")
                .await;
        rb_kernel_testkit::exec(
            &db,
            "UPDATE users SET first_name = 'Lan' WHERE id = $1::uuid",
            &[(&id).into()],
        )
        .await;
        let me = h.cases.complete_onboarding(&id).await.unwrap();
        assert!(me.onboarding.completed);
        let row = crate::infra::PgStore;
        let u = crate::app::Repository::find_user(&row, db.conn(), &id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(u.status, "ACTIVE");
        assert!(u.onboarding_completed_at.is_some());
        assert_eq!(outbox_count(&db, ONBOARDED, &id).await, 1);

        // Once: a second call answers as is and publishes nothing.
        h.cases.complete_onboarding(&id).await.unwrap();
        assert_eq!(outbox_count(&db, ONBOARDED, &id).await, 1);
    }
}
