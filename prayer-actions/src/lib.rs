//! Source-independent actions shared by Prayer producers and executors.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Current persisted action-envelope schema.
pub const ACTION_SCHEMA_VERSION: u32 = 6;

macro_rules! string_id {
    ($($name:ident),+ $(,)?) => {$(
        #[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
        #[serde(transparent)]
        pub struct $name(pub String);
        impl From<String> for $name { fn from(v: String) -> Self { Self(v) } }
        impl From<&str> for $name { fn from(v: &str) -> Self { Self(v.to_owned()) } }
    )+};
}
string_id!(ActionId, RunId, ItemId);

/// Exact listing terms authorized for a personal carrier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ShipmentAcceptance {
    pub shipment_id: String,
    pub package_id: String,
    pub origin_base_id: String,
    pub destination_base_id: String,
    pub shipper_id: String,
    pub shipper_kind: String,
    pub base_reward: i64,
    pub failure_debt: i64,
    pub requires_hazmat: bool,
    pub minimum_deadline_ticks: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ShipmentDelivery {
    pub shipment_id: String,
    pub package_id: String,
}

/// Queue one forward production run. Quantity and direction are fixed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FacilityJobAddRequest {
    pub facility_id: String,
    pub recipe_id: String,
    pub source: Option<String>,
    pub deliver_to: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TransferRequest {
    pub subject: TransferSubject,
    pub from: TransferEndpoint,
    pub to: TransferEndpoint,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TransferSubject {
    AllCargo,
    Credits { quantity: u64 },
    Item { id: ItemId, quantity: Option<u64> },
    Ship { id: String },
    Module { id: String },
    Items { items: Vec<TransferItem> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TransferItem {
    pub id: ItemId,
    pub quantity: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum TransferEndpoint {
    Cargo,
    Storage,
    Ship(String),
    Faction,
    FactionTag(String),
    Player(String),
    Space(Option<String>),
    Commission(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CraftRequest {
    pub recipe_id: String,
    pub quantity: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facility_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RecycleRequest {
    pub recipe_id: String,
    pub quantity: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facility_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CommissionShipRequest {
    pub ship_class: String,
    #[serde(default)]
    pub provide_materials: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BuyRequest {
    pub item: ItemId,
    pub quantity: u64,
    pub max_price: Option<u64>,
    pub place_order: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deliver_to: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SellRequest {
    pub item: Option<ItemId>,
    pub quantity: Option<u64>,
    pub min_price: Option<u64>,
    pub place_order: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SayRequest {
    pub content: String,
    pub channel: String,
    pub target: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ServiceTransferRequest {
    pub target: Option<String>,
    pub quantity: Option<u64>,
    pub item: Option<ItemId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TradeItem {
    pub item: ItemId,
    pub quantity: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TradeOfferRequest {
    pub target: String,
    pub offer_items: Vec<TradeItem>,
    pub offer_credits: Option<u64>,
    pub request_items: Vec<TradeItem>,
    pub request_credits: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FacilityUpgradeRequest {
    pub facility_id: String,
    pub facility_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FacilityAccessRequest {
    pub facility_id: String,
    pub access: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FacilityOutputPriceRequest {
    pub facility_id: String,
    pub item: ItemId,
    pub price: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FacilityNameRequest {
    pub facility_id: String,
    pub custom_name: String,
}

/// One exhaustive high-level Prayer operation.
///
/// This is the durable queue protocol. Every executable operation has a
/// dedicated variant; generic names and positional argument vectors are
/// intentionally confined to transient executor adapters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", content = "request", rename_all = "snake_case")]
pub enum Action {
    Halt,
    Wait { ticks: u64 },
    Travel { poi: String },
    Jump { system: String },
    JumpWormhole { poi: String },
    Dock,
    Undock,
    Mine { resource: Option<ItemId> },
    Transfer(TransferRequest),
    SetHome,
    Survey,
    InteractPoi,
    Attack { target_id: String },
    Scan { target: Option<String> },
    Cloak { enabled: bool },
    Hunt { target: String },
    PrepayTax { quantity: u64 },
    AcceptMission { mission_id: String },
    AbandonMission { mission_id: String },
    DeclineMission { template_id: String },
    CompleteMission { mission_id: String },
    LoadPassenger { destination: String },
    UnloadPassenger { name: String, target: Option<String> },
    Buy(BuyRequest),
    Sell(SellRequest),
    CancelBuy { item: ItemId },
    CancelSell { item: ItemId },
    FactionCreate { name: String, tag: String },
    FactionInvite { player: String },
    FactionAcceptInvite { faction: String },
    FactionKick { player: String },
    FactionSetRole { player: String, role: String },
    FoundStation { name: String, public_access: bool },
    FacilityBuild { facility_type: String },
    FactionFacilityBuild { facility_type: String },
    FacilityUpgrade(FacilityUpgradeRequest),
    FactionFacilityUpgrade(FacilityUpgradeRequest),
    FacilityDismantle { facility_id: String },
    FactionFacilityDismantle { facility_id: String },
    FacilityRepair { facility_id: String },
    FacilitySetAccess(FacilityAccessRequest),
    FacilitySetOutputPrice(FacilityOutputPriceRequest),
    FacilitySetName(FacilityNameRequest),
    UseItem { item: ItemId, quantity: u64 },
    Repair(ServiceTransferRequest),
    // Retain deserialization of old queues without advertising retired commands.
    #[schemars(skip)]
    RepairModule { module: String },
    Recycle(RecycleRequest),
    Refuel(ServiceTransferRequest),
    SelfDestruct,
    SwitchShip { ship: String },
    RenameShip { name: String },
    InstallMod { module: String },
    UninstallMod { module: String },
    BuyShip { listing: String },
    BuyListedShip { listing: String },
    CommissionShip(CommissionShipRequest),
    SellShip { ship: String },
    ScrapShip { ship: String },
    ListShipForSale { ship: String, price: u64 },
    RefitShip,
    CancelCommission { commission_id: String },
    SupplyCommission { commission_id: String, item: ItemId, quantity: u64 },
    CancelShipListing { listing_id: String },
    PlaceShipBuyOrder { ship_class: String, price: u64 },
    CancelShipBuyOrder { order_id: String },
    SellShipToOrder { order_id: String, ship_id: String },
    CancelOrder { order_id: String },
    ModifyOrder { order_id: String, price_each: u64 },
    Craft(CraftRequest),
    CancelCraftJob { job_id: String },
    SalvageWreck { wreck_id: String },
    TowWreck { wreck_id: String },
    ScrapWreck,
    SellWreck,
    ReleaseWreck,
    InsureShip {
        #[serde(skip_serializing_if = "Option::is_none")]
        ticks: Option<u64>,
    },
    PayBounty { empire_id: String },
    CitizenshipApply { empire_id: String },
    CitizenshipWithdraw { empire_id: String },
    CitizenshipRenounce { empire_id: String },
    TradeOffer(TradeOfferRequest),
    TradeAccept { trade_id: String },
    FactionLeave,
    FactionWithdrawInvite { player: String },
    // Retain deserialization of old queues without advertising retired commands.
    #[schemars(skip)]
    FactionProposeAlly { faction: String },
    #[schemars(skip)]
    FactionAcceptAlly { faction: String },
    #[schemars(skip)]
    FactionRemoveAlly { faction: String },
    #[schemars(skip)]
    FactionDeclareWar { faction: String, reason: Option<String> },
    #[schemars(skip)]
    FactionProposePeace { faction: String, message: Option<String> },
    #[schemars(skip)]
    FactionAcceptPeace { faction: String },
    #[schemars(skip)]
    FactionSetEnemy { faction: String },
    #[schemars(skip)]
    FactionRemoveEnemy { faction: String },
    FactionPrepayTax { quantity: u64 },
    FactionCancelMission { mission_id: String },
    Espionage,
    ScanPoi { poi_id: String },
    DistressSignal { distress_type: Option<String> },
    Say(SayRequest),
    AcceptShipment(ShipmentAcceptance),
    DeliverShipment(ShipmentDelivery),
    FacilityJobAdd(FacilityJobAddRequest),
}

impl Action {
    pub fn is_shipment(&self) -> bool {
        matches!(self, Self::AcceptShipment(_) | Self::DeliverShipment(_))
    }

    pub fn action_name(&self) -> &'static str {
        match self {
            Self::Halt => "halt",
            Self::Wait { .. } => "wait",
            Self::Travel { .. } => "travel",
            Self::Jump { .. } => "jump",
            Self::JumpWormhole { .. } => "jump_wormhole",
            Self::Dock => "dock",
            Self::Undock => "undock",
            Self::Mine { .. } => "mine",
            Self::Transfer(_) => "transfer",
            Self::SetHome => "set_home",
            Self::Survey => "survey",
            Self::InteractPoi => "interact_poi",
            Self::Attack { .. } => "attack",
            Self::Scan { .. } => "scan",
            Self::Cloak { .. } => "cloak",
            Self::Hunt { .. } => "hunt",
            Self::PrepayTax { .. } => "prepay_tax",
            Self::AcceptMission { .. } => "accept_mission",
            Self::AbandonMission { .. } => "abandon_mission",
            Self::DeclineMission { .. } => "decline_mission",
            Self::CompleteMission { .. } => "complete_mission",
            Self::LoadPassenger { .. } => "load_passenger",
            Self::UnloadPassenger { .. } => "unload_passenger",
            Self::Buy(_) => "buy",
            Self::Sell(_) => "sell",
            Self::CancelBuy { .. } => "cancel_buy",
            Self::CancelSell { .. } => "cancel_sell",
            Self::FactionCreate { .. } => "faction_create",
            Self::FactionInvite { .. } => "faction_invite",
            Self::FactionAcceptInvite { .. } => "faction_accept_invite",
            Self::FactionKick { .. } => "faction_kick",
            Self::FactionSetRole { .. } => "faction_set_role",
            Self::FoundStation { .. } => "found_station",
            Self::FacilityBuild { .. } => "facility_build",
            Self::FactionFacilityBuild { .. } => "faction_facility_build",
            Self::FacilityUpgrade(_) => "facility_upgrade",
            Self::FactionFacilityUpgrade(_) => "faction_facility_upgrade",
            Self::FacilityDismantle { .. } => "facility_dismantle",
            Self::FactionFacilityDismantle { .. } => "faction_facility_dismantle",
            Self::FacilityRepair { .. } => "facility_repair",
            Self::FacilitySetAccess(_) => "facility_set_access",
            Self::FacilitySetOutputPrice(_) => "facility_set_output_price",
            Self::FacilitySetName(_) => "facility_set_name",
            Self::UseItem { .. } => "use_item",
            Self::Repair(_) => "repair",
            Self::RepairModule { .. } => "repair_module",
            Self::Recycle(_) => "recycle",
            Self::Refuel(_) => "refuel",
            Self::SelfDestruct => "self_destruct",
            Self::SwitchShip { .. } => "switch_ship",
            Self::RenameShip { .. } => "rename_ship",
            Self::InstallMod { .. } => "install_mod",
            Self::UninstallMod { .. } => "uninstall_mod",
            Self::BuyShip { .. } => "buy_ship",
            Self::BuyListedShip { .. } => "buy_listed_ship",
            Self::CommissionShip(_) => "commission_ship",
            Self::SellShip { .. } => "sell_ship",
            Self::ScrapShip { .. } => "scrap_ship",
            Self::ListShipForSale { .. } => "list_ship_for_sale",
            Self::RefitShip => "refit_ship",
            Self::CancelCommission { .. } => "cancel_commission",
            Self::SupplyCommission { .. } => "supply_commission",
            Self::CancelShipListing { .. } => "cancel_ship_listing",
            Self::PlaceShipBuyOrder { .. } => "place_ship_buy_order",
            Self::CancelShipBuyOrder { .. } => "cancel_ship_buy_order",
            Self::SellShipToOrder { .. } => "sell_ship_to_order",
            Self::CancelOrder { .. } => "cancel_order",
            Self::ModifyOrder { .. } => "modify_order",
            Self::Craft(_) => "craft",
            Self::CancelCraftJob { .. } => "cancel_craft_job",
            Self::SalvageWreck { .. } => "salvage_wreck",
            Self::TowWreck { .. } => "tow_wreck",
            Self::ScrapWreck => "scrap_wreck",
            Self::SellWreck => "sell_wreck",
            Self::ReleaseWreck => "release_wreck",
            Self::InsureShip { .. } => "insure_ship",
            Self::PayBounty { .. } => "pay_bounty",
            Self::CitizenshipApply { .. } => "citizenship_apply",
            Self::CitizenshipWithdraw { .. } => "citizenship_withdraw",
            Self::CitizenshipRenounce { .. } => "citizenship_renounce",
            Self::TradeOffer(_) => "trade_offer",
            Self::TradeAccept { .. } => "trade_accept",
            Self::FactionLeave => "faction_leave",
            Self::FactionWithdrawInvite { .. } => "faction_withdraw_invite",
            Self::FactionProposeAlly { .. } => "faction_propose_ally",
            Self::FactionAcceptAlly { .. } => "faction_accept_ally",
            Self::FactionRemoveAlly { .. } => "faction_remove_ally",
            Self::FactionDeclareWar { .. } => "faction_declare_war",
            Self::FactionProposePeace { .. } => "faction_propose_peace",
            Self::FactionAcceptPeace { .. } => "faction_accept_peace",
            Self::FactionSetEnemy { .. } => "faction_set_enemy",
            Self::FactionRemoveEnemy { .. } => "faction_remove_enemy",
            Self::FactionPrepayTax { .. } => "faction_prepay_tax",
            Self::FactionCancelMission { .. } => "faction_cancel_mission",
            Self::Espionage => "espionage",
            Self::ScanPoi { .. } => "scan_poi",
            Self::DistressSignal { .. } => "distress_signal",
            Self::Say(_) => "say",
            Self::AcceptShipment(_) => "accept_shipment",
            Self::DeliverShipment(_) => "deliver_shipment",
            Self::FacilityJobAdd(_) => "facility_job_add",
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        let check_i64 = |v: u64| i64::try_from(v).map(|_| ()).map_err(|_| format!("integer {v} exceeds runtime range"));
        let valid_id = |id: &str| !id.is_empty() && id.trim() == id;
        match self {
            Self::Wait { ticks } => check_i64(*ticks)?,
            Self::PrepayTax { quantity }
            | Self::UseItem { quantity, .. }
            | Self::SupplyCommission { quantity, .. }
            | Self::FactionPrepayTax { quantity } => check_i64(*quantity)?,
            Self::FacilitySetOutputPrice(r) => check_i64(r.price)?,
            Self::ListShipForSale { price, .. } | Self::PlaceShipBuyOrder { price, .. } => check_i64(*price)?,
            Self::ModifyOrder { price_each, .. } => check_i64(*price_each)?,
            Self::Buy(r) => {
                check_i64(r.quantity)?;
                if let Some(p) = r.max_price { check_i64(p)?; }
            }
            Self::Sell(r) => {
                if let Some(q) = r.quantity { check_i64(q)?; }
                if let Some(p) = r.min_price { check_i64(p)?; }
            }
            Self::Repair(r) | Self::Refuel(r) => {
                if let Some(q) = r.quantity { check_i64(q)?; }
            }
            Self::Craft(r) => check_i64(r.quantity)?,
            Self::Recycle(r) => check_i64(r.quantity)?,
            Self::Transfer(r) => match &r.subject {
                TransferSubject::Credits { quantity } => check_i64(*quantity)?,
                TransferSubject::Item { quantity: Some(q), .. } => check_i64(*q)?,
                TransferSubject::Items { items } => {
                    for item in items { check_i64(item.quantity)?; }
                }
                _ => {}
            },
            Self::InsureShip { ticks: Some(_) } => {
                return Err("SpaceMolt sets the insurance term. Omit ticks to purchase insurance.".into());
            }
            Self::AcceptShipment(r) => {
                let ok = valid_id(&r.shipment_id) && valid_id(&r.package_id)
                    && valid_id(&r.origin_base_id) && valid_id(&r.destination_base_id)
                    && valid_id(&r.shipper_id) && matches!(r.shipper_kind.as_str(), "player" | "faction" | "station")
                    && r.base_reward >= 0 && r.failure_debt >= 0 && r.minimum_deadline_ticks > 0;
                if !ok { return Err("invalid shipment terms".into()); }
            }
            Self::DeliverShipment(r) => {
                if !valid_id(&r.shipment_id) || !valid_id(&r.package_id) {
                    return Err("invalid shipment terms".into());
                }
            }
            Self::FacilityJobAdd(r)
                if r.facility_id.trim().is_empty() || r.recipe_id.trim().is_empty()
                    || matches!(r.recipe_id.trim(), "pack_package" | "unpack_package")
                    || [&r.source, &r.deliver_to].into_iter().flatten().any(|s| s.trim().is_empty()) =>
            {
                return Err("facility_job_add requires a facility ID, ordinary recipe ID and nonblank routes".into());
            }
            _ => {}
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ActionOrigin {
    Manual { run_id: RunId },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionEnvelope {
    pub schema_version: u32,
    pub id: ActionId,
    pub action: Action,
    pub origin: ActionOrigin,
}

impl ActionEnvelope {
    pub fn new(id: impl Into<ActionId>, action: Action, origin: ActionOrigin) -> Self {
        Self { schema_version: ACTION_SCHEMA_VERSION, id: id.into(), action, origin }
    }
}

/// Stable completion classification; detailed messages remain executor-owned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ActionOutcome {
    Succeeded,
    Failed { class: FailureClass, message: String, retryable: bool },
    Cancelled { reason: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureClass {
    Invalid,
    Conflict,
    Transport,
    Rejected,
    Unsupported,
    Internal,
}
