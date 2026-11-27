//! `phoneCountries`: `GET /v1/auth/phone-countries`, public.

use std::sync::Arc;

use axum::extract::State;
use rb_kernel_http::Json;
use serde::Serialize;
use utoipa::ToSchema;

use crate::app::UseCases;

// A country of the phone pickers.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PhoneCountry {
    code: String,
    dial_code: String,
}

// The countries of the phone pickers.
#[derive(Debug, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PhoneCountriesOutputBody {
    #[schema(required = true)]
    countries: Option<Vec<PhoneCountry>>,
}

#[utoipa::path(
    get,
    path = "/auth/phone-countries",
    operation_id = "phoneCountries",
    tag = "auth",
    summary = "Countries of the phone pickers",
    responses((status = 200, description = "OK", body = PhoneCountriesOutputBody))
)]
pub(super) async fn phone_countries(
    State(cases): State<Arc<UseCases>>,
) -> Json<PhoneCountriesOutputBody> {
    let countries = cases
        .phone_countries()
        .into_iter()
        .map(|c| PhoneCountry {
            code: c.code,
            dial_code: c.dial_code,
        })
        .collect();
    Json(PhoneCountriesOutputBody {
        countries: Some(countries),
    })
}
