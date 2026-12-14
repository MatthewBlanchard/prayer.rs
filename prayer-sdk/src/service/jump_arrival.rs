//! A jump may settle while the process is stopping. It is a substep of
//! navigation, not a receipt for the destination or the remaining actions.
use super::*;
use prayer_actions::{Action, ActionOrigin, GoTarget};
use prayer_runtime::engine::ActiveCommandState;
use prayer_scheduler::QueueOwner;
use serde_json::{json, Value};
use spacemolt_lib_rs::schema::{JumpResponse, JumpResponseAction, V2GameState};

#[derive(PartialEq, Debug)]
pub(in super::super) struct Arrival {
    request: Uuid,
    run: String,
    player: String,
    ship: String,
    system: String,
    poi: String,
}

fn stationary(loc: &Value) -> bool {
    loc["docked_at"].is_null()
        && loc.get("in_transit").is_none_or(|v| v == false)
        && loc.as_object().is_some_and(|fields| {
            fields
                .iter()
                .all(|(key, v)| !key.starts_with("transit_") || v.is_null())
        })
}

impl Arrival {
    fn from_receipt(d: &Dispatch, frame: &spacemolt_lib_rs::protocol::RawFrame) -> Option<Self> {
        let p = frame.payload.as_ref()?;
        let r = p.get("result")?;
        let location = r.get("location")?;
        let details = r.get("details")?;
        let jump: JumpResponse = serde_json::from_value(details.clone()).ok()?;
        let poi = jump.poi.as_ref()?;
        let ship = d.ship_id.as_ref()?;
        let player = d.player_id.as_ref()?;
        if d.operation != "spacemolt/jump"
            || d.base_id.is_some()
            || d.interrupt
            || frame.kind != "action_result"
            || frame.request_id.as_deref()? != d.request_id.to_string()
            || p.as_object()?.len() != 3
            || p["command"] != "jump"
            || p["tick"].as_u64().is_none()
            || !matches!(jump.action, JumpResponseAction::Jumped)
            || [ship, player, poi, &jump.system_id, &jump.from_system]
                .iter()
                .any(|s| s.trim().is_empty())
            || jump.auto_docked == Some(true)
            || jump.auto_undocked == Some(true)
            || d.arguments.as_ref()? != &json!({"id":jump.system_id})
            || r.as_object()?.keys().any(|k| {
                !matches!(
                    k.as_str(),
                    "details" | "location" | "ship" | "queue" | "missions"
                )
            })
            || r["queue"] != json!({"has_pending":false})
            || r["ship"]["id"] != *ship
            || location["system_id"] != jump.system_id
            || location["poi_id"] != *poi
            || !stationary(location)
            || [details, location, &r["ship"]].iter().any(|section| {
                [
                    "error",
                    "errors",
                    "code",
                    "pending",
                    "pending_command",
                    "status",
                    "success",
                    "isError",
                    "is_error",
                    "ok",
                ]
                .iter()
                .any(|k| section.get(k).is_some())
            })
        {
            return None;
        }
        Some(Self {
            request: d.request_id,
            run: queue_owner_run_id(&d.claim.as_ref()?.owner).0,
            player: player.clone(),
            ship: ship.clone(),
            system: jump.system_id,
            poi: poi.clone(),
        })
    }

    pub(super) fn observed(&self, status: &V2GameState) -> bool {
        status.player.as_ref().is_some_and(|p| p.id == self.player)
            && status.ship.as_ref().is_some_and(|s| s.id == self.ship)
            && status.queue.as_ref().is_some_and(|q| !q.has_pending)
            && status.location.as_ref().is_some_and(|l| {
                l.system_id == self.system && l.poi_id == self.poi && stationary(&json!(l))
            })
    }

    pub(super) fn projected(&self, s: &SessionHandle) -> bool {
        let b = &s.actor.observed;
        s.has_state
            && b.player.id.as_deref() == Some(&self.player)
            && b.ship.id.as_deref() == Some(&self.ship)
            && b.location.system_id.as_deref() == Some(&self.system)
            && b.location.poi_id.as_deref() == Some(&self.poi)
            && stationary(&json!(b.location))
    }
}

impl SessionStore {
    pub(in super::super) fn arrived_jump(&self, id: Uuid, s: &SessionHandle) -> Option<Arrival> {
        let d = s.hold.as_ref()?;
        let claim = d.claim.as_ref()?;
        let QueueOwner::Manual { run_id } = &claim.owner else {
            return None;
        };
        let ActionOrigin::Manual { run_id: origin } = &d.action.origin else {
            return None;
        };
        let Action::Go {
            destination:
                GoTarget::Poi(target) | GoTarget::System(target) | GoTarget::Identifier(target),
        } = &d.action.action
        else {
            return None;
        };
        let ActiveCommandState::Go(go) = s.engine.active_command_state()? else {
            return None;
        };
        let q = s.engine.scheduler_snapshot();
        let running = q.running?;
        let continuation = running.continuation.as_ref()?;
        let run = s.engine.action_run(run_id)?;
        let index = d.index?;
        if s.dispatch.is_some()
            || s.pending_write.is_some()
            || s.script_key.is_some()
            || run.outcome.is_some()
            || origin != run_id
            || run.run_id != *run_id
            || q.claim.as_ref() != Some(claim)
            || s.engine.normal_lane_claim().as_ref() != Some(claim)
            || q.halted
            || q.interrupt.is_some()
            || !q.interrupt_pending.is_empty()
            || running.paused
            || running.envelope != d.action
            || continuation.schema_version != 1
            || continuation.executor != "prayer-runtime"
            || continuation.state != json!(ActiveCommandState::Go(go.clone()))
            || run.actions.get(index) != Some(&d.action)
            || run.actions.get(index + 1..)? != q.pending
            || go.target != *target
            || !go.did_move
            || go.resolved_system.is_none()
            || d.player_id.as_deref()? != s.bot_id.as_ref()?.as_str()
        {
            return None;
        }
        let arrival = Arrival::from_receipt(d, &self.proof(id, d).ok()??)?;
        for kind in ["last", "refused", "confirmed"] {
            if self.read::<Value>(id, kind, &arrival.run).ok()?.is_some() {
                return None;
            }
        }
        let pending = self.read::<Value>(id, "uncertain", &arrival.run).ok()?;
        let settled = self
            .read::<Value>(id, "jump-step", &d.request_id.to_string())
            .ok()?;
        let expected = serde_json::to_value(d).ok()?;
        if pending.is_none() && settled.is_none()
            || pending.iter().chain(&settled).any(|x| x != &expected)
        {
            return None;
        }
        Some(arrival)
    }

    // Retire only the prior hop's uncertainty. Preserve the dispatch under
    // its request ID so another hop can use the original run's hold slot.
    // An interruption at either boundary leaves a recoverable held lane.
    pub(super) fn finish_jump(
        &self,
        id: Uuid,
        s: &mut SessionHandle,
        arrival: &Arrival,
    ) -> Result<(), SdkError> {
        let d = s
            .hold
            .as_ref()
            .ok_or_else(|| checkpoint_error("missing jump"))?;
        self.archive(id, "jump-step", &arrival.request.to_string(), d)?;
        let path = self.archive_path(id, "uncertain", &arrival.run);
        if path.try_exists().map_err(checkpoint_error)? {
            fs::remove_file(&path).map_err(checkpoint_error)?;
            #[cfg(unix)]
            fs::File::open(path.parent().unwrap())
                .and_then(|dir| dir.sync_all())
                .map_err(checkpoint_error)?;
        }
        let held = s.hold.take();
        if let Err(e) = self.commit(id, s) {
            s.hold = held;
            return Err(e);
        }
        Ok(())
    }
}
