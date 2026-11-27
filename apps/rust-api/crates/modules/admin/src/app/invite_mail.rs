//! The invitation mail of a new staff account (template `admin-invite`).

use rb_infra_mailer::Data;
use rb_kernel_core::AppError;

use super::UseCases;

/// The props of the `admin-invite` template: the sign-in link is the admin console of the web app.
fn invite_data(role: &str, temporary_password: &str, web_url: &str) -> Data {
    let mut data = Data::new();
    data.insert("role".into(), role.into());
    data.insert("temporaryPassword".into(), temporary_password.into());
    data.insert(
        "signInUrl".into(),
        format!("{}/admin", web_url.trim_end_matches('/')).into(),
    );
    data
}

impl UseCases {
    /// Mails the temporary password to the invitee. Locale left out: the template renders English.
    pub(super) async fn send_invite(
        &self,
        to: &str,
        role: &str,
        temporary_password: &str,
    ) -> Result<(), AppError> {
        let data = invite_data(role, temporary_password, &self.web_url);
        self.mail
            .send("admin-invite", to, &data)
            .await
            .map_err(AppError::internal)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::invite_data;

    #[test]
    fn invite_mail_data() {
        let d = invite_data("moderator", "Tmp-Pass-123", "https://app.example.com");
        assert_eq!(d.len(), 3);
        assert_eq!(d["role"], json!("moderator"));
        assert_eq!(d["temporaryPassword"], json!("Tmp-Pass-123"));
        assert_eq!(d["signInUrl"], json!("https://app.example.com/admin"));
        // A trailing slash on PUBLIC_WEB_URL does not double up.
        let d = invite_data("admin", "x", "https://app.example.com/");
        assert_eq!(d["signInUrl"], json!("https://app.example.com/admin"));
    }
}
