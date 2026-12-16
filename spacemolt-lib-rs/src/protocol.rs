//! WebSocket v2 frame envelopes.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InboundFrame {
    pub tool: String,
    pub action: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payload: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResultFrame {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    pub payload: ResultPayload,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResultPayload {
    pub result: Value,
    #[serde(rename = "structuredContent", skip_serializing_if = "Option::is_none")]
    pub structured_content: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingAck {
    pub pending: bool,
    pub command: String,
    pub message: String,
}

pub type MutationAck = PendingAck;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionResultFrame {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    pub payload: ActionResultPayload,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionResultPayload {
    pub command: String,
    pub tick: u64,
    pub result: StateDelta,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_docked: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_undocked: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionErrorFrame {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    pub payload: ActionErrorPayload,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionErrorPayload {
    pub command: String,
    pub tick: u64,
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErrorFrame {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    pub payload: ErrorPayload,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErrorPayload {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_command: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WelcomeFrame {
    pub payload: WelcomePayload,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WelcomePayload {
    pub version: String,
    pub release_date: String,
    pub release_notes: Vec<String>,
    pub tick_rate: u64,
    pub current_tick: u64,
    pub server_time: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub motd: Option<String>,
    pub game_info: String,
    pub website: String,
    pub help_text: String,
    pub terms: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoggedInFrame {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    pub payload: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegisteredFrame {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    pub payload: RegisteredPayload,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegisteredPayload {
    pub password: String,
    pub player_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawFrame {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payload: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum OutboundFrame {
    #[serde(rename = "result")]
    Result(ResultFrame),
    #[serde(rename = "action_result")]
    ActionResult(ActionResultFrame),
    #[serde(rename = "action_error")]
    ActionError(ActionErrorFrame),
    #[serde(rename = "error")]
    Error(ErrorFrame),
    #[serde(rename = "welcome")]
    Welcome(WelcomeFrame),
    #[serde(rename = "logged_in")]
    LoggedIn(LoggedInFrame),
    #[serde(rename = "registered")]
    Registered(RegisteredFrame),
    #[serde(untagged)]
    Notification(RawFrame),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StateSection { Player, Ship, Modules, Cargo, Location, Missions, Queue, Skills }

impl StateSection {
    pub const ALL: [Self; 8] = [
        Self::Player, Self::Ship, Self::Modules, Self::Cargo,
        Self::Location, Self::Missions, Self::Queue, Self::Skills,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Player => "player",
            Self::Ship => "ship",
            Self::Modules => "modules",
            Self::Cargo => "cargo",
            Self::Location => "location",
            Self::Missions => "missions",
            Self::Queue => "queue",
            Self::Skills => "skills",
        }
    }
}

pub type GameState = Value;
pub type StateDelta = Value;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueryResult {
    pub result: Value,
    #[serde(rename = "structuredContent", skip_serializing_if = "Option::is_none")]
    pub structured_content: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MutationResult {
    pub command: String,
    pub tick: u64,
    pub delta: StateDelta,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_docked: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_undocked: bool,
}
