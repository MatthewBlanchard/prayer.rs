//! Agent, social, and consolidated chat projections.

use super::super::*;
use prayer_state::{ChatMessageData, FactionMemberData, FactionRoleData, FactionSnapshotData};

const MAX_CHAT_MESSAGES_PER_SESSION: usize = 50;

impl RuntimeService {
    pub async fn refresh_faction_knowledge(&self, id: Uuid) -> Result<(), SdkError> {
        let key = id.to_string();
        if self.knowledge_metadata.read().faction_fetched_at_by_session.get(&key).is_some_and(|t| t.elapsed() < IDLE_SESSION_REFRESH_INTERVAL) {
            return Ok(());
        }
        let account = self.spacemolt_account(id).await?;
        let requested = account.authenticated_player().map(|(_, v)| v);
        let response = match requested {
            Some(v) => account.own_faction_info_once(v).await.map_err(SdkError::from).and_then(|r| r.into_typed().map_err(SdkError::from)),
            None => Err(SdkError::BadRequest("faction refresh requires an authenticated player".into())),
        };
        self.get_session(id).await?.lock().await.observe_intel_access(&account, requested, response.as_ref().ok());
        let r = response?;
        let faction = FactionSnapshotData {
            id: r.id, name: r.name, tag: r.tag, leader_id: r.leader_id, leader_username: r.leader_username,
            member_count: r.member_count, treasury: r.treasury, is_member: r.is_member,
            description: if r.description.is_empty() { r.charter } else { r.description },
            primary_color: r.primary_color, secondary_color: r.secondary_color,
            members: r.members.into_iter().map(|m| FactionMemberData { player_id: m.player_id, username: m.username, role: m.role, online: m.is_online }).collect(),
            roles: r.roles.into_iter().map(|r| FactionRoleData { name: r.name, priority: r.priority }).collect(),
        };
        self.knowledge_metadata.write().faction_fetched_at_by_session.insert(key.clone(), Instant::now());
        let changed = if self.knowledge_state.read().faction_by_session.get(&key).map(Arc::as_ref) != Some(&faction) {
            let mut k = self.knowledge_state.write();
            if k.faction_by_session.get(&key).map(Arc::as_ref) != Some(&faction) {
                Arc::make_mut(&mut k.faction_by_session).insert(key, Arc::new(faction));
                k.knowledge_version = k.knowledge_version.saturating_add(1);
                true
            } else {
                false
            }
        } else {
            false
        };
        if changed {
            self.knowledge_persistence.publish_shared(self.knowledge_state.snapshot(), "after faction refresh");
        }
        Ok(())
    }

    /// Refresh the bounded public chat cache for one managed session.
    pub async fn refresh_chat_knowledge(&self, id: Uuid) -> Result<(), SdkError> {
        let key = id.to_string();
        if self.knowledge_metadata.read().chat_fetched_at_by_session.get(&key).is_some_and(|t| t.elapsed() < IDLE_SESSION_REFRESH_INTERVAL) {
            return Ok(());
        }
        let account = self.spacemolt_account(id).await?;
        let (mut by_id, mut any_ok) = (HashMap::new(), false);
        for channel in ["system", "local", "faction", "emergency"] {
            let params = SpacemoltSocialGetChatHistoryParams { after: None, before: None, limit: Some(50), target_id: None, target: channel.into() };
            match account.commands().spacemolt_social().get_chat_history(params).await.map_err(SdkError::from).and_then(|r| r.into_typed().map_err(SdkError::from)) {
                Ok(resp) => {
                    any_ok = true;
                    for m in resp.messages {
                        by_id.entry(m.id.clone()).or_insert(ChatMessageData {
                            id: m.id, channel: m.channel, sender_id: m.sender_id, sender: m.sender, content: m.content,
                            timestamp_utc: m.timestamp_utc, system_id: m.system_id, poi_id: m.poi_id,
                            faction_id: m.faction_id, target_id: m.target_id, target_name: m.target_name, empire_official: m.empire_official,
                        });
                    }
                }
                Err(error) => debug!(%id, channel, %error, "chat history refresh failed"),
            }
        }
        if !any_ok { return Ok(()); }
        let mut messages: Vec<_> = by_id.into_values().collect();
        messages.sort_by(|a, b| b.timestamp_utc.cmp(&a.timestamp_utc).then_with(|| b.id.cmp(&a.id)));
        messages.truncate(MAX_CHAT_MESSAGES_PER_SESSION);
        self.knowledge_metadata.write().chat_fetched_at_by_session.insert(key.clone(), Instant::now());
        if self.knowledge_state.read().chat_messages_by_session.get(&key).map(Arc::as_ref) != Some(&messages) {
            let mut k = self.knowledge_state.write();
            if k.chat_messages_by_session.get(&key).map(Arc::as_ref) != Some(&messages) {
                Arc::make_mut(&mut k.chat_messages_by_session).insert(key, Arc::new(messages));
                k.knowledge_version = k.knowledge_version.saturating_add(1);
            }
        }
        Ok(())
    }

    pub async fn refresh_managed_players_knowledge(&self) {
        let entries: Vec<_> = self.sessions.read().values().cloned().collect();
        let mut values: Vec<String> = Vec::new();
        for handle in entries {
            let s = handle.lock().await;
            for v in [s.actor.observed.player.id.as_deref(), s.actor.observed.player.username.as_deref()].into_iter().flatten() {
                let t = v.trim();
                if !t.is_empty() && !values.iter().any(|e| e.eq_ignore_ascii_case(t)) { values.push(t.into()); }
            }
        }
        values.sort_by_key(|v| v.to_ascii_lowercase());
        if self.knowledge_state.read().managed_players != values {
            let mut k = self.knowledge_state.write();
            if k.managed_players != values {
                k.managed_players = values;
                k.knowledge_version = k.knowledge_version.saturating_add(1);
            }
        }
    }
}
