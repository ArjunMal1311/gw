//! `GET /_gw/status[?service=NAME]`: every key of every service, whether it is resting,
//! why, until when, and how much it was used today. `gw status` and `gw why` read it.
//! Keys appear as their last 4 characters and id only.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Query, State};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use gw_core::error::GatewayError;
use gw_core::policy::{day_id, next_reset};
use gw_core::service::FailureReason;
use serde::{Deserialize, Serialize};

use crate::api_error::ApiError;
use crate::proxy::Gateway;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StatusReport {
    pub now: DateTime<Utc>,
    pub services: Vec<ServiceStatus>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServiceStatus {
    pub name: String,
    pub base_url: String,
    /// The service's current day (its own reset time and time zone).
    pub day: String,
    pub next_reset: DateTime<Utc>,
    pub keys: Vec<KeyStatus>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeyStatus {
    /// Last 4 characters.
    pub key: String,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Current rests; empty means ready.
    pub rests: Vec<Rest>,
    /// Calls today, by model (`-` when the service has no models).
    pub used_today: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rest {
    /// `None`: the whole key rests, for every model.
    pub resource: Option<String>,
    pub reason: FailureReason,
    pub since: DateTime<Utc>,
    pub until: DateTime<Utc>,
    pub seconds_left: u64,
}

#[derive(Deserialize)]
pub struct StatusQuery {
    service: Option<String>,
}

pub async fn handle(
    State(gateway): State<Arc<Gateway>>,
    Query(query): Query<StatusQuery>,
) -> Response {
    match report(&gateway, query.service.as_deref()).await {
        Ok(report) => Json(report).into_response(),
        Err(error) => ApiError(error).into_response(),
    }
}

pub async fn report(gateway: &Gateway, only: Option<&str>) -> Result<StatusReport, GatewayError> {
    if let Some(name) = only
        && gateway.service(name).is_none()
    {
        return Err(GatewayError::UnknownService(name.to_string()));
    }
    let now = gateway.clock.now();
    let mut services = Vec::new();
    for service in gateway.services() {
        if only.is_some_and(|name| name != service.name) {
            continue;
        }
        let reset = &service.config.daily_reset;
        let day = day_id(reset, now);
        let states = gateway
            .store
            .key_states(&service.name, &service.key_ids, &day, now)
            .await
            .map_err(|e| {
                tracing::error!(error = %e, "store error");
                GatewayError::StoreUnavailable
            })?;
        let keys = service
            .keys()
            .iter()
            .zip(states)
            .map(|(credential, state)| KeyStatus {
                key: credential.suffix().to_string(),
                id: state.key_id,
                label: credential.label.clone(),
                rests: state
                    .cooldowns
                    .into_iter()
                    .map(|c| Rest {
                        // Rounded up: a rest with 0.4s left is not over.
                        seconds_left: ((c.until - now).num_milliseconds().max(0) as u64)
                            .div_ceil(1000),
                        resource: c.resource,
                        reason: c.reason,
                        since: c.since,
                        until: c.until,
                    })
                    .collect(),
                used_today: state.used_today,
            })
            .collect();
        services.push(ServiceStatus {
            name: service.name.clone(),
            base_url: service.config.base_url.clone(),
            day,
            next_reset: next_reset(reset, now),
            keys,
        });
    }
    Ok(StatusReport { now, services })
}
