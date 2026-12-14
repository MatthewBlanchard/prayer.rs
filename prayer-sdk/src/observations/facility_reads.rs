//! One upstream query per observation. No projection or stale fallback.
use crate::{BotHandle, SdkError};
use serde::{Deserialize, Serialize};
use spacemolt_lib_rs::commands as sm;
use std::collections::HashMap;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Read {
    pub source: Source,
    pub facility_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    StationInfo,
    JobList,
    List,
    Owned,
    FactionOwned,
    GetBase,
    FactionInfo,
}

#[derive(Serialize)]
pub struct Observation {
    pub received_at_unix_ms: i64,
    #[serde(flatten)]
    pub data: Data,
}

#[derive(Serialize)]
#[serde(tag = "source", content = "value", rename_all = "snake_case")]
pub enum Data {
    StationInfo(Box<sm::StationConfigResponse>),
    JobList(sm::FacilityJobListResponse),
    List(Box<sm::FacilityListResponse>),
    Owned(Box<sm::FacilityOwnedResponse>),
    FactionOwned(Box<sm::FacilityFactionOwnedResponse>),
    GetBase {
        base_id: String,
        station: Fuel,
        faction: Fuel,
        services: Vec<String>,
        public_access: bool,
        service_access: HashMap<String, String>,
        category_modifiers: Vec<sm::StationCategoryModifier>,
    },
    FactionInfo {
        faction_id: String,
        treasury_credits: Option<i64>,
        fuel_bunkers: Vec<Bunker>,
        ally_facility_access: Option<bool>,
    },
}

#[derive(Serialize)]
pub struct Bunker {
    pub base_id: String,
    pub fuel: Fuel,
}

#[derive(Serialize)]
pub struct Fuel {
    pub balance: Option<i64>,
    pub capacity: Option<i64>,
    pub headroom: Option<i64>,
}

impl Fuel {
    fn new(balance: Option<i64>, capacity: Option<i64>) -> Self {
        let balance = balance.filter(|n| *n >= 0);
        let capacity = capacity.filter(|n| *n >= 0);
        let headroom = match (balance, capacity) {
            (Some(b), Some(c)) => Some((c - b).max(0)),
            _ => None,
        };
        Self {
            balance,
            capacity,
            headroom,
        }
    }
}

impl BotHandle {
    pub async fn facility_read(&self, request: Read) -> Result<Observation, SdkError> {
        match (&request.source, &request.facility_id) {
            (Source::JobList, Some(id)) if !id.is_empty() && id.trim() == id => (),
            (Source::JobList, _) | (_, Some(_)) => {
                return Err(SdkError::BadRequest(
                    "facility_id is required only for job_list".into(),
                ))
            }
            _ => (),
        }
        let account = self
            .inner
            .service
            .spacemolt_account(self.inner.id.into_uuid())
            .await?;
        let commands = account.commands();
        let facility = commands.spacemolt_facility();
        let invalid = || SdkError::Command("inconsistent facility read response".into());
        let data = match request.source {
            Source::StationInfo => {
                let info = facility.station_info().await?.into_typed()?;
                if info.action != "info" || info.base_id.trim().is_empty() {
                    return Err(invalid());
                }
                Data::StationInfo(Box::new(info))
            }
            Source::JobList => {
                let id = request.facility_id.ok_or_else(invalid)?;
                let jobs = facility
                    .job_list(sm::SpacemoltFacilityJobListParams {
                        facility_id: id.clone(),
                    })
                    .await?
                    .into_typed()?;
                if jobs.facility_id != id
                    || jobs.jobs.iter().any(|job| job.facility_id != id)
                    || jobs.total_jobs < 0
                    || jobs.jobs.len() as i64 != jobs.total_jobs.min(200)
                {
                    return Err(invalid());
                }
                Data::JobList(jobs)
            }
            Source::List => Data::List(Box::new(facility.list().await?.into_typed()?)),
            Source::Owned => Data::Owned(Box::new(facility.owned().await?.into_typed()?)),
            Source::FactionOwned => {
                Data::FactionOwned(Box::new(facility.faction_owned().await?.into_typed()?))
            }
            Source::GetBase => {
                let v = commands.spacemolt().get_base().await?.into_typed()?;
                if v.base.id.trim().is_empty() {
                    return Err(invalid());
                }
                Data::GetBase {
                    base_id: v.base.id,
                    station: Fuel::new(Some(v.base.fuel), Some(v.base.max_fuel)),
                    faction: Fuel::new(v.faction_fuel_reserve, v.faction_fuel_capacity),
                    services: v.services,
                    public_access: v.base.public_access,
                    service_access: v.base.service_access,
                    category_modifiers: v.category_modifiers,
                }
            }
            Source::FactionInfo => {
                let v = commands
                    .spacemolt_faction()
                    .info(None)
                    .await?
                    .into_typed()?;
                if !v.is_member || v.id.trim().is_empty() {
                    return Err(invalid());
                }
                Data::FactionInfo {
                    faction_id: v.id,
                    treasury_credits: v.treasury,
                    fuel_bunkers: v
                        .fuel_bunkers
                        .into_iter()
                        .map(|row| Bunker {
                            base_id: row.base_id,
                            fuel: Fuel::new(Some(row.fuel_reserve), Some(row.fuel_capacity)),
                        })
                        .collect(),
                    // Treaty-specific access cannot be inferred from alliance membership.
                    ally_facility_access: None,
                }
            }
        };
        Ok(Observation {
            received_at_unix_ms: chrono::Utc::now().timestamp_millis(),
            data,
        })
    }
}
