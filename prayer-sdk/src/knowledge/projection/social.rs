//! Agent, social, and consolidated chat projections.

use super::super::*;
use prayer_state::{ChatMessageData, FactionMemberData, FactionRoleData, FactionSnapshotData};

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
        let snapshot = {
            self.knowledge_metadata.write().faction_fetched_at_by_session.insert(key.clone(), Instant::now());
            let mut k = self.knowledge_state.write();
            (k.faction_by_session.get(&key) != Some(&faction)).then(|| {
                k.faction_by_session.insert(key, faction);
                k.knowledge_version = k.knowledge_version.saturating_add(1);
                k.clone()
            })
        };
        if let Some(s) = snapshot { self.knowledge_persistence.publish(s, "after faction refresh"); }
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
        let snapshot = {
            self.knowledge_metadata.write().chat_fetched_at_by_session.insert(key.clone(), Instant::now());
            let mut k = self.knowledge_state.write();
            (k.chat_messages_by_session.get(&key) != Some(&messages)).then(|| {
                k.chat_messages_by_session.insert(key, messages);
                k.knowledge_version = k.knowledge_version.saturating_add(1);
                k.clone()
            })
        };
        if let Some(s) = snapshot { self.knowledge_persistence.publish(s, "after chat history refresh"); }
        Ok(())
    }

    pub fn agent_sightings_snapshot(&self) -> Vec<AgentSightingData> {
        let k = self.knowledge_state.read();
        let mut sightings: Vec<_> = SocialLens::new(&k).sightings().cloned().collect();
        sightings.sort_by(|a, b| b.last_seen_unix.cmp(&a.last_seen_unix).then_with(|| a.contact.username.cmp(&b.contact.username)));
        sightings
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
        let snapshot = {
            let mut k = self.knowledge_state.write();
            (k.managed_players != values).then(|| {
                k.managed_players = values;
                k.knowledge_version = k.knowledge_version.saturating_add(1);
                k.clone()
            })
        };
        if let Some(s) = snapshot { self.knowledge_persistence.publish(s, "after managed player refresh"); }
    }

    pub async fn social_snapshot_response(&self) -> SocialResponse {
        let mut social = map_social_bots(self.agent_sightings_snapshot());
        let entries: Vec<_> = self.sessions.read().values().cloned().collect();
        let (now, mut keys) = (Utc::now(), HashSet::new());
        for handle in entries {
            let s = handle.lock().await;
            if !s.has_state { continue; }
            for bot in synthetic_social_bots_from_state(&s.actor.observed, &s.label, now) {
                let key = format!("{}:{}:{}", bot.actor_kind, bot.player_id.as_deref().unwrap_or(&bot.username), bot.last_seen_system);
                if keys.insert(key) { social.bots.push(bot); }
            }
        }
        social.bots.sort_by(|a, b| b.last_seen_utc.cmp(&a.last_seen_utc).then_with(|| a.username.cmp(&b.username)));
        social
    }

    pub async fn social_snapshot_response_for_session(&self, id: Uuid, chat_channels: &[String], chat_limit: i64) -> Result<SocialResponse, SdkError> {
        let mut social = self.social_snapshot_response().await;
        social.chat = Some(self.consolidated_chat_response(id, chat_channels, chat_limit, None).await?);
        Ok(social)
    }

    pub async fn consolidated_chat_response(&self, id: Uuid, channels: &[String], limit: i64, target_id: Option<String>) -> Result<GameChatResponse, SdkError> {
        let (default_system, default_poi) = {
            let h = self.get_session(id).await?;
            let s = h.lock().await;
            (s.actor.observed.location.system_id.clone().filter(|v| !v.is_empty()), s.actor.observed.location.poi_id.clone().filter(|v| !v.is_empty()))
        };
        let (mut by_id, mut summaries) = (HashMap::<String, GameChatMessageDto>::new(), Vec::new());
        for channel in channels {
            let params = SpacemoltSocialGetChatHistoryParams {
                after: None, before: None, limit: Some(limit), target: channel.clone(),
                target_id: (channel == "private").then(|| target_id.as_ref().filter(|v| !v.trim().is_empty()).cloned()).flatten(),
            };
            let res = match self.spacemolt_account(id).await {
                Ok(a) => a.commands().spacemolt_social().get_chat_history(params).await.map_err(SdkError::from).and_then(|r| r.into_typed().map_err(SdkError::from)),
                Err(e) => Err(e),
            };
            match res {
                Ok(resp) => {
                    let count = resp.messages.len();
                    for raw in resp.messages {
                        let msg = normalize_chat_message(raw, default_system.as_deref(), default_poi.as_deref());
                        by_id.entry(msg.id.clone()).or_insert(msg);
                    }
                    summaries.push(GameChatChannelSummaryDto {
                        channel: resp.channel, message_count: count, total_count: usize::try_from(resp.total_count).ok(), has_more: resp.has_more, error: None,
                    });
                }
                Err(err) => summaries.push(GameChatChannelSummaryDto {
                    channel: channel.clone(), message_count: 0, total_count: None, has_more: false, error: Some(err.to_string()),
                }),
            }
        }
        let mut messages: Vec<_> = by_id.into_values().collect();
        messages.sort_by(|a, b| b.timestamp_utc.cmp(&a.timestamp_utc).then_with(|| b.id.cmp(&a.id)));
        let has_more = summaries.iter().any(|s| s.has_more);
        let total_count = messages.len();
        Ok(GameChatResponse { messages, channels: summaries, total_count, has_more })
    }
}
