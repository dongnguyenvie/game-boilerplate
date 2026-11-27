//! Job names of the auth module (`<module>.<job-kebab>`) and their payloads.

use rb_kernel_core::enums::Locale;
use serde::{Deserialize, Serialize};

/// `auth.otp-mail`: mails the code of an email challenge.
pub const OTP_MAIL: &str = "auth.otp-mail";

/// The payload of `auth.otp-mail`: the challenge id and the language of the mail. The address is
/// the challenge's subject and the code waits in the cache beside the challenge, so neither sits in
/// the job store.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OtpMailPayload {
    pub challenge_id: String,
    pub locale: Locale,
}
