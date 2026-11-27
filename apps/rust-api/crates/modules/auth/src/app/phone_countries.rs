//! The SMS countries: the phone pickers' list and the parse of a typed number,
//! on libphonenumber's metadata.

use phonenumber::Mode;
use phonenumber::country::Id;
use phonenumber::metadata::DATABASE;
use rb_kernel_core::AppError;
use rb_mod_auth_port::ParsedPhone;

use super::UseCases;
use crate::domain::{invalid_phone, phone_country_not_allowed};

/// A country the phone pickers offer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneCountry {
    /// ISO 3166-1 alpha-2.
    pub code: String,
    /// The calling code without `+`, e.g. `84`.
    pub dial_code: String,
}

impl UseCases {
    /// `SMS_ALLOWED_COUNTRIES` with their calling codes.
    pub fn phone_countries(&self) -> Vec<PhoneCountry> {
        self.allowed_countries()
            .iter()
            .map(|code| PhoneCountry {
                code: code.clone(),
                // An unknown region has country code 0.
                dial_code: DATABASE
                    .by_id(code.as_str())
                    .map_or(0, |m| m.country_code())
                    .to_string(),
            })
            .collect()
    }

    /// The allowed countries; empty config means `VN`.
    pub(crate) fn allowed_countries(&self) -> Vec<String> {
        if self.settings.allowed_countries.is_empty() {
            vec!["VN".to_owned()]
        } else {
            self.settings.allowed_countries.clone()
        }
    }

    /// Reads what the client typed; `country` is the picked country, used when the text has no `+`.
    /// A number that does not parse or is not valid is `INVALID_PHONE`, one of a country not
    /// allowed `PHONE_COUNTRY_NOT_ALLOWED`.
    pub fn parse_phone(&self, raw: &str, country: &str) -> Result<ParsedPhone, AppError> {
        let region: Option<Id> = country.to_uppercase().parse().ok();
        let num = phonenumber::parse(region, raw.trim()).map_err(|_| invalid_phone())?;
        if !phonenumber::is_valid(&num) {
            return Err(invalid_phone());
        }
        let Some(region) = num.metadata(&DATABASE).map(|m| m.id().to_owned()) else {
            return Err(invalid_phone());
        };
        if region.is_empty() || region == "ZZ" || region == "001" {
            return Err(invalid_phone());
        }
        if !self.allowed_countries().contains(&region) {
            return Err(phone_country_not_allowed());
        }
        let national = num.national().value().to_string();
        let head: String = national.chars().take(4).collect();
        Ok(ParsedPhone {
            e164: num.format().mode(Mode::E164).to_string(),
            prefix: format!("{}{head}", num.code().value()),
            country: region,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::Harness;
    use crate::app::{IdpSettings, PhoneCountry};

    fn with(countries: &[&str]) -> Harness {
        Harness::with(
            IdpSettings::default(),
            countries.iter().map(|c| (*c).to_owned()).collect(),
        )
    }

    #[tokio::test]
    async fn phone_countries_list() {
        let empty = with(&[]).cases.phone_countries();
        assert_eq!(
            empty,
            vec![PhoneCountry {
                code: "VN".into(),
                dial_code: "84".into()
            }]
        );
        let two = with(&["US", "VN"]).cases.phone_countries();
        assert_eq!(two[0].dial_code, "1");
        assert_eq!(two[1].dial_code, "84");
        assert_eq!(with(&["ZZ"]).cases.phone_countries()[0].dial_code, "0");
    }

    #[tokio::test]
    async fn parse_phone_parity() {
        let h = with(&[]);
        let local = h.cases.parse_phone("0912345678", "VN").unwrap();
        assert_eq!(local.e164, "+84912345678");
        assert_eq!(local.country, "VN");
        assert_eq!(local.prefix, "849123");
        let plus = h.cases.parse_phone(" +84 912 345 678 ", "").unwrap();
        assert_eq!(plus.e164, "+84912345678");
        assert_eq!(
            h.cases.parse_phone("12", "VN").unwrap_err().code(),
            "INVALID_PHONE"
        );
        assert_eq!(
            h.cases.parse_phone("abc", "VN").unwrap_err().code(),
            "INVALID_PHONE"
        );
        let us = h.cases.parse_phone("+14155552671", "").unwrap_err();
        assert_eq!(us.code(), "PHONE_COUNTRY_NOT_ALLOWED");
        assert!(with(&["US"]).cases.parse_phone("+14155552671", "").is_ok());
    }
}
