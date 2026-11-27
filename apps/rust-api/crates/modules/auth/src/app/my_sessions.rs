use chrono::{DateTime, Utc};
use rb_kernel_core::AppError;

use super::UseCases;

/// One signed-in device of the member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberSession {
    pub id: String,
    pub device_id: String,
    pub device_name: Option<String>,
    pub platform: String,
    pub last_used_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub is_current: bool,
}

impl UseCases {
    /// The member's live sessions, most recently used first, the caller's marked current.
    pub async fn my_sessions(
        &self,
        user_id: &str,
        current_session_id: &str,
    ) -> Result<Vec<MemberSession>, AppError> {
        let rows = self
            .repo
            .list_active_sessions(self.db.conn(), user_id, self.clock.now())
            .await?;
        Ok(rows
            .into_iter()
            .map(|r| MemberSession {
                is_current: r.id == current_session_id,
                id: r.id,
                device_id: r.device_id,
                device_name: r.device_name,
                platform: r.platform,
                last_used_at: r.last_used_at,
                created_at: r.created_at,
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::Harness;
    use crate::domain::Session;
    use chrono::Duration;

    fn session(h: &Harness, id: &str, user: &str, used_ago_min: i64) -> Session {
        let now = h.clock.0.lock().unwrap().to_owned();
        Session {
            id: id.into(),
            user_id: user.into(),
            device_id: format!("d-{id}"),
            device_name: None,
            platform: "ios".into(),
            app_version: None,
            refresh_token_hash: id.into(),
            previous_refresh_token_hash: None,
            expires_at: now + Duration::days(1),
            last_used_at: now - Duration::minutes(used_ago_min),
            revoked_at: None,
            ip: None,
            user_agent: None,
            created_at: now,
            updated_at: now,
        }
    }

    #[tokio::test]
    async fn my_sessions_rules() {
        let h = Harness::new();
        {
            let mut v = h.repo.sessions.lock().unwrap();
            v.push(session(&h, "s1", "u1", 10));
            v.push(session(&h, "s2", "u1", 1));
            v.push(session(&h, "s3", "u2", 0));
            let mut revoked = session(&h, "s4", "u1", 0);
            revoked.revoked_at = Some(revoked.created_at);
            v.push(revoked);
        }
        let got = h.cases.my_sessions("u1", "s1").await.unwrap();
        let ids: Vec<_> = got.iter().map(|s| (s.id.as_str(), s.is_current)).collect();
        assert_eq!(ids, vec![("s2", false), ("s1", true)]);
        let none = h.cases.my_sessions("u1", "other").await.unwrap();
        assert!(none.iter().all(|s| !s.is_current));
    }
}
