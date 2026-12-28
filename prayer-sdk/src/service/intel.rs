//! Authorization is session-local. A faction id alone is never a capability.
use super::*;
use crate::intel::{Charts, FactionIntel, PAGE_SIZE};
use spacemolt_lib_rs::account::{IntelGrant, PlayerIdentityVersion};
use spacemolt_lib_rs::commands::SpacemoltIntelQueryIntelParams;
use spacemolt_lib_rs::schema::{FactionFacilityPresence, FactionInfoResponse};

#[derive(PartialEq, Eq)]
struct Identity {
    version: PlayerIdentityVersion,
    player: String,
    faction: String,
    rank: Option<String>,
}

#[derive(PartialEq, Eq)]
struct Scope {
    identity: Identity,
    facilities: BTreeSet<(String, String)>,
}

fn active_intel(f: &FactionFacilityPresence) -> bool {
    f.active
        && f.under_construction != Some(true)
        && !f.facility_id.trim().is_empty()
        // Use the advertised service. Terminal and Center are display names.
        && matches!(f.faction_service.as_deref(), Some("intel" | "faction_intel"))
}

fn identity(session: &SessionHandle, account: &Account) -> Option<Identity> {
    let player = &session.actor.observed.player;
    let id = session.bot_id.as_ref()?.as_str();
    let faction = player.faction_id.as_deref()?;
    let (live, version) = account.shared_authenticated_player()?;
    (session.has_state
        && session.spacemolt_account.as_ref()?.same_handle(account)
        && !id.is_empty()
        && !faction.is_empty()
        && player.id.as_deref() == Some(id)
        && live.id.as_deref() == Some(id)
        && live.faction_id.as_deref() == Some(faction)
        && live.faction_rank == player.faction_rank)
        .then(|| Identity {
            version,
            player: id.to_owned(),
            faction: faction.to_owned(),
            rank: live.faction_rank.clone(),
        })
}

struct Access {
    scope: Arc<Scope>,
    grant: IntelGrant,
}

#[derive(Default)]
pub(super) struct PilotIntel {
    access: Option<Access>,
    charts: Charts,
    next: Option<Instant>,
    lane: Arc<Mutex<()>>,
}

impl SessionHandle {
    pub(super) fn replace_observed(&mut self, state: Arc<BotState>) {
        let old = &self.actor.observed.player;
        let new = &state.player;
        if old.id != new.id
            || old.faction_id != new.faction_id
            || old.faction_rank != new.faction_rank
        {
            self.intel = PilotIntel::default();
        }
        self.actor.observed = state;
    }

    pub(super) fn observe_intel_access(
        &mut self,
        account: &Account,
        requested: Option<PlayerIdentityVersion>,
        info: Option<&FactionInfoResponse>,
    ) {
        let scope = info.and_then(|info| {
            let identity = identity(self, account)?;
            if requested? != identity.version {
                return None;
            }
            let facilities: BTreeSet<_> = info
                .facilities
                .iter()
                .filter(|f| active_intel(f))
                .map(|f| (f.facility_id.clone(), f.type_.clone()))
                .collect();
            (info.is_member && info.id == identity.faction && !facilities.is_empty()).then_some(
                Scope {
                    identity,
                    facilities,
                },
            )
        });
        let until = Instant::now() + IDLE_SESSION_REFRESH_INTERVAL * 3;
        if let (Some(new), Some(old)) = (&scope, &mut self.intel.access) {
            if new == old.scope.as_ref() && old.grant.renew(until) {
                return;
            }
        }
        // Replacing the owner revokes outstanding pages even if their result
        // handlers still hold the old scope for comparison.
        self.intel = PilotIntel {
            access: scope.map(|scope| Access {
                scope: Arc::new(scope),
                grant: IntelGrant::new(until),
            }),
            ..Default::default()
        };
    }

    #[cfg(test)]
    pub(super) fn expire_intel_access(&mut self) {
        self.intel.access.as_mut().unwrap().grant.revoke();
    }

    #[cfg(test)]
    pub(super) fn set_intel_deadline(&mut self, until: Instant) {
        assert!(self.intel.access.as_mut().unwrap().grant.renew(until));
    }

    fn intel_scope(&mut self) -> Option<Arc<Scope>> {
        let Access { scope, grant } = self.intel.access.as_ref()?;
        let valid = grant.is_current()
            && self
                .spacemolt_account
                .as_ref()
                .and_then(|a| identity(self, a))
                .is_some_and(|now| now == scope.identity);
        if !valid {
            self.intel = PilotIntel::default();
            return None;
        }
        Some(scope.clone())
    }
}

impl RuntimeService {
    // Bound work across the whole service, independently of the size of the
    // roster. A slow page must not block actor updates or idle hydration.
    pub(super) async fn run_intel_refresh(&self) {
        let mut last = Uuid::nil();
        let mut timer = tokio::time::interval(Duration::from_secs(2));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = self.shutdown_requested() => return,
                _ = timer.tick() => {}
            }
            let mut ids: Vec<_> = self.sessions.read().keys().copied().collect();
            ids.sort_unstable_by_key(|id| (*id <= last, *id));
            for id in ids {
                if self.refresh_intel_page(id).await.unwrap_or(false) {
                    last = id;
                    break;
                }
            }
        }
    }

    pub(super) async fn refresh_intel_page(&self, id: Uuid) -> Result<bool, SdkError> {
        let handle = self.get_session(id).await?;
        let (account, grant, query, _permit) = {
            let Ok(mut session) = handle.try_lock() else {
                return Ok(false);
            };
            let Some(grant) = session.intel_scope() else {
                return Ok(false);
            };
            if session.intel.next.is_some_and(|at| at > Instant::now()) {
                return Ok(false);
            }
            let Ok(permit) = session.intel.lane.clone().try_lock_owned() else {
                return Ok(false);
            };
            let account = session
                .spacemolt_account
                .clone()
                .ok_or(SdkError::SessionNotFound)?;
            let offset = session.intel.charts.offset;
            let query = account.query_intel_page_once(
                grant.identity.version,
                &session
                    .intel
                    .access
                    .as_ref()
                    .expect("validated scope")
                    .grant,
                SpacemoltIntelQueryIntelParams {
                    limit: Some(PAGE_SIZE),
                    offset: Some(offset),
                    source_faction_id: None,
                    poi_type: None,
                    resource_type: None,
                    system_id: None,
                    system_name: None,
                },
            );
            (account, grant, query, permit)
        };
        // Do not keep the grant owner alive while the writer is blocked.
        drop(handle);
        let result = tokio::time::timeout(Duration::from_secs(3), query).await;
        let handle = self.get_session(id).await?;
        let mut session = handle.lock().await;
        if !session
            .intel_scope()
            .is_some_and(|now| Arc::ptr_eq(&now, &grant))
            || !session
                .spacemolt_account
                .as_ref()
                .is_some_and(|now| now.same_handle(&account))
        {
            return Ok(true);
        }
        let page = result
            .ok()
            .and_then(Result::ok)
            .and_then(|r| r.into_typed().ok());
        if !page.is_some_and(|page| session.intel.charts.ingest(page)) {
            session.intel = PilotIntel::default();
            debug!(%id, "discarded unavailable or inconsistent intel page");
            return Ok(true);
        }
        session.intel.next = Some(
            Instant::now()
                + if session.intel.charts.offset == 0 {
                    Duration::from_secs(60)
                } else {
                    IDLE_SESSION_REFRESH_INTERVAL
                },
        );
        Ok(true)
    }

    pub async fn faction_intel(
        &self,
        id: Uuid,
        bot: &str,
    ) -> Result<Option<FactionIntel>, SdkError> {
        let handle = self.get_session(id).await?;
        let mut session = handle.lock().await;
        let Some(scope) = session.intel_scope() else {
            return Ok(None);
        };
        if scope.identity.player != bot || session.intel.charts.level == 0 {
            return Ok(None);
        }
        let direct = self.knowledge_state.read().galaxy.clone();
        Ok(Some(session.intel.charts.project(
            scope.identity.player.clone(),
            scope.identity.faction.clone(),
            &direct,
        )))
    }
}
