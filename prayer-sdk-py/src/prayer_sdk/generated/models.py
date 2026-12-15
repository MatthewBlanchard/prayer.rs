# AUTO-GENERATED from prayer-api/openapi/prayer-v1.json. DO NOT EDIT.
from __future__ import annotations

from collections.abc import Iterator, Mapping
from datetime import datetime
from types import MappingProxyType
from typing import Any, Generic, Literal, TypeVar
from uuid import UUID

from pydantic import BaseModel, ConfigDict, Field, RootModel

V = TypeVar('V')
class FrozenDict(Mapping[str, V], Generic[V]):
    def __init__(self, value: Mapping[str, V] | None = None): self._data = MappingProxyType(dict(value or {}))
    def __getitem__(self, key: str) -> V: return self._data[key]
    def __iter__(self) -> Iterator[str]: return iter(self._data)
    def __len__(self) -> int: return len(self._data)
    def __repr__(self) -> str: return repr(dict(self._data))
    @classmethod
    def __get_pydantic_core_schema__(cls, source: Any, handler: Any) -> Any:
        from pydantic_core import core_schema
        args = getattr(source, '__args__', (str, Any))
        values = handler.generate_schema(args[1])
        return core_schema.no_info_after_validator_function(cls, core_schema.dict_schema(core_schema.str_schema(), values))

class WireModel(BaseModel):
    model_config = ConfigDict(populate_by_name=True, frozen=True, extra='forbid')

class ActionVariant1(WireModel):
    type: Literal['halt'] = Field(...)

class ActionVariant2Request(WireModel):
    ticks: int = Field(...)

class ActionVariant2(WireModel):
    request: ActionVariant2Request = Field(...)
    type: Literal['wait'] = Field(...)

class ActionVariant3Request(WireModel):
    dock: bool = Field(...)
    poi: str = Field(...)
    reserve: int = Field(...)
    round_trip: bool = Field(...)
    systems: tuple[str, ...] = Field(...)

class ActionVariant3(WireModel):
    request: ActionVariant3Request = Field(...)
    type: Literal['direct_go'] = Field(...)

class ActionVariant4Request(WireModel):
    poi: str = Field(...)
    resource: str = Field(...)

class ActionVariant4(WireModel):
    request: ActionVariant4Request = Field(...)
    type: Literal['mine_at'] = Field(...)

class ActionVariant5Request(WireModel):
    poi: str = Field(...)
    transfer: TransferRequest = Field(...)

class ActionVariant5(WireModel):
    request: ActionVariant5Request = Field(...)
    type: Literal['transfer_at'] = Field(...)

class ActionVariant6Request(WireModel):
    destination: GoTarget = Field(...)

class ActionVariant6(WireModel):
    request: ActionVariant6Request = Field(...)
    type: Literal['go'] = Field(...)

class ActionVariant7(WireModel):
    type: Literal['dock'] = Field(...)

class ActionVariant8(WireModel):
    type: Literal['undock'] = Field(...)

class ActionVariant9Request(WireModel):
    resource: str | None = Field(None)

class ActionVariant9(WireModel):
    request: ActionVariant9Request = Field(...)
    type: Literal['mine'] = Field(...)

class ActionVariant10(WireModel):
    request: TransferRequest = Field(...)
    type: Literal['transfer'] = Field(...)

class ActionVariant11(WireModel):
    type: Literal['set_home'] = Field(...)

class ActionVariant12(WireModel):
    request: FindRequest = Field(...)
    type: Literal['find'] = Field(...)

class ActionVariant13(WireModel):
    type: Literal['survey'] = Field(...)

class ActionVariant14(WireModel):
    type: Literal['interact_poi'] = Field(...)

class ActionVariant15Request(WireModel):
    target_id: str = Field(...)

class ActionVariant15(WireModel):
    request: ActionVariant15Request = Field(...)
    type: Literal['attack'] = Field(...)

class ActionVariant16Request(WireModel):
    target: str | None = Field(None)

class ActionVariant16(WireModel):
    request: ActionVariant16Request = Field(...)
    type: Literal['scan'] = Field(...)

class ActionVariant17Request(WireModel):
    enabled: bool = Field(...)

class ActionVariant17(WireModel):
    request: ActionVariant17Request = Field(...)
    type: Literal['cloak'] = Field(...)

class ActionVariant18Request(WireModel):
    target: str = Field(...)

class ActionVariant18(WireModel):
    request: ActionVariant18Request = Field(...)
    type: Literal['hunt'] = Field(...)

class ActionVariant19Request(WireModel):
    quantity: int = Field(...)

class ActionVariant19(WireModel):
    request: ActionVariant19Request = Field(...)
    type: Literal['prepay_tax'] = Field(...)

class ActionVariant20Request(WireModel):
    mission_id: str = Field(...)

class ActionVariant20(WireModel):
    request: ActionVariant20Request = Field(...)
    type: Literal['accept_mission'] = Field(...)

class ActionVariant21Request(WireModel):
    mission_id: str = Field(...)

class ActionVariant21(WireModel):
    request: ActionVariant21Request = Field(...)
    type: Literal['abandon_mission'] = Field(...)

class ActionVariant22Request(WireModel):
    template_id: str = Field(...)

class ActionVariant22(WireModel):
    request: ActionVariant22Request = Field(...)
    type: Literal['decline_mission'] = Field(...)

class ActionVariant23Request(WireModel):
    mission_id: str = Field(...)

class ActionVariant23(WireModel):
    request: ActionVariant23Request = Field(...)
    type: Literal['complete_mission'] = Field(...)

class ActionVariant24Request(WireModel):
    destination: str = Field(...)

class ActionVariant24(WireModel):
    request: ActionVariant24Request = Field(...)
    type: Literal['load_passenger'] = Field(...)

class ActionVariant25Request(WireModel):
    name: str = Field(...)
    target: str | None = Field(None)

class ActionVariant25(WireModel):
    request: ActionVariant25Request = Field(...)
    type: Literal['unload_passenger'] = Field(...)

class ActionVariant26(WireModel):
    request: BuyRequest = Field(...)
    type: Literal['buy'] = Field(...)

class ActionVariant27(WireModel):
    request: SellRequest = Field(...)
    type: Literal['sell'] = Field(...)

class ActionVariant28Request(WireModel):
    item: str = Field(...)

class ActionVariant28(WireModel):
    request: ActionVariant28Request = Field(...)
    type: Literal['cancel_buy'] = Field(...)

class ActionVariant29Request(WireModel):
    item: str = Field(...)

class ActionVariant29(WireModel):
    request: ActionVariant29Request = Field(...)
    type: Literal['cancel_sell'] = Field(...)

class ActionVariant30Request(WireModel):
    name: str = Field(...)
    tag: str = Field(...)

class ActionVariant30(WireModel):
    request: ActionVariant30Request = Field(...)
    type: Literal['faction_create'] = Field(...)

class ActionVariant31Request(WireModel):
    player: str = Field(...)

class ActionVariant31(WireModel):
    request: ActionVariant31Request = Field(...)
    type: Literal['faction_invite'] = Field(...)

class ActionVariant32Request(WireModel):
    faction: str = Field(...)

class ActionVariant32(WireModel):
    request: ActionVariant32Request = Field(...)
    type: Literal['faction_accept_invite'] = Field(...)

class ActionVariant33Request(WireModel):
    player: str = Field(...)

class ActionVariant33(WireModel):
    request: ActionVariant33Request = Field(...)
    type: Literal['faction_kick'] = Field(...)

class ActionVariant34Request(WireModel):
    player: str = Field(...)
    role: str = Field(...)

class ActionVariant34(WireModel):
    request: ActionVariant34Request = Field(...)
    type: Literal['faction_set_role'] = Field(...)

class ActionVariant35Request(WireModel):
    name: str = Field(...)
    public_access: bool = Field(...)

class ActionVariant35(WireModel):
    request: ActionVariant35Request = Field(...)
    type: Literal['found_station'] = Field(...)

class ActionVariant36Request(WireModel):
    facility_type: str = Field(...)

class ActionVariant36(WireModel):
    request: ActionVariant36Request = Field(...)
    type: Literal['facility_build'] = Field(...)

class ActionVariant37Request(WireModel):
    facility_type: str = Field(...)

class ActionVariant37(WireModel):
    request: ActionVariant37Request = Field(...)
    type: Literal['faction_facility_build'] = Field(...)

class ActionVariant38(WireModel):
    request: FacilityUpgradeRequest = Field(...)
    type: Literal['facility_upgrade'] = Field(...)

class ActionVariant39(WireModel):
    request: FacilityUpgradeRequest = Field(...)
    type: Literal['faction_facility_upgrade'] = Field(...)

class ActionVariant40Request(WireModel):
    facility_id: str = Field(...)

class ActionVariant40(WireModel):
    request: ActionVariant40Request = Field(...)
    type: Literal['facility_dismantle'] = Field(...)

class ActionVariant41Request(WireModel):
    facility_id: str = Field(...)

class ActionVariant41(WireModel):
    request: ActionVariant41Request = Field(...)
    type: Literal['faction_facility_dismantle'] = Field(...)

class ActionVariant42(WireModel):
    request: FacilityAccessRequest = Field(...)
    type: Literal['facility_set_access'] = Field(...)

class ActionVariant43(WireModel):
    request: FacilityOutputPriceRequest = Field(...)
    type: Literal['facility_set_output_price'] = Field(...)

class ActionVariant44(WireModel):
    request: FacilityNameRequest = Field(...)
    type: Literal['facility_set_name'] = Field(...)

class ActionVariant45Request(WireModel):
    item: str = Field(...)
    quantity: int = Field(...)

class ActionVariant45(WireModel):
    request: ActionVariant45Request = Field(...)
    type: Literal['use_item'] = Field(...)

class ActionVariant46(WireModel):
    request: ServiceTransferRequest = Field(...)
    type: Literal['repair'] = Field(...)

class ActionVariant47(WireModel):
    request: RecycleRequest = Field(...)
    type: Literal['recycle'] = Field(...)

class ActionVariant48(WireModel):
    request: ServiceTransferRequest = Field(...)
    type: Literal['refuel'] = Field(...)

class ActionVariant49(WireModel):
    type: Literal['self_destruct'] = Field(...)

class ActionVariant50Request(WireModel):
    ship: str = Field(...)

class ActionVariant50(WireModel):
    request: ActionVariant50Request = Field(...)
    type: Literal['switch_ship'] = Field(...)

class ActionVariant51Request(WireModel):
    name: str = Field(...)

class ActionVariant51(WireModel):
    request: ActionVariant51Request = Field(...)
    type: Literal['rename_ship'] = Field(...)

class ActionVariant52Request(WireModel):
    module: str = Field(...)

class ActionVariant52(WireModel):
    request: ActionVariant52Request = Field(...)
    type: Literal['install_mod'] = Field(...)

class ActionVariant53Request(WireModel):
    module: str = Field(...)

class ActionVariant53(WireModel):
    request: ActionVariant53Request = Field(...)
    type: Literal['uninstall_mod'] = Field(...)

class ActionVariant54Request(WireModel):
    listing: str = Field(...)

class ActionVariant54(WireModel):
    request: ActionVariant54Request = Field(...)
    type: Literal['buy_ship'] = Field(...)

class ActionVariant55Request(WireModel):
    listing: str = Field(...)

class ActionVariant55(WireModel):
    request: ActionVariant55Request = Field(...)
    type: Literal['buy_listed_ship'] = Field(...)

class ActionVariant56(WireModel):
    request: CommissionShipRequest = Field(...)
    type: Literal['commission_ship'] = Field(...)

class ActionVariant57Request(WireModel):
    ship: str = Field(...)

class ActionVariant57(WireModel):
    request: ActionVariant57Request = Field(...)
    type: Literal['sell_ship'] = Field(...)

class ActionVariant58Request(WireModel):
    ship: str = Field(...)

class ActionVariant58(WireModel):
    request: ActionVariant58Request = Field(...)
    type: Literal['scrap_ship'] = Field(...)

class ActionVariant59Request(WireModel):
    price: int = Field(...)
    ship: str = Field(...)

class ActionVariant59(WireModel):
    request: ActionVariant59Request = Field(...)
    type: Literal['list_ship_for_sale'] = Field(...)

class ActionVariant60(WireModel):
    type: Literal['refit_ship'] = Field(...)

class ActionVariant61Request(WireModel):
    commission_id: str = Field(...)

class ActionVariant61(WireModel):
    request: ActionVariant61Request = Field(...)
    type: Literal['cancel_commission'] = Field(...)

class ActionVariant62Request(WireModel):
    commission_id: str = Field(...)
    item: str = Field(...)
    quantity: int = Field(...)

class ActionVariant62(WireModel):
    request: ActionVariant62Request = Field(...)
    type: Literal['supply_commission'] = Field(...)

class ActionVariant63Request(WireModel):
    listing_id: str = Field(...)

class ActionVariant63(WireModel):
    request: ActionVariant63Request = Field(...)
    type: Literal['cancel_ship_listing'] = Field(...)

class ActionVariant64Request(WireModel):
    price: int = Field(...)
    ship_class: str = Field(...)

class ActionVariant64(WireModel):
    request: ActionVariant64Request = Field(...)
    type: Literal['place_ship_buy_order'] = Field(...)

class ActionVariant65Request(WireModel):
    order_id: str = Field(...)

class ActionVariant65(WireModel):
    request: ActionVariant65Request = Field(...)
    type: Literal['cancel_ship_buy_order'] = Field(...)

class ActionVariant66Request(WireModel):
    order_id: str = Field(...)
    ship_id: str = Field(...)

class ActionVariant66(WireModel):
    request: ActionVariant66Request = Field(...)
    type: Literal['sell_ship_to_order'] = Field(...)

class ActionVariant67Request(WireModel):
    order_id: str = Field(...)

class ActionVariant67(WireModel):
    request: ActionVariant67Request = Field(...)
    type: Literal['cancel_order'] = Field(...)

class ActionVariant68Request(WireModel):
    order_id: str = Field(...)
    price_each: int = Field(...)

class ActionVariant68(WireModel):
    request: ActionVariant68Request = Field(...)
    type: Literal['modify_order'] = Field(...)

class ActionVariant69(WireModel):
    request: CraftRequest = Field(...)
    type: Literal['craft'] = Field(...)

class ActionVariant70Request(WireModel):
    job_id: str = Field(...)

class ActionVariant70(WireModel):
    request: ActionVariant70Request = Field(...)
    type: Literal['cancel_craft_job'] = Field(...)

class ActionVariant71Request(WireModel):
    wreck_id: str = Field(...)

class ActionVariant71(WireModel):
    request: ActionVariant71Request = Field(...)
    type: Literal['salvage_wreck'] = Field(...)

class ActionVariant72Request(WireModel):
    wreck_id: str = Field(...)

class ActionVariant72(WireModel):
    request: ActionVariant72Request = Field(...)
    type: Literal['tow_wreck'] = Field(...)

class ActionVariant73(WireModel):
    type: Literal['scrap_wreck'] = Field(...)

class ActionVariant74(WireModel):
    type: Literal['sell_wreck'] = Field(...)

class ActionVariant75(WireModel):
    type: Literal['release_wreck'] = Field(...)

class ActionVariant76Request(WireModel):
    ticks: int | None = Field(None)

class ActionVariant76(WireModel):
    request: ActionVariant76Request = Field(...)
    type: Literal['insure_ship'] = Field(...)

class ActionVariant77Request(WireModel):
    empire_id: str = Field(...)

class ActionVariant77(WireModel):
    request: ActionVariant77Request = Field(...)
    type: Literal['pay_bounty'] = Field(...)

class ActionVariant78Request(WireModel):
    empire_id: str = Field(...)

class ActionVariant78(WireModel):
    request: ActionVariant78Request = Field(...)
    type: Literal['citizenship_apply'] = Field(...)

class ActionVariant79Request(WireModel):
    empire_id: str = Field(...)

class ActionVariant79(WireModel):
    request: ActionVariant79Request = Field(...)
    type: Literal['citizenship_withdraw'] = Field(...)

class ActionVariant80Request(WireModel):
    empire_id: str = Field(...)

class ActionVariant80(WireModel):
    request: ActionVariant80Request = Field(...)
    type: Literal['citizenship_renounce'] = Field(...)

class ActionVariant81(WireModel):
    request: TradeOfferRequest = Field(...)
    type: Literal['trade_offer'] = Field(...)

class ActionVariant82Request(WireModel):
    trade_id: str = Field(...)

class ActionVariant82(WireModel):
    request: ActionVariant82Request = Field(...)
    type: Literal['trade_accept'] = Field(...)

class ActionVariant83(WireModel):
    type: Literal['faction_leave'] = Field(...)

class ActionVariant84Request(WireModel):
    player: str = Field(...)

class ActionVariant84(WireModel):
    request: ActionVariant84Request = Field(...)
    type: Literal['faction_withdraw_invite'] = Field(...)

class ActionVariant85Request(WireModel):
    quantity: int = Field(...)

class ActionVariant85(WireModel):
    request: ActionVariant85Request = Field(...)
    type: Literal['faction_prepay_tax'] = Field(...)

class ActionVariant86Request(WireModel):
    mission_id: str = Field(...)

class ActionVariant86(WireModel):
    request: ActionVariant86Request = Field(...)
    type: Literal['faction_cancel_mission'] = Field(...)

class ActionVariant87(WireModel):
    type: Literal['espionage'] = Field(...)

class ActionVariant88Request(WireModel):
    poi_id: str = Field(...)

class ActionVariant88(WireModel):
    request: ActionVariant88Request = Field(...)
    type: Literal['scan_poi'] = Field(...)

class ActionVariant89Request(WireModel):
    distress_type: str | None = Field(None)

class ActionVariant89(WireModel):
    request: ActionVariant89Request = Field(...)
    type: Literal['distress_signal'] = Field(...)

class ActionVariant90(WireModel):
    request: SayRequest = Field(...)
    type: Literal['say'] = Field(...)

class ActionVariant91(WireModel):
    request: ShipmentAcceptance = Field(...)
    type: Literal['accept_shipment'] = Field(...)

class ActionVariant92(WireModel):
    request: ShipmentDelivery = Field(...)
    type: Literal['deliver_shipment'] = Field(...)

class ActionVariant93(WireModel):
    request: FacilityJobAddRequest = Field(...)
    type: Literal['facility_job_add'] = Field(...)

class Action(RootModel['ActionVariant1 | ActionVariant2 | ActionVariant3 | ActionVariant4 | ActionVariant5 | ActionVariant6 | ActionVariant7 | ActionVariant8 | ActionVariant9 | ActionVariant10 | ActionVariant11 | ActionVariant12 | ActionVariant13 | ActionVariant14 | ActionVariant15 | ActionVariant16 | ActionVariant17 | ActionVariant18 | ActionVariant19 | ActionVariant20 | ActionVariant21 | ActionVariant22 | ActionVariant23 | ActionVariant24 | ActionVariant25 | ActionVariant26 | ActionVariant27 | ActionVariant28 | ActionVariant29 | ActionVariant30 | ActionVariant31 | ActionVariant32 | ActionVariant33 | ActionVariant34 | ActionVariant35 | ActionVariant36 | ActionVariant37 | ActionVariant38 | ActionVariant39 | ActionVariant40 | ActionVariant41 | ActionVariant42 | ActionVariant43 | ActionVariant44 | ActionVariant45 | ActionVariant46 | ActionVariant47 | ActionVariant48 | ActionVariant49 | ActionVariant50 | ActionVariant51 | ActionVariant52 | ActionVariant53 | ActionVariant54 | ActionVariant55 | ActionVariant56 | ActionVariant57 | ActionVariant58 | ActionVariant59 | ActionVariant60 | ActionVariant61 | ActionVariant62 | ActionVariant63 | ActionVariant64 | ActionVariant65 | ActionVariant66 | ActionVariant67 | ActionVariant68 | ActionVariant69 | ActionVariant70 | ActionVariant71 | ActionVariant72 | ActionVariant73 | ActionVariant74 | ActionVariant75 | ActionVariant76 | ActionVariant77 | ActionVariant78 | ActionVariant79 | ActionVariant80 | ActionVariant81 | ActionVariant82 | ActionVariant83 | ActionVariant84 | ActionVariant85 | ActionVariant86 | ActionVariant87 | ActionVariant88 | ActionVariant89 | ActionVariant90 | ActionVariant91 | ActionVariant92 | ActionVariant93']):
    model_config = ConfigDict(frozen=True)

class ActionOverrideRequest(WireModel):
    actions: tuple[Action, ...] = Field(...)
    return_to_origin: bool | None = Field(None, alias='returnToOrigin')

class ActionRunOutcomeVariant1(WireModel):
    status: Literal['succeeded'] = Field(...)

class ActionRunOutcomeVariant2(WireModel):
    action_index: int = Field(...)
    message: str = Field(...)
    status: Literal['failed'] = Field(...)

class ActionRunOutcomeVariant3(WireModel):
    reason: str = Field(...)
    status: Literal['cancelled'] = Field(...)

class ActionRunOutcomeVariant4(WireModel):
    reason: str = Field(...)
    status: Literal['halted'] = Field(...)

class ActionRunOutcomeVariant5(WireModel):
    receipt: CraftJobResponse = Field(...)
    status: Literal['queued'] = Field(...)

class ActionRunOutcome(RootModel['ActionRunOutcomeVariant1 | ActionRunOutcomeVariant2 | ActionRunOutcomeVariant3 | ActionRunOutcomeVariant4 | ActionRunOutcomeVariant5']):
    model_config = ConfigDict(frozen=True)

class ActionRunReceipt(WireModel):
    bot_id: str = Field(..., alias='botId')
    run_id: str | None = Field(..., alias='runId')

class ActionRunRequest(WireModel):
    actions: tuple[Action, ...] = Field(...)
    idempotency_key: str | None = Field(None, alias='idempotencyKey')

class ActionRunResponseVariant1(WireModel):
    bot_id: str = Field(..., alias='botId')
    prayerlang: str = Field(...)
    progress: RunProgress | None = Field(None)
    run_id: str = Field(..., alias='runId')
    run_version: int = Field(..., alias='runVersion')
    status: Literal['running'] = Field(...)

class ActionRunResponseVariant2(WireModel):
    bot_id: str = Field(..., alias='botId')
    outcome: ActionRunOutcome = Field(...)
    prayerlang: str = Field(...)
    progress: RunProgress | None = Field(None)
    run_id: str = Field(..., alias='runId')
    run_version: int = Field(..., alias='runVersion')
    status: Literal['succeeded'] = Field(...)

class ActionRunResponseVariant3(WireModel):
    bot_id: str = Field(..., alias='botId')
    outcome: ActionRunOutcome = Field(...)
    prayerlang: str = Field(...)
    progress: RunProgress | None = Field(None)
    run_id: str = Field(..., alias='runId')
    run_version: int = Field(..., alias='runVersion')
    status: Literal['failed'] = Field(...)

class ActionRunResponseVariant4(WireModel):
    bot_id: str = Field(..., alias='botId')
    outcome: ActionRunOutcome = Field(...)
    prayerlang: str = Field(...)
    progress: RunProgress | None = Field(None)
    run_id: str = Field(..., alias='runId')
    run_version: int = Field(..., alias='runVersion')
    status: Literal['cancelled'] = Field(...)

class ActionRunResponseVariant5(WireModel):
    bot_id: str = Field(..., alias='botId')
    outcome: ActionRunOutcome = Field(...)
    prayerlang: str = Field(...)
    progress: RunProgress | None = Field(None)
    run_id: str = Field(..., alias='runId')
    run_version: int = Field(..., alias='runVersion')
    status: Literal['halted'] = Field(...)

class ActionRunResponse(RootModel['ActionRunResponseVariant1 | ActionRunResponseVariant2 | ActionRunResponseVariant3 | ActionRunResponseVariant4 | ActionRunResponseVariant5']):
    model_config = ConfigDict(frozen=True)

class ActiveRoute(WireModel):
    estimated_fuel_use: int = Field(..., alias='estimatedFuelUse')
    hops: tuple[str, ...] = Field(...)
    target: str = Field(...)
    target_poi: str | None = Field(None, alias='targetPoi')
    target_system: str = Field(..., alias='targetSystem')
    total_jumps: int = Field(..., alias='totalJumps')

class ActorPassengerState(WireModel):
    aboard: tuple[PassengerView, ...] = Field(...)
    aboard_count: int | None = Field(None)
    business_berths: PassengerBerthView = Field(...)
    business_berths_raw: str = Field(...)
    economy_berths: PassengerBerthView = Field(...)
    economy_berths_raw: str = Field(...)
    first_berths: PassengerBerthView = Field(...)
    first_berths_raw: str = Field(...)

class AgentSightingData(WireModel):
    contact: NearbyPlayer = Field(...)
    first_seen_unix: int = Field(...)
    last_seen_system: str = Field(...)
    last_seen_unix: int = Field(...)
    times_seen: int = Field(...)

class AmmoStats(WireModel):
    anti_drone_mod: float | None = Field(None)
    anti_large_mod: float | None = Field(None)
    anti_small_mod: float | None = Field(None)
    armor_bypass: float | None = Field(None)
    armor_melt_pct: float | None = Field(None)
    armor_melt_ticks: int | None = Field(None)
    damage_mod: float | None = Field(None)
    disrupt_bonus_speed: float | None = Field(None)
    disrupt_bonus_ticks: int | None = Field(None)
    disrupt_damage: float | None = Field(None)
    disrupt_speed: float | None = Field(None)
    disrupt_ticks: int | None = Field(None)
    dot_pct: float | None = Field(None)
    dot_ticks: int | None = Field(None)
    hit_chance_mod: int | None = Field(None)
    hull_damage_mod: float | None = Field(None)
    shield_bypass: float | None = Field(None)
    shield_damage_mod: float | None = Field(None)
    splash_pct: float | None = Field(None)
    splash_radius: int | None = Field(None)
    splash_stack_cap: int | None = Field(None)
    untraceable: bool | None = Field(None)

class ArenaXpLedger(WireModel):
    by_skill: FrozenDict[str, int] = Field(...)
    day: str = Field(...)

class BerthCount(WireModel):
    free: int = Field(...)
    total: int = Field(...)

class BerthsView(WireModel):
    business: BerthCount = Field(...)
    economy: BerthCount = Field(...)
    first: BerthCount = Field(...)

class BotConnectionState(RootModel["Literal['Connected', 'Disconnected']"]):
    model_config = ConfigDict(frozen=True)

class BotList(RootModel['tuple[V1BotSummary, ...]']):
    model_config = ConfigDict(frozen=True)

class BotState(WireModel):
    active_commissions: tuple[CommissionEntry, ...] = Field(...)
    cargo: FrozenDict[str, int] = Field(...)
    cargo_capacity: int = Field(...)
    cargo_items: tuple[V2GameStateCargoItem, ...] = Field(...)
    cargo_pct: int = Field(...)
    cargo_used: int = Field(...)
    combat_stance: str | None = Field(None)
    combat_target: str | None = Field(None)
    crafting_queue: tuple[CraftingQueueProjection, ...] = Field(...)
    fuel: int = Field(...)
    fuel_pct: int = Field(...)
    in_battle: bool = Field(...)
    installed_modules: tuple[str, ...] = Field(...)
    last_mined: FrozenDict[str, int] = Field(...)
    last_stored: FrozenDict[str, int] = Field(...)
    location: V2GameStateLocation = Field(...)
    max_fuel: int = Field(...)
    mission_complete: FrozenDict[str, bool] = Field(...)
    missions: MissionData = Field(...)
    modules: tuple[V2GameStateModulesItem, ...] = Field(...)
    observation_nearby: FrozenDict[str, NearbyPlayer] = Field(...)
    own_buy_orders: tuple[ExchangeOrder, ...] = Field(...)
    own_sell_orders: tuple[ExchangeOrder, ...] = Field(...)
    owned_ship_details: tuple[OwnedShipDetail, ...] = Field(...)
    passengers: ActorPassengerState = Field(...)
    player: V2GameStatePlayer = Field(...)
    script_mined_by_item: FrozenDict[str, int] = Field(...)
    script_stored_by_item: FrozenDict[str, int] = Field(...)
    ship: V2GameStateShip = Field(...)
    skills: FrozenDict[str, V2GameStateSkillsValue] = Field(...)

class BotSummary(WireModel):
    bot_id: str = Field(..., alias='botId')
    connection: V1BotConnectionState = Field(...)
    name: str | None = Field(None)
    observed_at: datetime | None = Field(None, alias='observedAt')
    state_version: int = Field(..., alias='stateVersion')

class BulkJobCancelResponse(WireModel):
    action: BulkJobCancelResponseAction = Field(...)
    auto_docked: bool | None = Field(None)
    auto_undocked: bool | None = Field(None)
    kind: BulkJobCancelResponseKind = Field(...)
    message: str = Field(...)
    mode: BulkJobCancelResponseMode = Field(...)
    results: tuple[JobCancelResult, ...] = Field(...)
    summary: BulkSummary = Field(...)

class BulkJobCancelResponseAction(RootModel["Literal['job_cancel']"]):
    model_config = ConfigDict(frozen=True)

class BulkJobCancelResponseKind(RootModel["Literal['bulk_cancel']"]):
    model_config = ConfigDict(frozen=True)

class BulkJobCancelResponseMode(RootModel["Literal['bulk']"]):
    model_config = ConfigDict(frozen=True)

class BulkSummary(WireModel):
    failed: int = Field(...)
    succeeded: int = Field(...)
    total: int = Field(...)

class BuyRequest(WireModel):
    deliver_to: str | None = Field(None)
    item: str = Field(...)
    max_price: int | None = Field(None)
    place_order: bool = Field(...)
    quantity: int = Field(...)

class CancelRequest(WireModel):
    reason: str | None = Field(None)

class CargoItem(WireModel):
    item_id: str = Field(...)
    name: str | None = Field(None)
    quantity: int = Field(...)
    size: int | None = Field(None)

class CatalogDumpItemsItem(RootModel['Item | Module']):
    model_config = ConfigDict(frozen=True)

class CatalogRecipe(WireModel):
    category: str = Field(...)
    crafting_time: float = Field(...)
    description: str = Field(...)
    facility_only: bool | None = Field(None)
    fuel_output: int | None = Field(None)
    hidden: bool | None = Field(None)
    id: str = Field(...)
    inputs: tuple[RecipeInput, ...] = Field(...)
    name: str = Field(...)
    no_recycle: bool | None = Field(None)
    outputs: tuple[RecipeOutput, ...] = Field(...)
    package_operation: str | None = Field(None)
    produced_by_facility_ids: tuple[str, ...] = Field(...)
    requires_unlock: bool | None = Field(None)

class CatalogShip(WireModel):
    base_armor: int | None = Field(None)
    base_fuel: int | None = Field(None)
    base_hull: int | None = Field(None)
    base_shield: int | None = Field(None)
    base_shield_recharge: int | None = Field(None)
    base_speed: int | None = Field(None)
    based_on: str | None = Field(None)
    boarding_defense_bonus_pct: int | None = Field(None)
    build_materials: FrozenDict[str, int] | None = Field(None)
    build_time: int | None = Field(None)
    capture_policy: CatalogShipCapturePolicy | None = Field(None)
    capture_policy_reason: str | None = Field(None)
    cargo_capacity: int | None = Field(None)
    category: str | None = Field(None)
    class_: str = Field(..., alias='class')
    cpu_capacity: int | None = Field(None)
    crew_capacity: int | None = Field(None)
    default_loadout_version: int | None = Field(None)
    default_modules: tuple[str, ...] | None = Field(None)
    defense_slots: int | None = Field(None)
    description: str | None = Field(None)
    faction: str | None = Field(None)
    flavor_tags: tuple[str, ...] | None = Field(None)
    hidden: bool | None = Field(None)
    id: str = Field(...)
    inherent_capabilities: tuple[CatalogShipInherentCapabilitiesItem, ...] | None = Field(None)
    latch_resistance: int | None = Field(None)
    legacy: bool | None = Field(None)
    lore: str | None = Field(None)
    marine_capacity: int | None = Field(None)
    minimum_crew: int | None = Field(None)
    mobile_base: CatalogShipMobileBase | None = Field(None)
    mobile_base_archetype: str | None = Field(None)
    name: str = Field(...)
    passive_recipes: tuple[str, ...] | None = Field(None)
    piloting_required: int | None = Field(None)
    power_capacity: int | None = Field(None)
    prestige_lock: str | None = Field(None)
    required_achievement: str | None = Field(None)
    required_faction_achievement: str | None = Field(None)
    required_faction_leader: bool | None = Field(None)
    required_items: tuple[FrozenDict[str, Any], ...] | None = Field(None)
    required_reputation: int | None = Field(None)
    scale: int | None = Field(None)
    shipyard_tier: int | None = Field(None)
    special: str | None = Field(None)
    starter_ship: bool | None = Field(None)
    tier: int | None = Field(None)
    tow_speed_bonus: int | None = Field(None)
    utility_slots: int | None = Field(None)
    weapon_slots: int | None = Field(None)

class CatalogShipCapturePolicy(RootModel["Literal['standard', 'immune', 'reclaim_only']"]):
    model_config = ConfigDict(frozen=True)

class CatalogShipInherentCapabilitiesItem(WireModel):
    flag: str | None = Field(None)
    type: str | None = Field(None)
    value: int | None = Field(None)

class CatalogShipMobileBase(WireModel):
    built_in_facilities: tuple[MobileBaseCatalogFacility, ...] = Field(...)
    combat_model: str = Field(...)
    default_weapon_facilities: tuple[MobileBaseCatalogFacility, ...] = Field(...)
    fuel_capacity: int = Field(...)
    production_slots: int = Field(...)
    services: tuple[str, ...] = Field(...)
    ship_modules: bool = Field(...)
    storage_capacity_per_item: int = Field(...)
    weapon_mounts: int = Field(...)

class ChatMessageData(WireModel):
    channel: str = Field(...)
    content: str = Field(...)
    empire_official: bool | None = Field(None)
    faction_id: str | None = Field(None)
    id: str = Field(...)
    poi_id: str | None = Field(None)
    sender: str = Field(...)
    sender_id: str = Field(...)
    system_id: str | None = Field(None)
    target_id: str | None = Field(None)
    target_name: str | None = Field(None)
    timestamp_utc: str = Field(...)

class CombatSpecialEffects(WireModel):
    anti_drone_pct: int | None = Field(None)
    anti_missile_pct: int | None = Field(None)
    aoe_radius: int | None = Field(None)
    armor_melt_pct: int | None = Field(None)
    auto_cloak_on_shield_failure: bool | None = Field(None)
    chain_targets: int | None = Field(None)
    cpu_damage_pct: int | None = Field(None)
    damage_boost_on_hit: bool | None = Field(None)
    dot_damage: int | None = Field(None)
    dot_duration: int | None = Field(None)
    duration_ticks: int | None = Field(None)
    energy_damage_pct: int | None = Field(None)
    hull_damage_pct: int | None = Field(None)
    ignore_all_defense: bool | None = Field(None)
    ignore_resistance_pct: int | None = Field(None)
    lifesteal_pct: int | None = Field(None)
    low_cpu_requirement: bool | None = Field(None)
    mine_capacity: int | None = Field(None)
    mine_detection: int | None = Field(None)
    mine_duration: int | None = Field(None)
    mine_tracking_speed: int | None = Field(None)
    mines_per_use: int | None = Field(None)
    module_disable_ticks: int | None = Field(None)
    phase_dodge_pct: int | None = Field(None)
    phase_strike_pct: int | None = Field(None)
    rage_damage_scaling: bool | None = Field(None)
    random_damage_pct: int | None = Field(None)
    reflect_energy_pct: int | None = Field(None)
    repair_from_salvage: bool | None = Field(None)
    shield_damage_pct: int | None = Field(None)
    shield_drain: int | None = Field(None)
    shield_energy_resist_pct: int | None = Field(None)
    shield_phase: bool | None = Field(None)
    shield_transfer_pct: int | None = Field(None)
    shock_damage: int | None = Field(None)
    system_disable_ticks: int | None = Field(None)
    tracking_penalty_pct: int | None = Field(None)

class CommissionEntry(WireModel):
    bare_hull: bool = Field(...)
    base_id: str | None = Field(None)
    base_name: str | None = Field(None)
    build_complete_tick: int | None = Field(None)
    build_start_tick: int | None = Field(None)
    built_ship_id: str | None = Field(None)
    commission_id: str = Field(...)
    created_at: datetime | None = Field(None)
    credits_paid: int | None = Field(None)
    earmarked_credits: int | None = Field(None)
    material_cost_estimate: int | None = Field(None)
    materials_gathered: FrozenDict[str, int] | None = Field(None)
    materials_initially_supplied: FrozenDict[str, int] | None = Field(None)
    materials_provided: bool = Field(...)
    materials_to_source: tuple[CargoItem, ...] | None = Field(None)
    required_materials: FrozenDict[str, int] | None = Field(None)
    ship_class_id: str = Field(...)
    ship_name: str | None = Field(None)
    source_missing_materials: bool | None = Field(None)
    status: str = Field(...)
    ticks_remaining: int | None = Field(None)

class CommissionShipRequest(WireModel):
    provide_materials: bool | None = Field(None)
    ship_class: str = Field(...)

class CraftJobResponse(WireModel):
    action: CraftJobResponseAction = Field(...)
    auto_docked: bool | None = Field(None)
    auto_undocked: bool | None = Field(None)
    effective_time_per_run: float = Field(...)
    escrowed: EscrowSummary = Field(...)
    est_completion_tick: int = Field(...)
    external: bool | None = Field(None)
    facility_id: str = Field(...)
    job_id: str = Field(...)
    kind: CraftJobResponseKind = Field(...)
    message: str = Field(...)
    mode: CraftJobResponseMode = Field(...)
    output_package_id: str | None = Field(None)
    output_package_label: str | None = Field(None)
    produces: tuple[ItemQuantity, ...] | None = Field(None)
    recipe: str = Field(...)
    runs: int = Field(...)
    venue: str = Field(...)
    venue_type: str = Field(...)

class CraftJobResponseAction(RootModel["Literal['craft', 'recycle', 'job_add']"]):
    model_config = ConfigDict(frozen=True)

class CraftJobResponseKind(RootModel["Literal['job']"]):
    model_config = ConfigDict(frozen=True)

class CraftJobResponseMode(RootModel["Literal['craft', 'recycle']"]):
    model_config = ConfigDict(frozen=True)

class CraftJobStatus(RootModel["Literal['optimistic', 'active', 'completed', 'cancelled', 'failed', 'lost']"]):
    model_config = ConfigDict(frozen=True)

class CraftRequest(WireModel):
    destination: str | None = Field(None)
    facility_id: str | None = Field(None)
    preset: str | None = Field(None)
    quantity: int = Field(...)
    recipe_id: str = Field(...)
    source: str | None = Field(None)

class CraftReservationResponse(WireModel):
    orders: tuple[VirtualCraftOrder, ...] = Field(...)
    reservation_results: tuple[RuntimeVirtualOrderReservationResultDto, ...] = Field(..., alias='reservationResults')

class CraftingQueueProjection(WireModel):
    crafts: int | None = Field(None)
    facility_id: str | None = Field(None)
    item_id: str | None = Field(None)
    job_id: str | None = Field(None)
    order_id: str | None = Field(None)
    preset: str | None = Field(None)
    quantity: int | None = Field(None)
    raw_text: str | None = Field(None)
    recipe_id: str | None = Field(None)
    reservation_id: str | None = Field(None)
    source: str | None = Field(None)
    station_id: str | None = Field(None)
    status: CraftJobStatus | None = Field(None)

class Disposition(RootModel["Literal['await_receipt', 'reconcile', 'complete', 'stop', 'retry_same_key', 'wait_for_owner']"]):
    model_config = ConfigDict(frozen=True)

class EmptyRequest(RootModel['FrozenDict[str, Any]']):
    model_config = ConfigDict(frozen=True)

class ErrorEnvelope(WireModel):
    error: V1ErrorDetail = Field(...)
    request_id: str = Field(..., alias='requestId')

class EscrowSummary(WireModel):
    fee: int | None = Field(None)
    inputs: tuple[ItemQuantity, ...] | None = Field(None)
    labor: int | None = Field(None)

class ExchangeOrder(WireModel):
    created_at: str = Field(...)
    created_by: str | None = Field(None)
    faction_order: bool | None = Field(None)
    filled_quantity: int = Field(...)
    item_id: str = Field(...)
    item_name: str | None = Field(None)
    listing_fee: int = Field(...)
    order_id: str = Field(...)
    order_type: str = Field(...)
    price_each: int = Field(...)
    quantity: int = Field(...)
    remaining: int = Field(...)
    side: str = Field(...)

class FacilityAccessRequest(WireModel):
    access: str = Field(...)
    facility_id: str = Field(...)

class FacilityBrowseForSaleResponse(WireModel):
    action: FacilityBrowseForSaleResponseAction = Field(...)
    base_id: str = Field(...)
    base_name: str = Field(...)
    count: int = Field(...)
    listings: tuple[FacilityListingEntry, ...] = Field(...)

class FacilityBrowseForSaleResponseAction(RootModel["Literal['browse_for_sale']"]):
    model_config = ConfigDict(frozen=True)

class FacilityBuildResponse(WireModel):
    action: FacilityBuildResponseAction = Field(...)
    base_id: str = Field(...)
    facility_id: str = Field(...)
    facility_name: str = Field(...)
    facility_type: str = Field(...)
    hint: str = Field(...)
    recipe_id: str | None = Field(None)
    rent_per_cycle: int = Field(...)
    skill_xp: FrozenDict[str, int] | None = Field(None)

class FacilityBuildResponseAction(RootModel["Literal['build']"]):
    model_config = ConfigDict(frozen=True)

class FacilityBuyListingResponse(WireModel):
    action: FacilityBuyListingResponseAction = Field(...)
    credits_left: int = Field(...)
    definition_id: str = Field(...)
    facility_id: str = Field(...)
    message: str = Field(...)
    price: int = Field(...)
    sales_tax: int | None = Field(None)

class FacilityBuyListingResponseAction(RootModel["Literal['buy_listing']"]):
    model_config = ConfigDict(frozen=True)

class FacilityCancelListingResponse(WireModel):
    action: FacilityCancelListingResponseAction = Field(...)
    facility_id: str = Field(...)
    message: str = Field(...)

class FacilityCancelListingResponseAction(RootModel["Literal['cancel_listing']"]):
    model_config = ConfigDict(frozen=True)

class FacilityCategoryInfo(WireModel):
    buildable: int | None = Field(None)
    count: int = Field(...)
    description: str = Field(...)

class FacilityDefSummary(WireModel):
    build_cost: int = Field(...)
    build_materials: tuple[ItemQuantity, ...] | None = Field(None)
    build_time: int = Field(...)
    category: str = Field(...)
    description: str = Field(...)
    faction_cap: int | None = Field(None)
    faction_crew_capacity: int | None = Field(None)
    faction_marine_capacity: int | None = Field(None)
    faction_medical_capacity: int | None = Field(None)
    faction_medical_refill_per_cycle: int | None = Field(None)
    faction_medical_supply_item: str | None = Field(None)
    faction_medical_units_per_item: int | None = Field(None)
    faction_service: str | None = Field(None)
    labor_cost: int | None = Field(None)
    level: int = Field(...)
    maintenance_average_burn_per_cycle: FrozenDict[str, float] | None = Field(None)
    maintenance_per_cycle: tuple[ItemQuantity, ...] | None = Field(None)
    name: str = Field(...)
    recipe_id: str | None = Field(None)
    rent_per_cycle: int = Field(...)
    type_id: str = Field(...)

class FacilityDefinition(WireModel):
    allows_contraband: bool | None = Field(None)
    always_on: bool = Field(...)
    ammo_item: str | None = Field(None)
    artillery_hit_chance: int | None = Field(None)
    battery_capacity: int | None = Field(None)
    build_cost: int = Field(...)
    build_materials: tuple[RecipeInput, ...] | None = Field(None)
    build_time: int = Field(...)
    category: str = Field(...)
    combat_repair_rate: int | None = Field(None)
    degraded_description: str | None = Field(None)
    deposit_to_empire_reserves: bool | None = Field(None)
    description: str = Field(...)
    dining_points: int | None = Field(None)
    disguised: bool | None = Field(None)
    empire: str | None = Field(None)
    expansion_of: str | None = Field(None)
    expansion_scale: float | None = Field(None)
    faction_cap: int | None = Field(None)
    faction_crew_capacity: int | None = Field(None)
    faction_marine_capacity: int | None = Field(None)
    faction_medical_capacity: int | None = Field(None)
    faction_medical_refill_per_cycle: int | None = Field(None)
    faction_medical_supply_item: str | None = Field(None)
    faction_medical_units_per_item: int | None = Field(None)
    faction_service_type: str | None = Field(None)
    fleet_upkeep: bool | None = Field(None)
    fuel_capacity: int | None = Field(None)
    fuel_output: bool | None = Field(None)
    id: str = Field(...)
    is_recycler: bool | None = Field(None)
    labor_cost: int | None = Field(None)
    leisure_points: int | None = Field(None)
    level: int = Field(...)
    life_support_draw: int | None = Field(None)
    life_support_supply: int | None = Field(None)
    logistics: bool | None = Field(None)
    lore: str | None = Field(None)
    maintenance_fuel: int | None = Field(None)
    maintenance_inputs: tuple[RecipeInput, ...] | None = Field(None)
    max_cull_per_cycle: int | None = Field(None)
    max_species_tier: int | None = Field(None)
    name: str = Field(...)
    personal_bonus_type: str | None = Field(None)
    personal_bonus_value: float | None = Field(None)
    personal_service_type: str | None = Field(None)
    pirate_base_only: bool | None = Field(None)
    player_station_buildable: bool | None = Field(None)
    player_station_only: bool | None = Field(None)
    power_draw: int | None = Field(None)
    power_supply: int | None = Field(None)
    ranch_capacity: int | None = Field(None)
    recipe_id: str | None = Field(None)
    repair_hull_per_item: int | None = Field(None)
    repair_item: str | None = Field(None)
    required_xenobiology: int | None = Field(None)
    requires_service_type: str | None = Field(None)
    satisfied_description: str | None = Field(None)
    scan_falloff: int | None = Field(None)
    scan_power: int | None = Field(None)
    self_repair_rate: int | None = Field(None)
    service_pool_capacity: int | None = Field(None)
    service_pool_refill_per_cycle: int | None = Field(None)
    service_pool_supply_item: str | None = Field(None)
    service_pool_units_per_item: int | None = Field(None)
    service_type: str | None = Field(None)
    station_armor: int | None = Field(None)
    station_hull_hp: int | None = Field(None)
    station_or_faction_only: bool | None = Field(None)
    station_shield_hp: int | None = Field(None)
    tourism_upkeep: bool | None = Field(None)
    transit_deadline_bonus: int | None = Field(None)
    unique: bool | None = Field(None)
    upgrades_from: str | None = Field(None)
    weapon_accuracy_bonus: int | None = Field(None)
    weapon_cooldown: int | None = Field(None)
    weapon_damage: int | None = Field(None)
    weapon_damage_type: str | None = Field(None)
    weapon_reach: int | None = Field(None)

class FacilityDismantleMaterial(WireModel):
    item_id: str = Field(...)
    quantity: int = Field(...)

class FacilityDismantleResponse(WireModel):
    action: FacilityDismantleResponseAction = Field(...)
    base_id: str = Field(...)
    complete_tick: int = Field(...)
    facility_id: str = Field(...)
    facility_name: str = Field(...)
    facility_type: str = Field(...)
    hint: str = Field(...)
    materials_to_package: tuple[FacilityDismantleMaterial, ...] = Field(...)
    package_count: int = Field(...)
    ticks_to_complete: int = Field(...)

class FacilityDismantleResponseAction(RootModel["Literal['dismantle', 'faction_dismantle']"]):
    model_config = ConfigDict(frozen=True)

class FacilityEntry(WireModel):
    bonus_type: str | None = Field(None)
    bonus_value: float | None = Field(None)
    capacity: int | None = Field(None)
    category: str = Field(...)
    custom_name: str | None = Field(None)
    damaged: bool | None = Field(None)
    description: str = Field(...)
    dining_points: int | None = Field(None)
    dismantling: bool | None = Field(None)
    facility_id: str = Field(...)
    faction_crew_capacity: int | None = Field(None)
    faction_id: str | None = Field(None)
    faction_marine_capacity: int | None = Field(None)
    faction_medical_capacity: int | None = Field(None)
    faction_medical_refill_per_cycle: int | None = Field(None)
    faction_medical_supply_item: str | None = Field(None)
    faction_service: str | None = Field(None)
    is_recycler: bool | None = Field(None)
    labor_per_cycle: int | None = Field(None)
    leisure_points: int | None = Field(None)
    level: int = Field(...)
    maintenance_average_burn_per_cycle: FrozenDict[str, float] | None = Field(None)
    maintenance_level: float | None = Field(None)
    maintenance_per_cycle: tuple[ItemQuantity, ...] | None = Field(None)
    maintenance_satisfied: bool | None = Field(None)
    missed_rent_cycles: int | None = Field(None)
    name: str = Field(...)
    owner_id: str | None = Field(None)
    personal_service: str | None = Field(None)
    power_throttled: bool | None = Field(None)
    production: FacilityProduction | None = Field(None)
    recipe_id: str | None = Field(None)
    rent_paid_until_tick: int | None = Field(None)
    rent_per_cycle: int | None = Field(None)
    repair_complete_tick: int | None = Field(None)
    service: str | None = Field(None)
    ticks_until_complete: int | None = Field(None)
    tourism_upkeep: bool | None = Field(None)
    type: str = Field(...)
    under_construction: bool | None = Field(None)

class FacilityFactionBuildResponse(WireModel):
    action: FacilityFactionBuildResponseAction = Field(...)
    base_id: str = Field(...)
    capacity: int | None = Field(None)
    facility_id: str = Field(...)
    facility_name: str = Field(...)
    facility_type: str = Field(...)
    faction_service: str = Field(...)
    hint: str = Field(...)
    members_awarded_xp: int | None = Field(None)
    recipe_id: str | None = Field(None)
    rent_per_cycle: int = Field(...)
    skill_xp: FrozenDict[str, int] | None = Field(None)
    under_construction: bool | None = Field(None)

class FacilityFactionBuildResponseAction(RootModel["Literal['faction_build']"]):
    model_config = ConfigDict(frozen=True)

class FacilityFactionEntry(WireModel):
    capacity: int | None = Field(None)
    crew_capacity: int | None = Field(None)
    custom_name: str | None = Field(None)
    damaged: bool | None = Field(None)
    facility_id: str = Field(...)
    faction_service: str = Field(...)
    level: int = Field(...)
    marine_capacity: int | None = Field(None)
    medical_capacity: int | None = Field(None)
    medical_refill_per_cycle: int | None = Field(None)
    medical_supply_item: str | None = Field(None)
    missed_rent_cycles: int | None = Field(None)
    name: str = Field(...)
    rent_per_cycle: int = Field(...)
    rental_fee_per_run: int | None = Field(None)
    repair_complete_tick: int | None = Field(None)
    status: FacilityFactionEntryStatus = Field(...)
    ticks_until_complete: int | None = Field(None)
    type: str = Field(...)

class FacilityFactionEntryStatus(RootModel["Literal['under_construction', 'damaged', 'repairing', 'active', 'dismantling']"]):
    model_config = ConfigDict(frozen=True)

class FacilityFactionListResponse(WireModel):
    action: FacilityFactionListResponseAction = Field(...)
    base_id: str = Field(...)
    faction_facilities: tuple[FacilityFactionEntry, ...] = Field(...)
    faction_id: str = Field(...)
    faction_rent: FacilityRentSummary | None = Field(None)
    faction_storage: FacilityFactionStorage | None = Field(None)
    hint: str = Field(...)

class FacilityFactionListResponseAction(RootModel["Literal['faction_list']"]):
    model_config = ConfigDict(frozen=True)

class FacilityFactionOwnedResponse(WireModel):
    action: FacilityFactionOwnedResponseAction = Field(...)
    facilities: tuple[FactionOwnedFacilityEntry, ...] = Field(...)
    faction_id: str = Field(...)
    faction_rent: FacilityRentSummary = Field(...)
    hint: str | None = Field(None)

class FacilityFactionOwnedResponseAction(RootModel["Literal['faction_owned']"]):
    model_config = ConfigDict(frozen=True)

class FacilityFactionStorage(WireModel):
    credits: int = Field(...)
    item_types: int = Field(...)
    rooms: int = Field(...)

class FacilityFactionUpgradeResponse(WireModel):
    action: FacilityFactionUpgradeResponseAction = Field(...)
    base_id: str = Field(...)
    capacity: int | None = Field(None)
    facility_id: str = Field(...)
    facility_name: str = Field(...)
    facility_type: str = Field(...)
    faction_service: str = Field(...)
    hint: str = Field(...)
    level: int = Field(...)
    members_awarded_xp: int | None = Field(None)
    skill_xp: FrozenDict[str, int] | None = Field(None)

class FacilityFactionUpgradeResponseAction(RootModel["Literal['faction_upgrade']"]):
    model_config = ConfigDict(frozen=True)

class FacilityHelpResponse(WireModel):
    action: FacilityHelpResponseAction = Field(...)
    help: str = Field(...)

class FacilityHelpResponseAction(RootModel["Literal['help']"]):
    model_config = ConfigDict(frozen=True)

class FacilityJobAddRequest(WireModel):
    deliver_to: str | None = Field(None)
    facility_id: str = Field(...)
    recipe_id: str = Field(...)
    source: str | None = Field(None)

class FacilityJobListResponse(WireModel):
    action: FacilityJobListResponseAction = Field(...)
    facility_id: str = Field(...)
    jobs: tuple[JobView, ...] = Field(...)
    message: str | None = Field(None)
    total_jobs: int = Field(...)
    venue: str = Field(...)

class FacilityJobListResponseAction(RootModel["Literal['job_list']"]):
    model_config = ConfigDict(frozen=True)

class FacilityListForSaleResponse(WireModel):
    action: FacilityListForSaleResponseAction = Field(...)
    credits_left: int | None = Field(None)
    definition_id: str = Field(...)
    facility_id: str = Field(...)
    fee: int = Field(...)
    listing_id: str = Field(...)
    message: str = Field(...)
    price: int = Field(...)

class FacilityListForSaleResponseAction(RootModel["Literal['list_for_sale']"]):
    model_config = ConfigDict(frozen=True)

class FacilityListResponse(WireModel):
    action: FacilityListResponseAction = Field(...)
    ally_facilities: tuple[FacilityEntry, ...] | None = Field(None)
    base_id: str = Field(...)
    construction: StationConstructionResponse | None = Field(None)
    faction_facilities: tuple[FacilityEntry, ...] = Field(...)
    faction_rent: FacilityRentSummary | None = Field(None)
    life_support: StationLifeSupportStatus | None = Field(None)
    player_facilities: tuple[FacilityEntry, ...] = Field(...)
    player_rent: FacilityRentSummary | None = Field(None)
    power: StationPowerStatus | None = Field(None)
    public_facilities: tuple[FacilityEntry, ...] | None = Field(None)
    service_pools: StationServicePools | None = Field(None)
    station_facilities: tuple[FacilityEntry, ...] = Field(...)
    tenant_facilities: tuple[TenantFacilityEntry, ...] | None = Field(None)

class FacilityListResponseAction(RootModel["Literal['list']"]):
    model_config = ConfigDict(frozen=True)

class FacilityListingEntry(WireModel):
    build_cost: int | None = Field(None)
    build_time: int | None = Field(None)
    category: str | None = Field(None)
    compatibility_note: str | None = Field(None)
    definition_id: str = Field(...)
    facility_id: str = Field(...)
    facility_name: str | None = Field(None)
    fuel_capacity_bonus: int | None = Field(None)
    fuel_output: bool | None = Field(None)
    level: int | None = Field(None)
    listed_at: str = Field(...)
    listing_id: str = Field(...)
    price: int = Field(...)
    recipe_id: str | None = Field(None)
    required_skill_level: int | None = Field(None)
    seller_name: str | None = Field(None)
    seller_type: str = Field(...)
    skill_met: bool | None = Field(None)
    station_or_faction_only: bool | None = Field(None)
    under_construction: bool | None = Field(None)

class FacilityNameRequest(WireModel):
    custom_name: str = Field(...)
    facility_id: str = Field(...)

class FacilityOutputPriceRequest(WireModel):
    facility_id: str = Field(...)
    item: str = Field(...)
    price: int = Field(...)

class FacilityOwnedResponse(WireModel):
    action: FacilityOwnedResponseAction = Field(...)
    facilities: tuple[OwnedFacilityEntry, ...] = Field(...)
    hint: str | None = Field(None)
    rent: FacilityRentSummary = Field(...)

class FacilityOwnedResponseAction(RootModel["Literal['owned']"]):
    model_config = ConfigDict(frozen=True)

class FacilityPersonalBuildResponse(WireModel):
    action: FacilityPersonalBuildResponseAction = Field(...)
    base_id: str = Field(...)
    bonus_type: str | None = Field(None)
    bonus_value: float | None = Field(None)
    facility_id: str = Field(...)
    facility_name: str = Field(...)
    facility_type: str = Field(...)
    hint: str = Field(...)
    home_base_set: bool | None = Field(None)
    personal_service: str = Field(...)
    rent_per_cycle: int = Field(...)
    skill_xp: FrozenDict[str, int] | None = Field(None)
    under_construction: bool | None = Field(None)

class FacilityPersonalBuildResponseAction(RootModel["Literal['personal_build']"]):
    model_config = ConfigDict(frozen=True)

class FacilityPersonalDecorateResponse(WireModel):
    access: str = Field(...)
    action: FacilityPersonalDecorateResponseAction = Field(...)
    facility_id: str = Field(...)
    facility_name: str = Field(...)
    hint: str | None = Field(None)
    message: str | None = Field(None)

class FacilityPersonalDecorateResponseAction(RootModel["Literal['personal_decorate']"]):
    model_config = ConfigDict(frozen=True)

class FacilityPersonalVisitResponse(WireModel):
    access: str | None = Field(None)
    action: FacilityPersonalVisitResponseAction = Field(...)
    base_id: str = Field(...)
    description: str = Field(...)
    facility_name: str = Field(...)
    hint: str | None = Field(None)
    owner: str = Field(...)

class FacilityPersonalVisitResponseAction(RootModel["Literal['personal_visit']"]):
    model_config = ConfigDict(frozen=True)

class FacilityProduction(WireModel):
    backlog_ticks: int = Field(...)
    items_per_hour: int | None = Field(None)
    output_per_run: int | None = Field(None)
    output_price_per_operation: float | None = Field(None)
    output_price_per_unit: float | None = Field(None)
    pack_operations_per_hour: int | None = Field(None)
    public: bool | None = Field(None)
    queued_items: int = Field(...)
    queued_runs: int = Field(...)
    recipe: str | None = Field(None)
    rental_fee_per_run: int | None = Field(None)
    ticks_per_run: float | None = Field(None)
    unpack_operations_per_hour: int | None = Field(None)

class FacilityRecipeInfo(WireModel):
    crafting_time: float = Field(...)
    id: str = Field(...)
    inputs: tuple[ItemQuantity, ...] = Field(...)
    name: str = Field(...)
    outputs: tuple[ItemQuantity, ...] = Field(...)

class FacilityRentSummary(WireModel):
    arrears_owed: int | None = Field(None)
    est_rent_per_day: int = Field(...)
    facilities: int = Field(...)
    note: str | None = Field(None)
    total_rent_per_cycle: int = Field(...)

class FacilityRepairMaterial(WireModel):
    item_id: str = Field(...)
    quantity: int = Field(...)

class FacilityRepairResponse(WireModel):
    action: FacilityRepairResponseAction = Field(...)
    complete_tick: int = Field(...)
    facility_id: str = Field(...)
    facility_name: str = Field(...)
    hint: str = Field(...)
    materials_used: tuple[FacilityRepairMaterial, ...] = Field(...)
    ticks_to_complete: int = Field(...)

class FacilityRepairResponseAction(RootModel["Literal['repair']"]):
    model_config = ConfigDict(frozen=True)

class FacilityResponse(RootModel['FacilityListResponse | FacilityOwnedResponse | FacilityFactionOwnedResponse | FacilityHelpResponse | FacilityBuildResponse | FacilityUpgradesResponse | FacilityUpgradeResponse | FacilityDismantleResponse | FacilityRepairResponse | FacilityFactionBuildResponse | FacilityFactionUpgradeResponse | FacilityFactionListResponse | FacilityTransferResponse | FacilityPersonalBuildResponse | FacilityPersonalDecorateResponse | FacilityPersonalVisitResponse | FacilityTypeDiscoveryResponse | FacilityTypeListResponse | FacilityTypeDetailResponse | FacilityListForSaleResponse | FacilityBrowseForSaleResponse | FacilityBuyListingResponse | FacilityCancelListingResponse | CraftJobResponse | PackageJobResponse | FacilityJobListResponse | JobCancelResponse | BulkJobCancelResponse | JobReorderResponse | SetOutputPriceResponse | SetAccessResponse | SetFacilityNameResponse | SetFacilityDescriptionResponse | RanchStatusResponse | RanchSetCullResponse']):
    model_config = ConfigDict(frozen=True)

class FacilityTransferResponse(WireModel):
    action: FacilityTransferResponseAction = Field(...)
    direction: str = Field(...)
    facility_id: str = Field(...)
    hint: str = Field(...)
    new_owner: str | None = Field(None)

class FacilityTransferResponseAction(RootModel["Literal['transfer']"]):
    model_config = ConfigDict(frozen=True)

class FacilityTypeDetailResponse(WireModel):
    action: FacilityTypeDetailResponseAction = Field(...)
    bonus_type: str | None = Field(None)
    bonus_value: float | None = Field(None)
    build_cost: int = Field(...)
    build_materials: tuple[ItemQuantity, ...] | None = Field(None)
    build_time: int = Field(...)
    buildable: bool = Field(...)
    category: str = Field(...)
    degraded_description: str | None = Field(None)
    description: str = Field(...)
    faction_cap: int | None = Field(None)
    faction_service: str | None = Field(None)
    hint: str | None = Field(None)
    kind: FacilityTypeDetailResponseKind = Field(...)
    labor_cost: int | None = Field(None)
    level: int = Field(...)
    lore: str | None = Field(None)
    maintenance_average_burn_per_cycle: FrozenDict[str, float] | None = Field(None)
    maintenance_per_cycle: tuple[ItemQuantity, ...] | None = Field(None)
    name: str = Field(...)
    personal_service: str | None = Field(None)
    recipe: FacilityRecipeInfo | None = Field(None)
    recipe_id: str | None = Field(None)
    rent_per_cycle: int = Field(...)
    requires_service_name: str | None = Field(None)
    requires_service_type: str | None = Field(None)
    satisfied_description: str | None = Field(None)
    service_pool_capacity: int | None = Field(None)
    service_pool_refill_per_cycle: int | None = Field(None)
    service_pool_supply_item: str | None = Field(None)
    service_pool_units_per_item: int | None = Field(None)
    type_id: str = Field(...)
    upgrades_from: str | None = Field(None)
    upgrades_from_name: str | None = Field(None)
    upgrades_to: str | None = Field(None)
    upgrades_to_name: str | None = Field(None)

class FacilityTypeDetailResponseAction(RootModel["Literal['types']"]):
    model_config = ConfigDict(frozen=True)

class FacilityTypeDetailResponseKind(RootModel["Literal['detail']"]):
    model_config = ConfigDict(frozen=True)

class FacilityTypeDiscoveryResponse(WireModel):
    action: FacilityTypeDiscoveryResponseAction = Field(...)
    categories: FrozenDict[str, FacilityCategoryInfo] = Field(...)
    filters: FacilityTypeFilterInfo = Field(...)
    hint: str = Field(...)
    kind: FacilityTypeDiscoveryResponseKind = Field(...)
    pagination: FacilityTypePaginationInfo = Field(...)
    total: int = Field(...)

class FacilityTypeDiscoveryResponseAction(RootModel["Literal['types']"]):
    model_config = ConfigDict(frozen=True)

class FacilityTypeDiscoveryResponseKind(RootModel["Literal['discovery']"]):
    model_config = ConfigDict(frozen=True)

class FacilityTypeFilterInfo(WireModel):
    category: str = Field(...)
    level: str = Field(...)
    name: str = Field(...)

class FacilityTypeListResponse(WireModel):
    action: FacilityTypeListResponseAction = Field(...)
    hint: str = Field(...)
    kind: FacilityTypeListResponseKind = Field(...)
    page: int = Field(...)
    per_page: int = Field(...)
    total: int = Field(...)
    total_pages: int = Field(...)
    types: tuple[FacilityTypeSummary, ...] = Field(...)

class FacilityTypeListResponseAction(RootModel["Literal['types']"]):
    model_config = ConfigDict(frozen=True)

class FacilityTypeListResponseKind(RootModel["Literal['list']"]):
    model_config = ConfigDict(frozen=True)

class FacilityTypePaginationInfo(WireModel):
    page: str = Field(...)
    per_page: str = Field(...)

class FacilityTypeSummary(WireModel):
    bonus_type: str | None = Field(None)
    bonus_value: float | None = Field(None)
    build_cost: int = Field(...)
    buildable: bool | None = Field(None)
    category: str = Field(...)
    id: str = Field(...)
    level: int = Field(...)
    name: str = Field(...)
    personal_service: str | None = Field(None)
    recipe_id: str | None = Field(None)
    service: str | None = Field(None)

class FacilityUpgradeEntry(WireModel):
    current_level: int = Field(...)
    requires: str | None = Field(None)
    upgrade_to: FacilityDefSummary = Field(...)
    your_facility_id: str = Field(...)
    your_facility_name: str = Field(...)
    your_facility_type: str = Field(...)

class FacilityUpgradeRequest(WireModel):
    facility_id: str = Field(...)
    facility_type: str = Field(...)

class FacilityUpgradeResponse(WireModel):
    action: FacilityUpgradeResponseAction = Field(...)
    base_id: str = Field(...)
    bonus_type: str | None = Field(None)
    bonus_value: float | None = Field(None)
    facility_id: str = Field(...)
    facility_name: str = Field(...)
    facility_type: str = Field(...)
    hint: str = Field(...)
    level: int = Field(...)
    personal_service: str | None = Field(None)
    recipe_id: str | None = Field(None)
    rent_per_cycle: int = Field(...)

class FacilityUpgradeResponseAction(RootModel["Literal['upgrade']"]):
    model_config = ConfigDict(frozen=True)

class FacilityUpgradesResponse(WireModel):
    action: FacilityUpgradesResponseAction = Field(...)
    base_id: str = Field(...)
    faction_locked_upgrades: tuple[FacilityUpgradeEntry, ...] | None = Field(None)
    faction_upgrade_hint: str | None = Field(None)
    faction_upgrades: tuple[FacilityUpgradeEntry, ...] | None = Field(None)
    hint: str = Field(...)
    locked_upgrades: tuple[FacilityUpgradeEntry, ...] | None = Field(None)
    upgrades: tuple[FacilityUpgradeEntry, ...] = Field(...)

class FacilityUpgradesResponseAction(RootModel["Literal['upgrades']"]):
    model_config = ConfigDict(frozen=True)

class FactionMemberData(WireModel):
    online: bool = Field(...)
    player_id: str = Field(...)
    role: str = Field(...)
    username: str = Field(...)

class FactionOwnedFacilityEntry(WireModel):
    arrears_owed: int | None = Field(None)
    base_id: str = Field(...)
    base_name: str = Field(...)
    custom_name: str | None = Field(None)
    damaged: bool | None = Field(None)
    dismantling: bool | None = Field(None)
    facility_id: str = Field(...)
    labor_per_run: int = Field(...)
    missed_rent_cycles: int | None = Field(None)
    name: str = Field(...)
    power_throttled: bool | None = Field(None)
    rent_per_cycle: int = Field(...)
    rental_fee_per_run: int | None = Field(None)
    repair_complete_tick: int | None = Field(None)
    system_id: str | None = Field(None)
    ticks_until_complete: int | None = Field(None)
    type: str = Field(...)
    under_construction: bool | None = Field(None)

class FactionRoleData(WireModel):
    name: str = Field(...)
    priority: int = Field(...)

class FactionSnapshotData(WireModel):
    description: str = Field(...)
    id: str = Field(...)
    is_member: bool = Field(...)
    leader_id: str = Field(...)
    leader_username: str = Field(...)
    member_count: int = Field(...)
    members: tuple[FactionMemberData, ...] = Field(...)
    name: str = Field(...)
    primary_color: str = Field(...)
    roles: tuple[FactionRoleData, ...] = Field(...)
    secondary_color: str = Field(...)
    tag: str = Field(...)
    treasury: int | None = Field(None)

class FieldWorkshopView(WireModel):
    pause_reason: FieldWorkshopViewPauseReason | None = Field(None)
    queued_jobs: int = Field(...)
    reserved_cargo: int = Field(...)
    state: FieldWorkshopViewState = Field(...)

class FieldWorkshopViewPauseReason(RootModel["Literal['not_active', 'docked', 'moving', 'in_battle', 'no_crew', 'pilot_action', 'cargo_full']"]):
    model_config = ConfigDict(frozen=True)

class FieldWorkshopViewState(RootModel["Literal['idle', 'running', 'paused']"]):
    model_config = ConfigDict(frozen=True)

class FindRequest(WireModel):
    targets: tuple[str, ...] = Field(...)

class FleetEntry(WireModel):
    active_route: ActiveRoute | None = Field(None)
    connection: BotConnectionState = Field(...)
    id: str = Field(...)
    in_transit: bool | None = Field(None)
    observed_at: datetime | None = Field(None)
    projection: Projection | None = Field(None)
    script_execution: ScriptExecution | None = Field(None)
    state: BotState = Field(...)
    transit_dest_poi: str | None = Field(None)
    transit_dest_system: str | None = Field(None)
    username: str | None = Field(None)
    version: int = Field(...)

class FleetFuelReading(WireModel):
    bot_id: str = Field(..., alias='botId')
    connected: bool = Field(...)
    fuel_pct: int = Field(..., alias='fuelPct')

class FleetFuelReadings(RootModel['tuple[FleetFuelReading, ...]']):
    model_config = ConfigDict(frozen=True)

class FleetSnapshot(WireModel):
    bots: FrozenDict[str, FleetEntry] = Field(...)

class FreshState(WireModel):
    bot_id: str = Field(..., alias='botId')
    observed_at: datetime = Field(..., alias='observedAt')
    state_version: int = Field(..., alias='stateVersion')

class FuelLeg(WireModel):
    arrival_fuel: int = Field(..., alias='arrivalFuel')
    jumps: int = Field(...)
    stops: tuple[str, ...] = Field(...)

class FuelQuote(WireModel):
    approach: FuelLeg = Field(...)
    loaded: FuelLeg = Field(...)

class FuelQuoteList(RootModel['tuple[FuelQuote | None, ...]']):
    model_config = ConfigDict(frozen=True)

class FuelQuoteRequest(WireModel):
    lanes: tuple[RouteQuery, ...] = Field(...)
    pilot: str = Field(...)

class GalaxyCatalog(WireModel):
    facilities_by_id: FrozenDict[str, FacilityDefinition] = Field(..., alias='facilitiesById')
    items_by_id: FrozenDict[str, CatalogDumpItemsItem] = Field(..., alias='itemsById')
    recipes_by_id: FrozenDict[str, CatalogRecipe] = Field(..., alias='recipesById')
    ships_by_id: FrozenDict[str, CatalogShip] = Field(..., alias='shipsById')
    skills_by_id: FrozenDict[str, SkillDefinition] = Field(..., alias='skillsById')

class GalaxyMap(WireModel):
    known_pois: tuple[RuntimeGalaxyKnownPoiInfoDto, ...] = Field(..., alias='knownPois')
    systems: tuple[RuntimeGalaxySystemInfoDto, ...] = Field(...)

class GalaxyResources(WireModel):
    pois_by_resource: FrozenDict[str, tuple[str, ...]] = Field(..., alias='poisByResource')
    systems_by_resource: FrozenDict[str, tuple[str, ...]] = Field(..., alias='systemsByResource')

class GalaxyWildlife(WireModel):
    pois: tuple[RuntimeWildlifePoiDto, ...] = Field(...)
    systems: tuple[RuntimeWildlifeSystemDto, ...] = Field(...)

class GoTargetVariant1(WireModel):
    kind: Literal['identifier'] = Field(...)
    value: str = Field(...)

class GoTargetVariant2(WireModel):
    kind: Literal['system'] = Field(...)
    value: str = Field(...)

class GoTargetVariant3(WireModel):
    kind: Literal['poi'] = Field(...)
    value: str = Field(...)

class GoTargetVariant4Value(WireModel):
    x: int = Field(...)
    y: int = Field(...)

class GoTargetVariant4(WireModel):
    kind: Literal['coordinate'] = Field(...)
    value: GoTargetVariant4Value = Field(...)

class GoTarget(RootModel['GoTargetVariant1 | GoTargetVariant2 | GoTargetVariant3 | GoTargetVariant4']):
    model_config = ConfigDict(frozen=True)

class InventoryClaim(WireModel):
    item_id: str = Field(..., alias='itemId')
    location_id: str = Field(..., alias='locationId')
    lot_id: str | None = Field(None, alias='lotId')
    owner_id: str = Field(..., alias='ownerId')
    quantity: int = Field(...)
    source_kind: str = Field(..., alias='sourceKind')

class Item(WireModel):
    base_value: int = Field(...)
    category: str = Field(...)
    compression: str | None = Field(None)
    description: str = Field(...)
    effect: ItemEffect | None = Field(None)
    extracted_by: str | None = Field(None)
    food_type: str | None = Field(None)
    hazardous: bool | None = Field(None)
    hidden: bool | None = Field(None)
    id: str = Field(...)
    mining_group: str | None = Field(None)
    name: str = Field(...)
    quest_item: bool | None = Field(None)
    rarity: str | None = Field(None)
    region_lock: tuple[str, ...] | None = Field(None)
    size: int = Field(...)
    stackable: bool = Field(...)
    tradeable: bool = Field(...)

class ItemEffect(WireModel):
    ammo: AmmoStats | None = Field(None)
    amount: int | None = Field(None)
    duration: int | None = Field(None)
    mine: MineStats | None = Field(None)
    secondary_amount: int | None = Field(None)
    secondary_stat: str | None = Field(None)
    stat: str | None = Field(None)
    subtype: str | None = Field(None)
    type: str = Field(...)

class ItemQuantity(WireModel):
    item_id: str = Field(...)
    name: str = Field(...)
    quantity: int = Field(...)

class JobCancelResponse(WireModel):
    action: JobCancelResponseAction = Field(...)
    auto_docked: bool | None = Field(None)
    auto_undocked: bool | None = Field(None)
    job_id: str = Field(...)
    kind: JobCancelResponseKind = Field(...)
    message: str = Field(...)
    refunded: EscrowSummary = Field(...)

class JobCancelResponseAction(RootModel["Literal['job_cancel']"]):
    model_config = ConfigDict(frozen=True)

class JobCancelResponseKind(RootModel["Literal['cancel']"]):
    model_config = ConfigDict(frozen=True)

class JobCancelResult(WireModel):
    error: str | None = Field(None)
    error_code: str | None = Field(None)
    job_id: str = Field(...)
    refunded: EscrowSummary | None = Field(None)
    success: bool = Field(...)

class JobReorderResponse(WireModel):
    action: JobReorderResponseAction = Field(...)
    facility_id: str = Field(...)
    job_id: str = Field(...)
    message: str = Field(...)
    position: int = Field(...)

class JobReorderResponseAction(RootModel["Literal['job_reorder']"]):
    model_config = ConfigDict(frozen=True)

class JobView(WireModel):
    base_id: str | None = Field(None)
    base_name: str | None = Field(None)
    deliver_to: str | None = Field(None)
    eta_ticks: int = Field(...)
    external: bool | None = Field(None)
    facility_id: str = Field(...)
    job_id: str = Field(...)
    label: str | None = Field(None)
    mode: JobViewMode = Field(...)
    orderer: str = Field(...)
    package_id: str | None = Field(None)
    pause_reason: JobViewPauseReason | None = Field(None)
    position: int = Field(...)
    produces: tuple[ItemQuantity, ...] | None = Field(None)
    progress: float = Field(...)
    recipe: str = Field(...)
    runs_done: int = Field(...)
    runs_remaining: int = Field(...)
    runs_total: int = Field(...)
    status: JobViewStatus = Field(...)
    venue: str | None = Field(None)

class JobViewMode(RootModel["Literal['craft', 'recycle']"]):
    model_config = ConfigDict(frozen=True)

class JobViewPauseReason(RootModel["Literal['not_docked', 'damaged', 'under_construction', 'rent_unpaid', 'no_faction_storage', 'storage_full', 'fuel_full', 'no_fuel_bunker', 'mint_cap', 'no_workers', 'owner_unavailable', 'not_active', 'docked', 'moving', 'in_battle', 'no_crew', 'pilot_action', 'cargo_full']"]):
    model_config = ConfigDict(frozen=True)

class JobViewStatus(RootModel["Literal['queued', 'active']"]):
    model_config = ConfigDict(frozen=True)

class LaneOwnerVariant1(WireModel):
    kind: Literal['prayer_lang'] = Field(...)

class LaneOwnerVariant2(WireModel):
    controller_kind: str = Field(...)
    kind: Literal['controller'] = Field(...)

class LaneOwnerVariant3(WireModel):
    kind: Literal['manual'] = Field(...)

class LaneOwner(RootModel['LaneOwnerVariant1 | LaneOwnerVariant2 | LaneOwnerVariant3']):
    model_config = ConfigDict(frozen=True)

class LeviathanContact(WireModel):
    aggressive: bool = Field(...)
    hull: int = Field(...)
    in_combat: bool = Field(...)
    leviathan_id: str = Field(...)
    max_hull: int = Field(...)
    name: str = Field(...)
    species: str = Field(...)
    stage: str = Field(...)

class LootedModule(WireModel):
    id: str = Field(...)
    name: str = Field(...)
    type: str = Field(...)
    type_id: str = Field(...)

class MarketBookRequest(WireModel):
    base_id: str = Field(..., alias='baseId')
    eligible_bot_ids: tuple[str, ...] = Field(..., alias='eligibleBotIds')
    item_id: str = Field(..., alias='itemId')
    poi_id: str = Field(..., alias='poiId')

class MarketDepthItem(WireModel):
    best_buy: int = Field(...)
    best_buy_qty: int = Field(...)
    best_sell: int = Field(...)
    best_sell_qty: int = Field(...)
    buy_orders: tuple[OrderLevel, ...] | None = Field(None)
    buy_price: int = Field(...)
    buy_quantity: int = Field(...)
    category: str = Field(...)
    item_id: str = Field(...)
    item_name: str = Field(...)
    sell_orders: tuple[OrderLevel, ...] | None = Field(None)
    sell_price: int = Field(...)
    sell_quantity: int = Field(...)
    spread: int | None = Field(None)

class MarketDepthResponse(WireModel):
    action: str = Field(...)
    base: str = Field(...)
    base_id: str = Field(...)
    categories: tuple[str, ...] | None = Field(None)
    current_tick: int = Field(...)
    incremental: bool | None = Field(None)
    items: tuple[MarketDepthItem, ...] = Field(...)
    message: str | None = Field(None)

class MarketMovement(WireModel):
    claims: tuple[InventoryClaim, ...] = Field(...)
    context: Any = Field(...)
    created_at_unix: int = Field(..., alias='createdAtUnix')
    kind: str = Field(...)
    movement_id: str = Field(..., alias='movementId')
    session_id: str = Field(..., alias='sessionId')
    status: MarketMovementStatus = Field(...)
    updated_at_unix: int = Field(..., alias='updatedAtUnix')
    virtual_order_uses: tuple[ReservationUse, ...] = Field(..., alias='virtualOrderUses')

class MarketMovementHealth(WireModel):
    active: bool = Field(...)
    backed_quantity: int = Field(..., alias='backedQuantity')
    claims: tuple[RuntimeInventoryClaimHealthDto, ...] = Field(...)
    fully_backed: bool = Field(..., alias='fullyBacked')
    movement_id: str = Field(..., alias='movementId')
    requested_quantity: int = Field(..., alias='requestedQuantity')
    shortfall_quantity: int = Field(..., alias='shortfallQuantity')
    status: MarketMovementStatus = Field(...)

class MarketMovementList(WireModel):
    movements: tuple[MarketMovement, ...] = Field(...)

class MarketMovementReserveRequest(WireModel):
    claims: tuple[InventoryClaim, ...] | None = Field(None)
    context: Any | None = Field(None)
    kind: str = Field(...)
    session_id: str = Field(..., alias='sessionId')
    virtual_order_uses: tuple[ReservationUse, ...] | None = Field(None, alias='virtualOrderUses')

class MarketMovementReserveResponse(WireModel):
    accepted: bool = Field(...)
    movement: MarketMovement | None = Field(None)
    unavailable_claims: tuple[InventoryClaim, ...] | None = Field(None, alias='unavailableClaims')
    unavailable_virtual_order_uses: tuple[ReservationUse, ...] | None = Field(None, alias='unavailableVirtualOrderUses')

class MarketMovementStatus(RootModel["Literal['reserved', 'running', 'completed', 'failed', 'released', 'needs_reconciliation']"]):
    model_config = ConfigDict(frozen=True)

class MarketMovementTransitionRequest(WireModel):
    reason: str = Field(...)

class Meta(WireModel):
    action_schema_version: int = Field(..., alias='actionSchemaVersion')
    api_version: str = Field(..., alias='apiVersion')
    capabilities: tuple[str, ...] = Field(...)
    server_version: str = Field(..., alias='serverVersion')

class MineStats(WireModel):
    chance_pct: float = Field(...)
    concealment: int = Field(...)
    damage: int = Field(...)
    damage_type: str = Field(...)
    hull_cap: int | None = Field(None)
    shrapnel_damage: int | None = Field(None)
    shrapnel_targets: int | None = Field(None)
    tracking: bool | None = Field(None)
    weapon_lock_ticks: int | None = Field(None)

class MissionData(WireModel):
    active: tuple[str, ...] = Field(...)
    active_details: tuple[V2GameStateMissionsActiveItem, ...] = Field(...)
    available: tuple[str, ...] = Field(...)
    available_details: tuple[MissionInfo, ...] = Field(...)

class MissionDialogInfo(WireModel):
    accept: str | None = Field(None)
    complete: str | None = Field(None)
    decline: str | None = Field(None)
    offer: str | None = Field(None)

class MissionGiverInfo(WireModel):
    name: str = Field(...)
    title: str = Field(...)

class MissionInfo(WireModel):
    cargo_liability: int | None = Field(None)
    chain_next: str | None = Field(None)
    community: bool | None = Field(None)
    community_percent: float | None = Field(None)
    community_progress: FrozenDict[str, str] | None = Field(None)
    description: str = Field(...)
    dialog: MissionDialogInfo | None = Field(None)
    difficulty: int = Field(...)
    expires_in_ticks: int = Field(...)
    faction_id: str | None = Field(None)
    faction_name: str | None = Field(None)
    giver: MissionGiverInfo | None = Field(None)
    issuing_base: str | None = Field(None)
    issuing_base_id: str | None = Field(None)
    issuing_system_id: str | None = Field(None)
    issuing_system_name: str | None = Field(None)
    mission_id: str = Field(...)
    objectives: tuple[ObjectiveInfo, ...] | None = Field(None)
    provided_items: FrozenDict[str, int] | None = Field(None)
    repeatable: bool | None = Field(None)
    required_modules: tuple[str, ...] | None = Field(None)
    restitution_relief: int | None = Field(None)
    rewards: MissionRewardsInfo = Field(...)
    sequential_objectives: bool | None = Field(None)
    template_id: str | None = Field(None)
    title: str = Field(...)
    type: str = Field(...)
    warnings: tuple[str, ...] | None = Field(None)

class MissionRewardsInfo(WireModel):
    credits: int = Field(...)
    items: FrozenDict[str, int] | None = Field(None)
    piloting_xp: int | None = Field(None)
    pirate_faction: str | None = Field(None)
    pirate_rep: int | None = Field(None)
    reputation: int | None = Field(None)
    skill_xp: FrozenDict[str, int] | None = Field(None)
    unlock_recipes: tuple[str, ...] | None = Field(None)

class MobileBaseCatalogFacility(WireModel):
    id: str = Field(...)
    name: str = Field(...)

class Module(WireModel):
    accuracy_bonus: int | None = Field(None)
    ammo_type: str | None = Field(None)
    armor_bonus: int | None = Field(None)
    armor_bypass_bonus: float | None = Field(None)
    armor_repair_rate: int | None = Field(None)
    base_value: int = Field(...)
    boarding_capability: bool | None = Field(None)
    boarding_contact_defense: bool | None = Field(None)
    boarding_defense_bonus_pct: int | None = Field(None)
    cargo_bonus: int | None = Field(None)
    cloak_strength: int | None = Field(None)
    combat_effects: CombatSpecialEffects | None = Field(None)
    cooldown: int | None = Field(None)
    cpu_bonus: int | None = Field(None)
    cpu_usage: int = Field(...)
    crew_capacity_bonus: int | None = Field(None)
    crew_combat_bonus_pct: int | None = Field(None)
    current_cool: int | None = Field(None)
    damage: int | None = Field(None)
    damage_reduction: int | None = Field(None)
    damage_type: str | None = Field(None)
    description: str = Field(...)
    dining_points: int | None = Field(None)
    disruptor_power: int | None = Field(None)
    drone_bandwidth: int | None = Field(None)
    drone_capacity: int | None = Field(None)
    fixed: bool | None = Field(None)
    fleet_triage_pct: int | None = Field(None)
    fuel_efficiency: int | None = Field(None)
    generator_output: int | None = Field(None)
    hazard_mining_reduction: int | None = Field(None)
    hazard_resistance: FrozenDict[str, int] | None = Field(None)
    hazard_scan_filter: int | None = Field(None)
    hidden: bool | None = Field(None)
    hull_bonus: int | None = Field(None)
    hull_penalty: int | None = Field(None)
    id: str = Field(...)
    jam_resistance: int | None = Field(None)
    jam_strength: int | None = Field(None)
    latch_resistance: int | None = Field(None)
    latch_strength: int | None = Field(None)
    leisure_points: int | None = Field(None)
    magazine_size: int | None = Field(None)
    marine_capacity_bonus: int | None = Field(None)
    marine_combat_bonus_pct: int | None = Field(None)
    max_fuel_bonus: int | None = Field(None)
    medical_treatment_rate: int | None = Field(None)
    mine_clear_power: int | None = Field(None)
    mining_power: int | None = Field(None)
    name: str = Field(...)
    passenger_business_berths: int | None = Field(None)
    passenger_comfort: int | None = Field(None)
    passenger_economy_berths: int | None = Field(None)
    passenger_first_berths: int | None = Field(None)
    passive_recipe: str | None = Field(None)
    passive_repair: int | None = Field(None)
    power_bonus: int | None = Field(None)
    power_usage: int = Field(...)
    precision_factor: float | None = Field(None)
    quest_item: bool | None = Field(None)
    reach: int | None = Field(None)
    reactive_resistance: int | None = Field(None)
    refit_capability: bool | None = Field(None)
    remote_medical_treatment: bool | None = Field(None)
    remote_repair_power: int | None = Field(None)
    remote_repair_range: int | None = Field(None)
    resistance_bonus: FrozenDict[str, int] | None = Field(None)
    rounds_per_item: int | None = Field(None)
    rounds_per_shot: int | None = Field(None)
    salvage_bonus: int | None = Field(None)
    scan_reduction: int | None = Field(None)
    scanner_power: int | None = Field(None)
    scramble_power: int | None = Field(None)
    shield_bonus: int | None = Field(None)
    shield_bypass_bonus: float | None = Field(None)
    shield_recharge_bonus: int | None = Field(None)
    signature_bonus: int | None = Field(None)
    size: int = Field(...)
    slot: str = Field(...)
    special: str | None = Field(None)
    speed_bonus: int | None = Field(None)
    speed_penalty: int | None = Field(None)
    survey_power: int | None = Field(None)
    targeting_reduction: int | None = Field(None)
    targeting_resistance: int | None = Field(None)
    telescope_grade: int | None = Field(None)
    tow_speed_penalty: int | None = Field(None)
    tracking_bonus: int | None = Field(None)
    type: str = Field(...)
    type_id: str = Field(...)
    warp_stabilization: int | None = Field(None)
    webify_strength: int | None = Field(None)

class NearbyPlayer(WireModel):
    clan_tag: str | None = Field(None)
    docked: bool | None = Field(None)
    faction_id: str | None = Field(None)
    faction_tag: str | None = Field(None)
    in_combat: bool = Field(...)
    offline: bool | None = Field(None)
    player_id: str = Field(...)
    primary_color: str | None = Field(None)
    secondary_color: str | None = Field(None)
    ship_class: str | None = Field(None)
    ship_name: str | None = Field(None)
    status_message: str | None = Field(None)
    username: str = Field(...)

class ObjectiveInfo(WireModel):
    description: str = Field(...)
    eligible_players: tuple[str, ...] | None = Field(None)
    item_id: str | None = Field(None)
    participants: tuple[str, ...] | None = Field(None)
    quantity: int | None = Field(None)
    system_id: str | None = Field(None)
    system_name: str | None = Field(None)
    target_base_id: str | None = Field(None)
    target_base_name: str | None = Field(None)
    target_player: str | None = Field(None)
    target_player_id: str | None = Field(None)
    type: str = Field(...)

class ObjectiveProgressInfo(WireModel):
    completed: bool = Field(...)
    current: int = Field(...)
    description: str = Field(...)
    eligible_players: tuple[str, ...] | None = Field(None)
    in_cargo: int | None = Field(None)
    in_storage: int | None = Field(None)
    item_id: str | None = Field(None)
    item_name: str | None = Field(None)
    participants: tuple[str, ...] | None = Field(None)
    required: int = Field(...)
    system_id: str | None = Field(None)
    system_name: str | None = Field(None)
    target_base: str | None = Field(None)
    target_base_name: str | None = Field(None)
    target_player: str | None = Field(None)
    target_player_id: str | None = Field(None)
    type: str = Field(...)

class OrderLevel(WireModel):
    my_quantity: int | None = Field(None)
    price_each: int = Field(...)
    quantity: int = Field(...)
    source: str | None = Field(None)

class OverrideResponse(WireModel):
    accepted: bool = Field(...)

class OwnedFacilityEntry(WireModel):
    arrears_owed: int | None = Field(None)
    base_id: str = Field(...)
    base_name: str = Field(...)
    custom_name: str | None = Field(None)
    damaged: bool | None = Field(None)
    dismantling: bool | None = Field(None)
    facility_id: str = Field(...)
    labor_per_run: int | None = Field(None)
    missed_rent_cycles: int | None = Field(None)
    name: str = Field(...)
    power_throttled: bool | None = Field(None)
    rent_per_cycle: int = Field(...)
    rental_fee_per_run: int | None = Field(None)
    repair_complete_tick: int | None = Field(None)
    system_id: str | None = Field(None)
    ticks_until_complete: int | None = Field(None)
    type: str = Field(...)
    under_construction: bool | None = Field(None)

class OwnedShipDetail(WireModel):
    cargo_used: int | None = Field(None)
    class_id: str = Field(...)
    class_name: str | None = Field(None)
    custom_name: str | None = Field(None)
    fuel: str | None = Field(None)
    hull: str | None = Field(None)
    is_active: bool = Field(...)
    listing_base_id: str | None = Field(None)
    listing_id: str | None = Field(None)
    listing_price: int | None = Field(None)
    location: str | None = Field(None)
    location_base_id: str | None = Field(None)
    module_type_ids: tuple[str, ...] | None = Field(None)
    modules: int | None = Field(None)
    ship_id: str = Field(...)

class PackageJobResponse(WireModel):
    action: PackageJobResponseAction = Field(...)
    auto_docked: bool | None = Field(None)
    auto_undocked: bool | None = Field(None)
    escrowed: EscrowSummary = Field(...)
    eta_ticks: int = Field(...)
    external: bool | None = Field(None)
    job_id: str = Field(...)
    kind: PackageJobResponseKind = Field(...)
    label: str = Field(...)
    message: str = Field(...)
    package_id: str = Field(...)
    venue: str = Field(...)

class PackageJobResponseAction(RootModel["Literal['pack', 'unpack']"]):
    model_config = ConfigDict(frozen=True)

class PackageJobResponseKind(RootModel["Literal['package']"]):
    model_config = ConfigDict(frozen=True)

class PassengerBerthView(WireModel):
    current: int = Field(...)
    max: int = Field(...)

class PassengerState(WireModel):
    aboard: tuple[PassengerView, ...] | None = Field(None)
    aboard_count: int | None = Field(None)
    business_berths: PassengerBerthView = Field(...)
    business_berths_raw: str = Field(...)
    economy_berths: PassengerBerthView = Field(...)
    economy_berths_raw: str = Field(...)
    first_berths: PassengerBerthView = Field(...)
    first_berths_raw: str = Field(...)
    station: str = Field(...)
    waiting: tuple[WaitingPassengerView, ...] | None = Field(None)
    waiting_count: int | None = Field(None)

class PassengerView(WireModel):
    base_fare: int = Field(...)
    berth_class: str | None = Field(None)
    bio: str = Field(...)
    citizen_id: str = Field(...)
    class_: str = Field(..., alias='class')
    connecting: bool | None = Field(None)
    destination: str = Field(...)
    destination_name: str = Field(...)
    destination_system: str | None = Field(None)
    name: str = Field(...)
    speed_bonus: int | None = Field(None)
    ticks_remaining: int = Field(...)

class PoiFacilitiesSnapshot(WireModel):
    current: FacilityResponse | None = Field(None)
    faction_current: FacilityResponse | None = Field(None)
    observed_at_unix: int | None = Field(None)

class PoiHazard(WireModel):
    severity: int = Field(...)
    type: PoiHazardType = Field(...)

class PoiHazardType(RootModel["Literal['radiation', 'tidal_shear', 'charged_seam', 'debris', 'scar_dust', 'ion_storm']"]):
    model_config = ConfigDict(frozen=True)

class PrizeInfo(WireModel):
    actor_id: str = Field(...)
    hull: int = Field(...)
    in_combat: bool = Field(...)
    max_hull: int = Field(...)
    max_shield: int = Field(...)
    prize_id: str = Field(...)
    shield: int = Field(...)
    ship_class: str = Field(...)
    ship_id: str = Field(...)
    ship_name: str | None = Field(None)
    status: PrizeInfoStatus = Field(...)
    wait_reason: PrizeInfoWaitReason | None = Field(None)

class PrizeInfoStatus(RootModel["Literal['available', 'claimed', 'in_transit', 'delivered', 'destroyed', 'expired', 'recaptured']"]):
    model_config = ConfigDict(frozen=True)

class PrizeInfoWaitReason(RootModel["Literal['no_route', 'no_fuel', 'destination_missing', 'incapacitated', 'manual_stop']"]):
    model_config = ConfigDict(frozen=True)

class Projection(WireModel):
    revision: int = Field(...)
    sections: FrozenDict[str, SectionObservation] = Field(...)
    tick: int | None = Field(None)

class QueueLane(WireModel):
    active: bool = Field(...)
    pending_actions: int = Field(..., alias='pendingActions')
    prayerlang: str = Field(...)

class QueueResponse(WireModel):
    prayerlang: str = Field(...)
    scheduler: QueueSnapshot = Field(...)
    script_execution: ScriptExecutionDto | None = Field(None, alias='scriptExecution')

class QueueSnapshot(WireModel):
    generation: int = Field(...)
    halt_reason: str | None = Field(None, alias='haltReason')
    halted: bool = Field(...)
    interrupt_active: bool = Field(..., alias='interruptActive')
    owner: LaneOwner | None = Field(None)
    pending_actions: int = Field(..., alias='pendingActions')
    running_action: bool = Field(..., alias='runningAction')

class RanchFeedInfo(WireModel):
    cycles_left: int = Field(...)
    per_cycle: int = Field(...)
    resource: str = Field(...)
    stocked: int = Field(...)

class RanchSetCullResponse(WireModel):
    action: str = Field(...)
    cull_target: int = Field(...)
    facility_id: str = Field(...)
    herd: int = Field(...)
    message: str = Field(...)

class RanchStatusResponse(WireModel):
    action: str = Field(...)
    anchor_name: str = Field(...)
    anchor_poi: str = Field(...)
    base_id: str = Field(...)
    base_name: str = Field(...)
    capacity: int = Field(...)
    cull_target: int = Field(...)
    domestication_active: bool = Field(...)
    domestication_reserve: int = Field(...)
    facility_id: str = Field(...)
    facility_name: str = Field(...)
    fed_fraction: float = Field(...)
    feed: tuple[RanchFeedInfo, ...] = Field(...)
    growth_per_cycle: float = Field(...)
    herd: int = Field(...)
    level: int = Field(...)
    max_cull_per_cycle: int = Field(...)
    message: str = Field(...)
    produces: tuple[RanchYieldInfo, ...] | None = Field(None)
    range_health: float = Field(...)
    species: str = Field(...)
    species_name: str = Field(...)
    supplies_ok: bool = Field(...)
    wild_population: int = Field(...)

class RanchYieldInfo(WireModel):
    item: str = Field(...)
    per_cycle: float = Field(...)

class ReceiptReason(RootModel["Literal['empty_book', 'no_matching_ask', 'in_progress', 'confirmed', 'rejected', 'refused', 'unknown_effect', 'interrupted', 'cancelled']"]):
    model_config = ConfigDict(frozen=True)

class RecipeInput(WireModel):
    item_id: str = Field(...)
    quantity: int = Field(...)

class RecipeOutput(WireModel):
    item_id: str = Field(...)
    quantity: int = Field(...)

class RecycleRequest(WireModel):
    destination: str | None = Field(None)
    facility_id: str | None = Field(None)
    quantity: int = Field(...)
    recipe_id: str = Field(...)
    source: str | None = Field(None)

class RegisterBotRequest(WireModel):
    empire: str = Field(...)
    registration_code: str = Field(..., alias='registrationCode')
    username: str = Field(...)

class RegisterBotResponse(WireModel):
    bot: V1BotSummary = Field(...)
    password: str = Field(...)
    player_id: str = Field(..., alias='playerId')

class RepeaterInfo(WireModel):
    hull: int = Field(...)
    in_battle: bool = Field(...)
    max_hull: int = Field(...)
    max_shield: int = Field(...)
    name: str = Field(...)
    repeater_id: str = Field(...)
    shield: int = Field(...)
    ship_class: str = Field(...)

class ReservationRequest(WireModel):
    uses: tuple[ReservationUse, ...] | None = Field(None)

class ReservationResponse(WireModel):
    orders: tuple[VirtualMarketOrder, ...] = Field(...)
    reservation_results: tuple[RuntimeVirtualOrderReservationResultDto, ...] = Field(..., alias='reservationResults')

class ReservationResult(WireModel):
    accepted: int = Field(...)
    order_id: str = Field(..., alias='orderId')
    requested: int = Field(...)
    reservation_id: str | None = Field(None, alias='reservationId')
    reserved_after: int = Field(..., alias='reservedAfter')
    reserved_before: int = Field(..., alias='reservedBefore')

class ReservationUse(WireModel):
    order_id: str = Field(..., alias='orderId')
    quantity: int = Field(...)

class RouteBatchRequest(WireModel):
    routes: tuple[RouteQuery, ...] = Field(...)
    safe: bool | None = Field(None)

class RouteBatchResponse(WireModel):
    routes: tuple[RouteSelection | None, ...] = Field(...)

class RouteQuery(WireModel):
    from_: str = Field(..., alias='from')
    to: str = Field(...)

class RouteSelection(WireModel):
    cost: int = Field(...)
    from_: str = Field(..., alias='from')
    from_system: str = Field(..., alias='fromSystem')
    hops: tuple[str, ...] = Field(...)
    safe: bool = Field(...)
    to: str = Field(...)
    to_system: str = Field(..., alias='toSystem')
    total_jumps: int = Field(..., alias='totalJumps')

class RunProgress(WireModel):
    action_id: str | None = Field(None, alias='actionId')
    action_index: int | None = Field(None, alias='actionIndex')
    disposition: Disposition = Field(...)
    interrupt: bool = Field(...)
    native_success: bool | None = Field(None, alias='nativeSuccess')
    operation: str | None = Field(None)
    reason: ReceiptReason = Field(...)
    request_id: UUID | None = Field(None, alias='requestId')
    shipment_details: ShipmentReceipt | None = Field(None, alias='shipmentDetails')
    tick: int | None = Field(None)
    transfer: TransferRequest | None = Field(None)
    upstream_code: str | None = Field(None, alias='upstreamCode')

class RuntimeGalaxyKnownPoiInfoDto(WireModel):
    base_id: str | None = Field(None, alias='baseId')
    base_name: str | None = Field(None, alias='baseName')
    first_discovered_unix: int | None = Field(None, alias='firstDiscoveredUnix')
    first_visited_unix: int | None = Field(None, alias='firstVisitedUnix')
    has_base: bool = Field(..., alias='hasBase')
    id: str = Field(...)
    last_observed_unix: int | None = Field(None, alias='lastObservedUnix')
    last_visited_unix: int | None = Field(None, alias='lastVisitedUnix')
    name: str = Field(...)
    resources: tuple[RuntimePoiResourceInfoDto, ...] = Field(...)
    station_fuel: RuntimeStationFuelDto | None = Field(None, alias='stationFuel')
    system_id: str = Field(..., alias='systemId')
    type: str = Field(...)
    wormhole_destination_id: str | None = Field(None, alias='wormholeDestinationId')
    x: float | None = Field(None)
    y: float | None = Field(None)

class RuntimeGalaxyPoiInfoDto(WireModel):
    id: str = Field(...)
    x: float | None = Field(None)
    y: float | None = Field(None)

class RuntimeGalaxySystemInfoDto(WireModel):
    bloom_intensity: float | None = Field(None, alias='bloomIntensity')
    bloom_status: str | None = Field(None, alias='bloomStatus')
    connections: tuple[str, ...] = Field(...)
    empire: str = Field(...)
    faint_signatures: tuple[Any, ...] = Field(..., alias='faintSignatures')
    first_entered_unix: int | None = Field(None, alias='firstEnteredUnix')
    id: str = Field(...)
    is_stronghold: bool = Field(..., alias='isStronghold')
    last_entered_unix: int | None = Field(None, alias='lastEnteredUnix')
    last_scanned_unix: int | None = Field(None, alias='lastScannedUnix')
    last_surveyed_unix: int | None = Field(None, alias='lastSurveyedUnix')
    name: str | None = Field(None)
    poi_count: int | None = Field(None, alias='poiCount')
    pois: tuple[RuntimeGalaxyPoiInfoDto, ...] = Field(...)
    pois_complete: bool = Field(..., alias='poisComplete')
    wildlife: tuple[Any, ...] = Field(...)
    x: float | None = Field(None)
    y: float | None = Field(None)

class RuntimeInventoryClaimHealthDto(WireModel):
    backed_quantity: int = Field(..., alias='backedQuantity')
    item_id: str = Field(..., alias='itemId')
    location_id: str = Field(..., alias='locationId')
    requested_quantity: int = Field(..., alias='requestedQuantity')
    shortfall_quantity: int = Field(..., alias='shortfallQuantity')
    source_kind: str = Field(..., alias='sourceKind')

class RuntimePoiResourceInfoDto(WireModel):
    name: str = Field(...)
    remaining: int | None = Field(None)
    remaining_display: str = Field(..., alias='remainingDisplay')
    resource_id: str = Field(..., alias='resourceId')
    richness: int | None = Field(None)
    richness_text: str = Field(..., alias='richnessText')

class RuntimeStationFuelDto(WireModel):
    base_id: str = Field(..., alias='baseId')
    capacity: int | None = Field(None)
    observed_at_unix: int = Field(..., alias='observedAtUnix')
    price: int | None = Field(None)
    price_all_in: int | None = Field(None, alias='priceAllIn')
    refuel_service: bool = Field(..., alias='refuelService')
    reserve: int | None = Field(None)
    tax_per_unit: int | None = Field(None, alias='taxPerUnit')

class RuntimeVirtualOrderReservationResultDto(WireModel):
    accepted: int = Field(...)
    order_id: str = Field(..., alias='orderId')
    requested: int = Field(...)
    reservation_id: str | None = Field(None, alias='reservationId')
    reserved_after: int = Field(..., alias='reservedAfter')
    reserved_before: int = Field(..., alias='reservedBefore')

class RuntimeWildlifeCreatureDto(WireModel):
    creature_id: str = Field(..., alias='creatureId')
    hull: int = Field(...)
    in_combat: bool = Field(..., alias='inCombat')
    max_hull: int = Field(..., alias='maxHull')
    name: str = Field(...)
    observed_at_unix: int = Field(..., alias='observedAtUnix')
    poi_id: str = Field(..., alias='poiId')
    role: str = Field(...)
    species: str = Field(...)
    system_id: str = Field(..., alias='systemId')

class RuntimeWildlifePoiDto(WireModel):
    creature_count: int = Field(..., alias='creatureCount')
    creatures: tuple[RuntimeWildlifeCreatureDto, ...] = Field(...)
    observed_at_unix: int = Field(..., alias='observedAtUnix')
    poi_id: str = Field(..., alias='poiId')
    system_id: str = Field(..., alias='systemId')

class RuntimeWildlifeSpeciesDto(WireModel):
    count: int = Field(...)
    name: str = Field(...)
    role: str = Field(...)
    species: str = Field(...)

class RuntimeWildlifeSystemDto(WireModel):
    creature_count: int = Field(..., alias='creatureCount')
    observed_at_unix: int = Field(..., alias='observedAtUnix')
    pois: tuple[str, ...] = Field(...)
    species: tuple[RuntimeWildlifeSpeciesDto, ...] = Field(...)
    system_id: str = Field(..., alias='systemId')

class SalvageData(WireModel):
    last_seen_poi: str | None = Field(None)
    last_seen_system: str | None = Field(None)
    lootables_by_poi: FrozenDict[str, tuple[SpaceLootInfo, ...]] | None = Field(None)
    observed_at_unix: int | None = Field(None)
    visible_lootables: tuple[SpaceLootInfo, ...] = Field(...)

class SayRequest(WireModel):
    channel: str = Field(...)
    content: str = Field(...)
    target: str | None = Field(None)

class ScriptErrorKind(RootModel["Literal['runtime', 'user_halt', 'cancelled', 'replaced', 'shutdown', 'runner_exited', 'internal']"]):
    model_config = ConfigDict(frozen=True)

class ScriptErrorKindDto(RootModel["Literal['runtime', 'user_halt', 'cancelled', 'replaced', 'shutdown', 'runner_exited', 'internal']"]):
    model_config = ConfigDict(frozen=True)

class ScriptExecution(WireModel):
    current_line: int | None = Field(None, alias='currentLine')
    frame_kind: str | None = Field(None, alias='frameKind')
    frame_name: str | None = Field(None, alias='frameName')
    id: str = Field(...)
    last_line: int | None = Field(None, alias='lastLine')
    outcome: ScriptExecutionOutcome | None = Field(None)
    run_id: str | None = Field(None, alias='runId')
    script: str | None = Field(None)
    state: str = Field(...)

class ScriptExecutionDtoVariant1(WireModel):
    current_line: int | None = Field(None)
    last_line: int | None = Field(None)
    outcome: ScriptOutcomeDto | None = Field(None)
    state: Literal['running'] = Field(...)

class ScriptExecutionDtoVariant2(WireModel):
    current_line: int | None = Field(None)
    last_line: int | None = Field(None)
    outcome: ScriptOutcomeDto = Field(...)
    state: Literal['stopped'] = Field(...)

class ScriptExecutionDto(RootModel['ScriptExecutionDtoVariant1 | ScriptExecutionDtoVariant2']):
    model_config = ConfigDict(frozen=True)

class ScriptExecutionOutcomeVariant1(WireModel):
    message: str | None = Field(None)
    status: Literal['success'] = Field(...)

class ScriptExecutionOutcomeVariant2(WireModel):
    kind: str = Field(...)
    message: str = Field(...)
    status: Literal['error'] = Field(...)

class ScriptExecutionOutcome(RootModel['ScriptExecutionOutcomeVariant1 | ScriptExecutionOutcomeVariant2']):
    model_config = ConfigDict(frozen=True)

class ScriptOutcomeDtoVariant1(WireModel):
    message: str | None = Field(None)
    status: Literal['success'] = Field(...)

class ScriptOutcomeDtoVariant2(WireModel):
    kind: ScriptErrorKindDto = Field(...)
    message: str = Field(...)
    status: Literal['error'] = Field(...)

class ScriptOutcomeDto(RootModel['ScriptOutcomeDtoVariant1 | ScriptOutcomeDtoVariant2']):
    model_config = ConfigDict(frozen=True)

class ScriptOverrideRequest(WireModel):
    return_to_origin: bool | None = Field(None, alias='returnToOrigin')
    script: str = Field(...)

class ScriptRunOutcomeVariant1(WireModel):
    message: str | None = Field(None)
    status: Literal['success'] = Field(...)

class ScriptRunOutcomeVariant2(WireModel):
    kind: ScriptErrorKind = Field(...)
    message: str = Field(...)
    status: Literal['error'] = Field(...)

class ScriptRunOutcome(RootModel['ScriptRunOutcomeVariant1 | ScriptRunOutcomeVariant2']):
    model_config = ConfigDict(frozen=True)

class ScriptRunRequest(WireModel):
    idempotency_key: str | None = Field(None, alias='idempotencyKey')
    script: str = Field(...)

class ScriptRunResponseVariant1(WireModel):
    bot_id: str = Field(..., alias='botId')
    prayerlang: str = Field(...)
    progress: RunProgress | None = Field(None)
    run_id: str = Field(..., alias='runId')
    run_version: int = Field(..., alias='runVersion')
    status: Literal['running'] = Field(...)

class ScriptRunResponseVariant2(WireModel):
    bot_id: str = Field(..., alias='botId')
    outcome: ScriptRunOutcome = Field(...)
    prayerlang: str = Field(...)
    progress: RunProgress | None = Field(None)
    run_id: str = Field(..., alias='runId')
    run_version: int = Field(..., alias='runVersion')
    status: Literal['succeeded'] = Field(...)

class ScriptRunResponseVariant3(WireModel):
    bot_id: str = Field(..., alias='botId')
    outcome: ScriptRunOutcome = Field(...)
    prayerlang: str = Field(...)
    progress: RunProgress | None = Field(None)
    run_id: str = Field(..., alias='runId')
    run_version: int = Field(..., alias='runVersion')
    status: Literal['failed'] = Field(...)

class ScriptRunResponseVariant4(WireModel):
    bot_id: str = Field(..., alias='botId')
    outcome: ScriptRunOutcome = Field(...)
    prayerlang: str = Field(...)
    progress: RunProgress | None = Field(None)
    run_id: str = Field(..., alias='runId')
    run_version: int = Field(..., alias='runVersion')
    status: Literal['cancelled'] = Field(...)

class ScriptRunResponseVariant5(WireModel):
    bot_id: str = Field(..., alias='botId')
    outcome: ScriptRunOutcome = Field(...)
    prayerlang: str = Field(...)
    progress: RunProgress | None = Field(None)
    run_id: str = Field(..., alias='runId')
    run_version: int = Field(..., alias='runVersion')
    status: Literal['halted'] = Field(...)

class ScriptRunResponse(RootModel['ScriptRunResponseVariant1 | ScriptRunResponseVariant2 | ScriptRunResponseVariant3 | ScriptRunResponseVariant4 | ScriptRunResponseVariant5']):
    model_config = ConfigDict(frozen=True)

class SectionObservation(WireModel):
    dirty_since: datetime | None = Field(None)
    observed_at: datetime | None = Field(None)
    revision: int | None = Field(None)
    source: str | None = Field(None)
    tick: int | None = Field(None)

class SellRequest(WireModel):
    item: str | None = Field(None)
    min_price: int | None = Field(None)
    place_order: bool = Field(...)
    quantity: int | None = Field(None)

class ServiceTransferRequest(WireModel):
    item: str | None = Field(None)
    quantity: int | None = Field(None)
    target: str | None = Field(None)

class SetAccessResponse(WireModel):
    access: str = Field(...)
    action: SetAccessResponseAction = Field(...)
    facility_id: str = Field(...)
    message: str = Field(...)

class SetAccessResponseAction(RootModel["Literal['set_access']"]):
    model_config = ConfigDict(frozen=True)

class SetFacilityDescriptionResponse(WireModel):
    action: SetFacilityDescriptionResponseAction = Field(...)
    description: str | None = Field(None)
    facility_id: str = Field(...)
    message: str = Field(...)

class SetFacilityDescriptionResponseAction(RootModel["Literal['set_description']"]):
    model_config = ConfigDict(frozen=True)

class SetFacilityNameResponse(WireModel):
    action: SetFacilityNameResponseAction = Field(...)
    custom_name: str | None = Field(None)
    facility_id: str = Field(...)
    message: str = Field(...)

class SetFacilityNameResponseAction(RootModel["Literal['set_name']"]):
    model_config = ConfigDict(frozen=True)

class SetOutputPriceResponse(WireModel):
    action: SetOutputPriceResponseAction = Field(...)
    facility_id: str = Field(...)
    message: str = Field(...)
    price: float = Field(...)

class SetOutputPriceResponseAction(RootModel["Literal['set_output_price']"]):
    model_config = ConfigDict(frozen=True)

class ShipActiveBuff(WireModel):
    amount: int = Field(...)
    expires_at: int = Field(...)
    item_id: str = Field(...)
    stat: str = Field(...)

class ShipCargoItem(WireModel):
    item_id: str = Field(...)
    name: str | None = Field(None)
    quantity: int = Field(...)
    size: int | None = Field(None)

class ShipmentAcceptance(WireModel):
    base_reward: int = Field(...)
    destination_base_id: str = Field(...)
    failure_debt: int = Field(...)
    minimum_deadline_ticks: int = Field(...)
    origin_base_id: str = Field(...)
    package_id: str = Field(...)
    requires_hazmat: bool = Field(...)
    shipment_id: str = Field(...)
    shipper_id: str = Field(...)
    shipper_kind: str = Field(...)

class ShipmentActor(WireModel):
    id: str = Field(...)
    kind: ShipmentActorKind = Field(...)
    name: str | None = Field(None)

class ShipmentActorKind(RootModel["Literal['player', 'faction', 'station']"]):
    model_config = ConfigDict(frozen=True)

class ShipmentContract(WireModel):
    accepted_at: datetime | None = Field(None)
    accepted_tick: int | None = Field(None)
    appraised_value: int | None = Field(None)
    base_reward: int = Field(...)
    breached_at: datetime | None = Field(None)
    carrier_payout: int | None = Field(None)
    claim_paid: int | None = Field(None)
    claim_station_paid: int | None = Field(None)
    contractor: ShipmentActor | None = Field(None)
    covered_value: int | None = Field(None)
    deadline_tick: int | None = Field(None)
    delivered_at: datetime | None = Field(None)
    destination_base_id: str = Field(...)
    failure_debt: int = Field(...)
    id: str = Field(...)
    insurable: bool = Field(...)
    insurer: ShipmentActor | None = Field(None)
    invited_carrier: ShipmentActor | None = Field(None)
    latest_beacon_at: datetime | None = Field(None)
    latest_beacon_fingerprint: str | None = Field(None)
    listing_expires_at: datetime = Field(...)
    max_recent_defaults: int | None = Field(None)
    max_speed_bonus: int = Field(...)
    origin_base_id: str = Field(...)
    package_id: str = Field(...)
    package_recovered_at: datetime | None = Field(None)
    package_recovery: ShipmentContractPackageRecovery | None = Field(None)
    policy_status: ShipmentContractPolicyStatus = Field(...)
    posted_at: datetime = Field(...)
    premium: int | None = Field(None)
    recipient: ShipmentActor = Field(...)
    recovery_deadline_tick: int | None = Field(None)
    reputation_eligible: bool | None = Field(None)
    requires_hazmat: bool | None = Field(None)
    reserved_exposure: int = Field(...)
    reward_escrow: int = Field(...)
    risk_band: ShipmentContractRiskBand = Field(...)
    route_hops: int | None = Field(None)
    salvage_owner: ShipmentActor | None = Field(None)
    service_fee: int = Field(...)
    service_level: ShipmentContractServiceLevel = Field(...)
    settled_at: datetime | None = Field(None)
    shipper: ShipmentActor = Field(...)
    shipping_house_id: str = Field(...)
    speed_bonus_escrow: int = Field(...)
    status: ShipmentContractStatus = Field(...)
    target_tick: int | None = Field(None)
    terminal_reason: str | None = Field(None)
    uninsurable_reason: str | None = Field(None)
    visibility: ShipmentContractVisibility = Field(...)

class ShipmentContractPackageRecovery(RootModel["Literal['reclaimed', 'returned']"]):
    model_config = ConfigDict(frozen=True)

class ShipmentContractPolicyStatus(RootModel["Literal['none', 'pending', 'active', 'expired', 'claimed', 'released']"]):
    model_config = ConfigDict(frozen=True)

class ShipmentContractRiskBand(RootModel["Literal['probationary', 'licensed', 'trusted', 'prime', 'unpriced']"]):
    model_config = ConfigDict(frozen=True)

class ShipmentContractServiceLevel(RootModel["Literal['standard', 'priority']"]):
    model_config = ConfigDict(frozen=True)

class ShipmentContractStatus(RootModel["Literal['posted', 'in_transit', 'delivered', 'returned', 'breached', 'defaulted', 'canceled']"]):
    model_config = ConfigDict(frozen=True)

class ShipmentContractVisibility(RootModel["Literal['public', 'faction', 'allies', 'invited']"]):
    model_config = ConfigDict(frozen=True)

class ShipmentDelivery(WireModel):
    package_id: str = Field(...)
    shipment_id: str = Field(...)

class ShipmentReceipt(RootModel['ShippingContractResponse | ShippingSettlementResponse']):
    model_config = ConfigDict(frozen=True)

class ShippingContractResponse(WireModel):
    action: ShippingContractResponseAction = Field(...)
    contract: ShipmentContract = Field(...)

class ShippingContractResponseAction(RootModel["Literal['post', 'get', 'accept']"]):
    model_config = ConfigDict(frozen=True)

class ShippingSettlementResponse(WireModel):
    action: ShippingSettlementResponseAction = Field(...)
    carrier_payout: int | None = Field(None)
    claim_debt: int | None = Field(None)
    claim_repaid: int | None = Field(None)
    contract: ShipmentContract = Field(...)
    debt_cleared: int | None = Field(None)
    debt_created: int | None = Field(None)
    late: bool | None = Field(None)
    piloting_xp: int | None = Field(None)
    shipper_refund: int | None = Field(None)

class ShippingSettlementResponseAction(RootModel["Literal['deliver', 'return', 'cancel', 'reclaim']"]):
    model_config = ConfigDict(frozen=True)

class SkillDefinition(WireModel):
    bonus_per_level: FrozenDict[str, int] | None = Field(None)
    category: str = Field(...)
    description: str = Field(...)
    empire_restriction: str | None = Field(None)
    id: str = Field(...)
    max_level: int = Field(...)
    name: str = Field(...)
    training_source: str | None = Field(None)
    xp_per_level: tuple[int, ...] = Field(...)

class SpaceLootInfo(WireModel):
    cargo: tuple[ShipCargoItem, ...] = Field(...)
    created_at: str | None = Field(None)
    expire_tick: int | None = Field(None)
    expires_at: str | None = Field(None)
    id: str = Field(...)
    killer_name: str | None = Field(None)
    kind: str = Field(...)
    modules: tuple[LootedModule, ...] = Field(...)
    poi_id: str = Field(...)
    salvage_value: int | None = Field(None)
    ship_class: str | None = Field(None)
    ship_name: str | None = Field(None)
    system_id: str = Field(...)
    victim_name: str | None = Field(None)

class StarSighting(WireModel):
    bearing: float = Field(...)
    brightness: float = Field(...)
    temperature: float = Field(...)

class StateResponse(WireModel):
    catalog: GalaxyCatalog | None = Field(None)
    fleet: FleetSnapshot | None = Field(None)
    versions: StateVersions = Field(...)
    world: WorldState | None = Field(None)

class StateVersions(WireModel):
    catalog: str = Field(...)
    communications: int = Field(...)
    facilities: int = Field(...)
    factions: int = Field(...)
    fleet: int = Field(...)
    map: int = Field(...)
    markets: int = Field(...)
    observations: int = Field(...)
    resources: int = Field(...)
    storage: int = Field(...)
    wildlife: int = Field(...)
    world: int = Field(...)

class StationConstructionEntry(WireModel):
    build_cost: int | None = Field(None)
    category: str = Field(...)
    definition_id: str = Field(...)
    materials: tuple[StationConstructionMaterial, ...] | None = Field(None)
    name: str = Field(...)
    reason: str | None = Field(None)
    status: str = Field(...)
    ticks_until_complete: int | None = Field(None)

class StationConstructionMaterial(WireModel):
    item_id: str = Field(...)
    name: str | None = Field(None)
    quantity_in_storage: int = Field(...)
    quantity_missing: int | None = Field(None)
    quantity_required: int = Field(...)

class StationConstructionResponse(WireModel):
    pending: tuple[StationConstructionEntry, ...] | None = Field(None)
    under_construction: tuple[StationConstructionEntry, ...] | None = Field(None)

class StationLifeSupportInput(WireModel):
    average_burn_per_cycle: float = Field(...)
    item_id: str = Field(...)
    name: str | None = Field(None)
    quantity_per_cycle: int = Field(...)

class StationLifeSupportStatus(WireModel):
    demand: int = Field(...)
    maintenance: tuple[StationLifeSupportInput, ...] | None = Field(None)
    maintenance_cycle_ticks: int = Field(...)
    plants: int = Field(...)
    remediation: str | None = Field(None)
    starved: tuple[StationLifeSupportInput, ...] | None = Field(None)
    supply: int = Field(...)

class StationMarketData(WireModel):
    buy_orders: FrozenDict[str, tuple[OrderLevel, ...]] = Field(...)
    current_tick: int | None = Field(None)
    observed_at_unix: int | None = Field(None)
    sell_orders: FrozenDict[str, tuple[OrderLevel, ...]] = Field(...)

class StationMarketDelta(WireModel):
    base_version: int = Field(..., alias='baseVersion')
    remove: tuple[str, ...] = Field(...)
    upsert: FrozenDict[str, StationMarketData] = Field(...)

class StationMarkets(RootModel['FrozenDict[str, StationMarketData]']):
    model_config = ConfigDict(frozen=True)

class StationPowerInput(WireModel):
    average_burn_per_cycle: float = Field(...)
    item_id: str = Field(...)
    name: str | None = Field(None)
    quantity_per_cycle: int = Field(...)

class StationPowerStatus(WireModel):
    battery_capacity: int = Field(...)
    battery_stored: int = Field(...)
    current_draw: int = Field(...)
    efficiency: float = Field(...)
    fuel_inputs: tuple[StationPowerInput, ...] | None = Field(None)
    generator_supply: int | None = Field(None)
    remediation: str | None = Field(None)
    supply: int = Field(...)

class StationServicePoolStatus(WireModel):
    capacity: int = Field(...)
    crew_treatment_price: int | None = Field(None)
    marine_treatment_price: int | None = Field(None)
    next_cycle_supply_required: int | None = Field(None)
    refill_per_cycle: int = Field(...)
    remaining: int = Field(...)
    supply_item: str | None = Field(None)

class StationServicePools(WireModel):
    marine_training: StationServicePoolStatus | None = Field(None)
    medical: StationServicePoolStatus | None = Field(None)
    personnel: StationServicePoolStatus | None = Field(None)

class StorageByOwner(RootModel['FrozenDict[str, FrozenDict[str, FrozenDict[str, int]]]']):
    model_config = ConfigDict(frozen=True)

class TenantFacilityEntry(WireModel):
    custom_name: str | None = Field(None)
    facility_id: str = Field(...)
    faction_id: str | None = Field(None)
    faction_name: str | None = Field(None)
    faction_tag: str | None = Field(None)
    missed_rent_cycles: int | None = Field(None)
    name: str = Field(...)
    operational: bool = Field(...)
    owner_id: str | None = Field(None)
    owner_name: str | None = Field(None)
    rent_per_cycle: int = Field(...)
    type: str = Field(...)

class TradeItem(WireModel):
    item: str = Field(...)
    quantity: int = Field(...)

class TradeOfferRequest(WireModel):
    offer_credits: int | None = Field(None)
    offer_items: tuple[TradeItem, ...] = Field(...)
    request_credits: int | None = Field(None)
    request_items: tuple[TradeItem, ...] = Field(...)
    target: str = Field(...)

class TransferEndpointVariant1(WireModel):
    kind: Literal['cargo'] = Field(...)

class TransferEndpointVariant2(WireModel):
    kind: Literal['storage'] = Field(...)

class TransferEndpointVariant3(WireModel):
    id: str = Field(...)
    kind: Literal['ship'] = Field(...)

class TransferEndpointVariant4(WireModel):
    kind: Literal['faction'] = Field(...)

class TransferEndpointVariant5(WireModel):
    id: str = Field(...)
    kind: Literal['faction_tag'] = Field(...)

class TransferEndpointVariant6(WireModel):
    id: str = Field(...)
    kind: Literal['player'] = Field(...)

class TransferEndpointVariant7(WireModel):
    id: str | None = Field(...)
    kind: Literal['space'] = Field(...)

class TransferEndpointVariant8(WireModel):
    id: str = Field(...)
    kind: Literal['commission'] = Field(...)

class TransferEndpoint(RootModel['TransferEndpointVariant1 | TransferEndpointVariant2 | TransferEndpointVariant3 | TransferEndpointVariant4 | TransferEndpointVariant5 | TransferEndpointVariant6 | TransferEndpointVariant7 | TransferEndpointVariant8']):
    model_config = ConfigDict(frozen=True)

class TransferItem(WireModel):
    id: str = Field(...)
    quantity: int = Field(...)

class TransferRequest(WireModel):
    from_: TransferEndpoint = Field(..., alias='from')
    subject: TransferSubject = Field(...)
    to: TransferEndpoint = Field(...)

class TransferSubjectVariant1(WireModel):
    kind: Literal['all_cargo'] = Field(...)

class TransferSubjectVariant2(WireModel):
    kind: Literal['credits'] = Field(...)
    quantity: int = Field(...)

class TransferSubjectVariant3(WireModel):
    id: str = Field(...)
    kind: Literal['item'] = Field(...)
    quantity: int | None = Field(None)

class TransferSubjectVariant4(WireModel):
    id: str = Field(...)
    kind: Literal['ship'] = Field(...)

class TransferSubjectVariant5(WireModel):
    id: str = Field(...)
    kind: Literal['module'] = Field(...)

class TransferSubjectVariant6(WireModel):
    items: tuple[TransferItem, ...] = Field(...)
    kind: Literal['items'] = Field(...)

class TransferSubject(RootModel['TransferSubjectVariant1 | TransferSubjectVariant2 | TransferSubjectVariant3 | TransferSubjectVariant4 | TransferSubjectVariant5 | TransferSubjectVariant6']):
    model_config = ConfigDict(frozen=True)

class V1BotConnectionState(RootModel["Literal['connected', 'disconnected']"]):
    model_config = ConfigDict(frozen=True)

class V1BotSummary(WireModel):
    bot_id: str = Field(..., alias='botId')
    connection: V1BotConnectionState = Field(...)
    name: str | None = Field(None)
    observed_at: datetime | None = Field(None, alias='observedAt')
    state_version: int = Field(..., alias='stateVersion')

class V1ErrorDetail(WireModel):
    code: str = Field(...)
    details: Any | None = Field(None)
    disposition: Disposition = Field(...)
    message: str = Field(...)
    retryable: bool = Field(...)

class V2GameStateCargoItem(WireModel):
    item_id: str | None = Field(None)
    item_name: str | None = Field(None)
    quantity: int | None = Field(None)
    size: int | None = Field(None)

class V2GameStateLocation(WireModel):
    connections: tuple[str, ...] | None = Field(None)
    docked_at: str | None = Field(None)
    empire: str | None = Field(None)
    frontier_tier: int | None = Field(None)
    in_transit: bool | None = Field(None)
    nearby_empire_npc_count: int | None = Field(None)
    nearby_empire_npcs: tuple[V2GameStateLocationNearbyEmpireNpcsItem, ...] | None = Field(None)
    nearby_leviathans: tuple[LeviathanContact, ...] | None = Field(None)
    nearby_pirate_count: int | None = Field(None)
    nearby_pirates: tuple[V2GameStateLocationNearbyPiratesItem, ...] | None = Field(None)
    nearby_player_count: int | None = Field(None)
    nearby_players: tuple[NearbyPlayer, ...] | None = Field(None)
    nearby_prize_count: int | None = Field(None)
    nearby_prizes: tuple[PrizeInfo, ...] | None = Field(None)
    nearby_repeaters: tuple[RepeaterInfo, ...] | None = Field(None)
    offline_collapsed: int | None = Field(None)
    poi_hazard: PoiHazard | None = Field(None)
    poi_id: str | None = Field(None)
    poi_name: str | None = Field(None)
    poi_type: str | None = Field(None)
    resources: tuple[V2Resource, ...] | None = Field(None)
    security_status: str | None = Field(None)
    star_sightings: tuple[StarSighting, ...] | None = Field(None)
    system_id: str | None = Field(None)
    system_name: str | None = Field(None)
    transit_arrival_tick: int | None = Field(None)
    transit_bearing: float | None = Field(None)
    transit_dest_poi_id: str | None = Field(None)
    transit_dest_poi_name: str | None = Field(None)
    transit_dest_system_id: str | None = Field(None)
    transit_dest_system_name: str | None = Field(None)
    transit_ticks_elapsed: int | None = Field(None)
    transit_type: str | None = Field(None)
    transit_x: float | None = Field(None)
    transit_y: float | None = Field(None)
    unknown_signature: bool | None = Field(None)
    void_message: str | None = Field(None)

class V2GameStateLocationNearbyEmpireNpcsItem(WireModel):
    empire: str | None = Field(None)
    fleet_name: str | None = Field(None)
    in_combat: bool | None = Field(None)
    name: str | None = Field(None)
    npc_id: str | None = Field(None)
    role: str | None = Field(None)
    ship_class: str | None = Field(None)
    ship_name: str | None = Field(None)

class V2GameStateLocationNearbyPiratesItem(WireModel):
    faction: str | None = Field(None)
    faction_name: str | None = Field(None)
    hull: int | None = Field(None)
    is_boss: bool | None = Field(None)
    max_hull: int | None = Field(None)
    max_shield: int | None = Field(None)
    name: str | None = Field(None)
    pirate_id: str | None = Field(None)
    primary_color: str | None = Field(None)
    secondary_color: str | None = Field(None)
    shield: int | None = Field(None)
    status: str | None = Field(None)
    tier: str | None = Field(None)

class V2GameStateMissionsActiveItem(WireModel):
    accepted_at: str | None = Field(None)
    community: bool | None = Field(None)
    community_percent: float | None = Field(None)
    community_progress: FrozenDict[str, str] | None = Field(None)
    description: str | None = Field(None)
    difficulty: int | None = Field(None)
    expires_in_ticks: int | None = Field(None)
    giver: MissionGiverInfo | None = Field(None)
    issuing_base: str | None = Field(None)
    issuing_base_id: str | None = Field(None)
    issuing_system_id: str | None = Field(None)
    issuing_system_name: str | None = Field(None)
    mission_id: str | None = Field(None)
    no_expiry: bool | None = Field(None)
    objectives: tuple[ObjectiveProgressInfo, ...] | None = Field(None)
    percent_complete: float | None = Field(None)
    restitution_relief: int | None = Field(None)
    rewards: MissionRewardsInfo | None = Field(None)
    sequential_objectives: bool | None = Field(None)
    template_id: str | None = Field(None)
    title: str | None = Field(None)
    type: str | None = Field(None)

class V2GameStateModulesItem(WireModel):
    ammo_type: str | None = Field(None)
    cpu_usage: int | None = Field(None)
    current_ammo: int | None = Field(None)
    fixed: bool | None = Field(None)
    loaded_ammo_id: str | None = Field(None)
    loaded_ammo_name: str | None = Field(None)
    magazine_size: int | None = Field(None)
    module_id: str | None = Field(None)
    name: str | None = Field(None)
    power_usage: int | None = Field(None)
    size: int | None = Field(None)
    slot: str | None = Field(None)
    stats: FrozenDict[str, Any] | None = Field(None)
    type: str | None = Field(None)
    type_id: str | None = Field(None)

class V2GameStatePlayer(WireModel):
    arena_won: FrozenDict[str, int] | None = Field(None)
    arena_xp: ArenaXpLedger | None = Field(None)
    citizenships: tuple[str, ...] | None = Field(None)
    clan_tag: str | None = Field(None)
    credits: int | None = Field(None)
    empire: str | None = Field(None)
    faction_id: str | None = Field(None)
    faction_rank: str | None = Field(None)
    home_base: str | None = Field(None)
    home_poi: str | None = Field(None)
    home_system: str | None = Field(None)
    id: str | None = Field(None)
    is_cloaked: bool | None = Field(None)
    primary_color: str | None = Field(None)
    secondary_color: str | None = Field(None)
    standings: FrozenDict[str, V2GameStatePlayerStandingsValue] | None = Field(None)
    stats: Any | None = Field(None)
    status_message: str | None = Field(None)
    towing_ship_id: str | None = Field(None)
    towing_wreck_id: str | None = Field(None)
    trading_restricted_until: datetime | None = Field(None)
    username: str | None = Field(None)

class V2GameStatePlayerStandingsValue(WireModel):
    baseline: int | None = Field(None)
    jailed_until: datetime | None = Field(None)
    outstanding_bounty: int | None = Field(None)
    reputation: int | None = Field(None)

class V2GameStateShip(WireModel):
    active_buffs: tuple[ShipActiveBuff, ...] | None = Field(None)
    armor: int | None = Field(None)
    armor_melt_pct: float | None = Field(None)
    armor_melt_ticks_remaining: int | None = Field(None)
    berths: BerthsView | None = Field(None)
    burn_damage_per_tick: int | None = Field(None)
    burn_source_id: str | None = Field(None)
    burn_ticks_remaining: int | None = Field(None)
    cargo_capacity: int | None = Field(None)
    cargo_used: int | None = Field(None)
    class_id: str | None = Field(None)
    class_name: str | None = Field(None)
    cpu_capacity: int | None = Field(None)
    cpu_used: int | None = Field(None)
    crew_efficiency: float | None = Field(None)
    custom_name: str | None = Field(None)
    damage_penalty: float | None = Field(None)
    default_stance: V2GameStateShipDefaultStance | None = Field(None)
    defense_slots: int | None = Field(None)
    disruption_ticks_remaining: int | None = Field(None)
    effective_crew_capacity: int | None = Field(None)
    effective_marine_capacity: int | None = Field(None)
    field_workshop: FieldWorkshopView | None = Field(None)
    fuel: int | None = Field(None)
    gas_cargo_efficiency: int | None = Field(None)
    hull: int | None = Field(None)
    ice_cargo_efficiency: int | None = Field(None)
    id: str | None = Field(None)
    incapacitated: bool | None = Field(None)
    location: str | None = Field(None)
    max_fuel: int | None = Field(None)
    max_hull: int | None = Field(None)
    max_shield: int | None = Field(None)
    minimum_crew: int | None = Field(None)
    module_cpu: int | None = Field(None)
    module_power: int | None = Field(None)
    name: str | None = Field(None)
    operational_speed: float | None = Field(None)
    ore_cargo_efficiency: int | None = Field(None)
    personnel: V2Personnel | None = Field(None)
    personnel_recovery_tick: int | None = Field(None)
    personnel_recovery_ticks_remaining: int | None = Field(None)
    power_capacity: int | None = Field(None)
    power_used: int | None = Field(None)
    refit_available: bool | None = Field(None)
    shield: int | None = Field(None)
    shield_recharge: int | None = Field(None)
    speed: int | None = Field(None)
    speed_penalty: float | None = Field(None)
    utility_slots: int | None = Field(None)
    weapon_slots: int | None = Field(None)

class V2GameStateShipDefaultStance(RootModel["Literal['fire', 'evade', 'brace', 'flee']"]):
    model_config = ConfigDict(frozen=True)

class V2GameStateSkillsValue(WireModel):
    category: str | None = Field(None)
    level: int | None = Field(None)
    max_level: int | None = Field(None)
    name: str | None = Field(None)
    next_level_xp: int | None = Field(None)
    xp: int | None = Field(None)

class V2Personnel(WireModel):
    fit_crew: int = Field(...)
    fit_marines: int = Field(...)
    injured_crew: int = Field(...)
    injured_marines: int = Field(...)

class V2Resource(WireModel):
    item_id: str = Field(...)
    item_name: str = Field(...)
    lock_minimum_stock: int | None = Field(None)
    remaining: int = Field(...)
    richness: int = Field(...)
    supported_power: int | None = Field(None)
    too_sparse: bool | None = Field(None)

class VirtualCraftOrder(WireModel):
    action: str = Field(...)
    credit_floor: int | None = Field(None, alias='creditFloor')
    do_forever: bool | None = Field(None, alias='doForever')
    enabled: bool | None = Field(None)
    facility_id: str | None = Field(None, alias='facilityId')
    filled: int | None = Field(None)
    id: str = Field(...)
    item_id: str | None = Field(None, alias='itemId')
    preset: str | None = Field(None)
    priority: float | None = Field(None)
    quantity: int = Field(...)
    recipe_id: str = Field(..., alias='recipeId')
    reservation_id: str | None = Field(None, alias='reservationId')
    reserved: int | None = Field(None)
    session_handles: tuple[str, ...] | None = Field(None, alias='sessionHandles')
    squad_id: str | None = Field(None, alias='squadId')
    station_id: str | None = Field(None, alias='stationId')
    status: str | None = Field(None)

class VirtualCraftOrderList(WireModel):
    orders: tuple[VirtualCraftOrder, ...] = Field(...)

class VirtualCraftOrderWrite(WireModel):
    orders: tuple[VirtualCraftOrder, ...] | None = Field(None)

class VirtualMarketOrder(WireModel):
    do_forever: bool | None = Field(None, alias='doForever')
    dumping: bool | None = Field(None)
    enabled: bool | None = Field(None)
    filled: int | None = Field(None)
    id: str = Field(...)
    internal_only: bool | None = Field(None, alias='internalOnly')
    item_id: str = Field(..., alias='itemId')
    price_each: int = Field(..., alias='priceEach')
    priority: float | None = Field(None)
    quantity: int = Field(...)
    reservation_id: str | None = Field(None, alias='reservationId')
    reserved: int | None = Field(None)
    side: str = Field(...)
    station_id: str = Field(..., alias='stationId')
    status: str | None = Field(None)
    tipping_point: int | None = Field(None, alias='tippingPoint')

class VirtualOrderList(WireModel):
    orders: tuple[VirtualMarketOrder, ...] = Field(...)

class VirtualOrderWrite(WireModel):
    orders: tuple[VirtualMarketOrder, ...] | None = Field(None)

class WaitingPassengerView(WireModel):
    bio: str = Field(...)
    citizen_id: str = Field(...)
    citizenship: str = Field(...)
    class_: str = Field(..., alias='class')
    destination: str = Field(...)
    destination_access_denied: bool | None = Field(None)
    destination_name: str = Field(...)
    destination_system: str | None = Field(None)
    estimated_fare: int | None = Field(None)
    name: str = Field(...)

class WatchedMarketBook(WireModel):
    book: MarketDepthResponse = Field(...)
    bot_id: str = Field(..., alias='botId')
    poi_id: str = Field(..., alias='poiId')

class WorldState(WireModel):
    agent_sightings: FrozenDict[str, AgentSightingData] | FrozenDict[str, AgentSightingData] | None = Field(None, alias='agentSightings')
    chat_messages_by_session: FrozenDict[str, tuple[ChatMessageData, ...]] | FrozenDict[str, tuple[ChatMessageData, ...]] | None = Field(None, alias='chatMessagesBySession')
    facilities_by_poi: FrozenDict[str, PoiFacilitiesSnapshot] | FrozenDict[str, PoiFacilitiesSnapshot] | None = Field(None, alias='facilitiesByPoi')
    faction_by_session: FrozenDict[str, FactionSnapshotData] | FrozenDict[str, FactionSnapshotData] | None = Field(None, alias='factionBySession')
    faction_storage_by_faction_poi: FrozenDict[str, FrozenDict[str, FrozenDict[str, int]]] | FrozenDict[str, FrozenDict[str, FrozenDict[str, int]]] | None = Field(None, alias='factionStorageByFactionPoi')
    map: GalaxyMap | None = Field(None)
    owned_facilities_by_faction: FrozenDict[str, FacilityResponse] | FrozenDict[str, FacilityResponse] | None = Field(None, alias='ownedFacilitiesByFaction')
    owned_facilities_by_player: FrozenDict[str, FacilityResponse] | FrozenDict[str, FacilityResponse] | None = Field(None, alias='ownedFacilitiesByPlayer')
    resources: GalaxyResources | None = Field(None)
    salvage_by_poi: FrozenDict[str, SalvageData] | FrozenDict[str, SalvageData] | None = Field(None, alias='salvageByPoi')
    station_market_delta: StationMarketDelta | None = Field(None, alias='stationMarketDelta')
    station_markets: FrozenDict[str, StationMarketData] | FrozenDict[str, StationMarketData] | None = Field(None, alias='stationMarkets')
    station_passengers: FrozenDict[str, PassengerState] | FrozenDict[str, PassengerState] | None = Field(None, alias='stationPassengers')
    storage_by_player: FrozenDict[str, FrozenDict[str, FrozenDict[str, int]]] | FrozenDict[str, FrozenDict[str, FrozenDict[str, int]]] | None = Field(None, alias='storageByPlayer')
    updated_at_utc: datetime = Field(..., alias='updatedAtUtc')
    wildlife: GalaxyWildlife | None = Field(None)

Action.model_rebuild()
ActionOverrideRequest.model_rebuild()
ActionRunOutcome.model_rebuild()
ActionRunReceipt.model_rebuild()
ActionRunRequest.model_rebuild()
ActionRunResponse.model_rebuild()
ActiveRoute.model_rebuild()
ActorPassengerState.model_rebuild()
AgentSightingData.model_rebuild()
AmmoStats.model_rebuild()
ArenaXpLedger.model_rebuild()
BerthCount.model_rebuild()
BerthsView.model_rebuild()
BotConnectionState.model_rebuild()
BotList.model_rebuild()
BotState.model_rebuild()
BotSummary.model_rebuild()
BulkJobCancelResponse.model_rebuild()
BulkJobCancelResponseAction.model_rebuild()
BulkJobCancelResponseKind.model_rebuild()
BulkJobCancelResponseMode.model_rebuild()
BulkSummary.model_rebuild()
BuyRequest.model_rebuild()
CancelRequest.model_rebuild()
CargoItem.model_rebuild()
CatalogDumpItemsItem.model_rebuild()
CatalogRecipe.model_rebuild()
CatalogShip.model_rebuild()
CatalogShipCapturePolicy.model_rebuild()
CatalogShipInherentCapabilitiesItem.model_rebuild()
CatalogShipMobileBase.model_rebuild()
ChatMessageData.model_rebuild()
CombatSpecialEffects.model_rebuild()
CommissionEntry.model_rebuild()
CommissionShipRequest.model_rebuild()
CraftJobResponse.model_rebuild()
CraftJobResponseAction.model_rebuild()
CraftJobResponseKind.model_rebuild()
CraftJobResponseMode.model_rebuild()
CraftJobStatus.model_rebuild()
CraftRequest.model_rebuild()
CraftReservationResponse.model_rebuild()
CraftingQueueProjection.model_rebuild()
Disposition.model_rebuild()
EmptyRequest.model_rebuild()
ErrorEnvelope.model_rebuild()
EscrowSummary.model_rebuild()
ExchangeOrder.model_rebuild()
FacilityAccessRequest.model_rebuild()
FacilityBrowseForSaleResponse.model_rebuild()
FacilityBrowseForSaleResponseAction.model_rebuild()
FacilityBuildResponse.model_rebuild()
FacilityBuildResponseAction.model_rebuild()
FacilityBuyListingResponse.model_rebuild()
FacilityBuyListingResponseAction.model_rebuild()
FacilityCancelListingResponse.model_rebuild()
FacilityCancelListingResponseAction.model_rebuild()
FacilityCategoryInfo.model_rebuild()
FacilityDefSummary.model_rebuild()
FacilityDefinition.model_rebuild()
FacilityDismantleMaterial.model_rebuild()
FacilityDismantleResponse.model_rebuild()
FacilityDismantleResponseAction.model_rebuild()
FacilityEntry.model_rebuild()
FacilityFactionBuildResponse.model_rebuild()
FacilityFactionBuildResponseAction.model_rebuild()
FacilityFactionEntry.model_rebuild()
FacilityFactionEntryStatus.model_rebuild()
FacilityFactionListResponse.model_rebuild()
FacilityFactionListResponseAction.model_rebuild()
FacilityFactionOwnedResponse.model_rebuild()
FacilityFactionOwnedResponseAction.model_rebuild()
FacilityFactionStorage.model_rebuild()
FacilityFactionUpgradeResponse.model_rebuild()
FacilityFactionUpgradeResponseAction.model_rebuild()
FacilityHelpResponse.model_rebuild()
FacilityHelpResponseAction.model_rebuild()
FacilityJobAddRequest.model_rebuild()
FacilityJobListResponse.model_rebuild()
FacilityJobListResponseAction.model_rebuild()
FacilityListForSaleResponse.model_rebuild()
FacilityListForSaleResponseAction.model_rebuild()
FacilityListResponse.model_rebuild()
FacilityListResponseAction.model_rebuild()
FacilityListingEntry.model_rebuild()
FacilityNameRequest.model_rebuild()
FacilityOutputPriceRequest.model_rebuild()
FacilityOwnedResponse.model_rebuild()
FacilityOwnedResponseAction.model_rebuild()
FacilityPersonalBuildResponse.model_rebuild()
FacilityPersonalBuildResponseAction.model_rebuild()
FacilityPersonalDecorateResponse.model_rebuild()
FacilityPersonalDecorateResponseAction.model_rebuild()
FacilityPersonalVisitResponse.model_rebuild()
FacilityPersonalVisitResponseAction.model_rebuild()
FacilityProduction.model_rebuild()
FacilityRecipeInfo.model_rebuild()
FacilityRentSummary.model_rebuild()
FacilityRepairMaterial.model_rebuild()
FacilityRepairResponse.model_rebuild()
FacilityRepairResponseAction.model_rebuild()
FacilityResponse.model_rebuild()
FacilityTransferResponse.model_rebuild()
FacilityTransferResponseAction.model_rebuild()
FacilityTypeDetailResponse.model_rebuild()
FacilityTypeDetailResponseAction.model_rebuild()
FacilityTypeDetailResponseKind.model_rebuild()
FacilityTypeDiscoveryResponse.model_rebuild()
FacilityTypeDiscoveryResponseAction.model_rebuild()
FacilityTypeDiscoveryResponseKind.model_rebuild()
FacilityTypeFilterInfo.model_rebuild()
FacilityTypeListResponse.model_rebuild()
FacilityTypeListResponseAction.model_rebuild()
FacilityTypeListResponseKind.model_rebuild()
FacilityTypePaginationInfo.model_rebuild()
FacilityTypeSummary.model_rebuild()
FacilityUpgradeEntry.model_rebuild()
FacilityUpgradeRequest.model_rebuild()
FacilityUpgradeResponse.model_rebuild()
FacilityUpgradeResponseAction.model_rebuild()
FacilityUpgradesResponse.model_rebuild()
FacilityUpgradesResponseAction.model_rebuild()
FactionMemberData.model_rebuild()
FactionOwnedFacilityEntry.model_rebuild()
FactionRoleData.model_rebuild()
FactionSnapshotData.model_rebuild()
FieldWorkshopView.model_rebuild()
FieldWorkshopViewPauseReason.model_rebuild()
FieldWorkshopViewState.model_rebuild()
FindRequest.model_rebuild()
FleetEntry.model_rebuild()
FleetFuelReading.model_rebuild()
FleetFuelReadings.model_rebuild()
FleetSnapshot.model_rebuild()
FreshState.model_rebuild()
FuelLeg.model_rebuild()
FuelQuote.model_rebuild()
FuelQuoteList.model_rebuild()
FuelQuoteRequest.model_rebuild()
GalaxyCatalog.model_rebuild()
GalaxyMap.model_rebuild()
GalaxyResources.model_rebuild()
GalaxyWildlife.model_rebuild()
GoTarget.model_rebuild()
InventoryClaim.model_rebuild()
Item.model_rebuild()
ItemEffect.model_rebuild()
ItemQuantity.model_rebuild()
JobCancelResponse.model_rebuild()
JobCancelResponseAction.model_rebuild()
JobCancelResponseKind.model_rebuild()
JobCancelResult.model_rebuild()
JobReorderResponse.model_rebuild()
JobReorderResponseAction.model_rebuild()
JobView.model_rebuild()
JobViewMode.model_rebuild()
JobViewPauseReason.model_rebuild()
JobViewStatus.model_rebuild()
LaneOwner.model_rebuild()
LeviathanContact.model_rebuild()
LootedModule.model_rebuild()
MarketBookRequest.model_rebuild()
MarketDepthItem.model_rebuild()
MarketDepthResponse.model_rebuild()
MarketMovement.model_rebuild()
MarketMovementHealth.model_rebuild()
MarketMovementList.model_rebuild()
MarketMovementReserveRequest.model_rebuild()
MarketMovementReserveResponse.model_rebuild()
MarketMovementStatus.model_rebuild()
MarketMovementTransitionRequest.model_rebuild()
Meta.model_rebuild()
MineStats.model_rebuild()
MissionData.model_rebuild()
MissionDialogInfo.model_rebuild()
MissionGiverInfo.model_rebuild()
MissionInfo.model_rebuild()
MissionRewardsInfo.model_rebuild()
MobileBaseCatalogFacility.model_rebuild()
Module.model_rebuild()
NearbyPlayer.model_rebuild()
ObjectiveInfo.model_rebuild()
ObjectiveProgressInfo.model_rebuild()
OrderLevel.model_rebuild()
OverrideResponse.model_rebuild()
OwnedFacilityEntry.model_rebuild()
OwnedShipDetail.model_rebuild()
PackageJobResponse.model_rebuild()
PackageJobResponseAction.model_rebuild()
PackageJobResponseKind.model_rebuild()
PassengerBerthView.model_rebuild()
PassengerState.model_rebuild()
PassengerView.model_rebuild()
PoiFacilitiesSnapshot.model_rebuild()
PoiHazard.model_rebuild()
PoiHazardType.model_rebuild()
PrizeInfo.model_rebuild()
PrizeInfoStatus.model_rebuild()
PrizeInfoWaitReason.model_rebuild()
Projection.model_rebuild()
QueueLane.model_rebuild()
QueueResponse.model_rebuild()
QueueSnapshot.model_rebuild()
RanchFeedInfo.model_rebuild()
RanchSetCullResponse.model_rebuild()
RanchStatusResponse.model_rebuild()
RanchYieldInfo.model_rebuild()
ReceiptReason.model_rebuild()
RecipeInput.model_rebuild()
RecipeOutput.model_rebuild()
RecycleRequest.model_rebuild()
RegisterBotRequest.model_rebuild()
RegisterBotResponse.model_rebuild()
RepeaterInfo.model_rebuild()
ReservationRequest.model_rebuild()
ReservationResponse.model_rebuild()
ReservationResult.model_rebuild()
ReservationUse.model_rebuild()
RouteBatchRequest.model_rebuild()
RouteBatchResponse.model_rebuild()
RouteQuery.model_rebuild()
RouteSelection.model_rebuild()
RunProgress.model_rebuild()
RuntimeGalaxyKnownPoiInfoDto.model_rebuild()
RuntimeGalaxyPoiInfoDto.model_rebuild()
RuntimeGalaxySystemInfoDto.model_rebuild()
RuntimeInventoryClaimHealthDto.model_rebuild()
RuntimePoiResourceInfoDto.model_rebuild()
RuntimeStationFuelDto.model_rebuild()
RuntimeVirtualOrderReservationResultDto.model_rebuild()
RuntimeWildlifeCreatureDto.model_rebuild()
RuntimeWildlifePoiDto.model_rebuild()
RuntimeWildlifeSpeciesDto.model_rebuild()
RuntimeWildlifeSystemDto.model_rebuild()
SalvageData.model_rebuild()
SayRequest.model_rebuild()
ScriptErrorKind.model_rebuild()
ScriptErrorKindDto.model_rebuild()
ScriptExecution.model_rebuild()
ScriptExecutionDto.model_rebuild()
ScriptExecutionOutcome.model_rebuild()
ScriptOutcomeDto.model_rebuild()
ScriptOverrideRequest.model_rebuild()
ScriptRunOutcome.model_rebuild()
ScriptRunRequest.model_rebuild()
ScriptRunResponse.model_rebuild()
SectionObservation.model_rebuild()
SellRequest.model_rebuild()
ServiceTransferRequest.model_rebuild()
SetAccessResponse.model_rebuild()
SetAccessResponseAction.model_rebuild()
SetFacilityDescriptionResponse.model_rebuild()
SetFacilityDescriptionResponseAction.model_rebuild()
SetFacilityNameResponse.model_rebuild()
SetFacilityNameResponseAction.model_rebuild()
SetOutputPriceResponse.model_rebuild()
SetOutputPriceResponseAction.model_rebuild()
ShipActiveBuff.model_rebuild()
ShipCargoItem.model_rebuild()
ShipmentAcceptance.model_rebuild()
ShipmentActor.model_rebuild()
ShipmentActorKind.model_rebuild()
ShipmentContract.model_rebuild()
ShipmentContractPackageRecovery.model_rebuild()
ShipmentContractPolicyStatus.model_rebuild()
ShipmentContractRiskBand.model_rebuild()
ShipmentContractServiceLevel.model_rebuild()
ShipmentContractStatus.model_rebuild()
ShipmentContractVisibility.model_rebuild()
ShipmentDelivery.model_rebuild()
ShipmentReceipt.model_rebuild()
ShippingContractResponse.model_rebuild()
ShippingContractResponseAction.model_rebuild()
ShippingSettlementResponse.model_rebuild()
ShippingSettlementResponseAction.model_rebuild()
SkillDefinition.model_rebuild()
SpaceLootInfo.model_rebuild()
StarSighting.model_rebuild()
StateResponse.model_rebuild()
StateVersions.model_rebuild()
StationConstructionEntry.model_rebuild()
StationConstructionMaterial.model_rebuild()
StationConstructionResponse.model_rebuild()
StationLifeSupportInput.model_rebuild()
StationLifeSupportStatus.model_rebuild()
StationMarketData.model_rebuild()
StationMarketDelta.model_rebuild()
StationMarkets.model_rebuild()
StationPowerInput.model_rebuild()
StationPowerStatus.model_rebuild()
StationServicePoolStatus.model_rebuild()
StationServicePools.model_rebuild()
StorageByOwner.model_rebuild()
TenantFacilityEntry.model_rebuild()
TradeItem.model_rebuild()
TradeOfferRequest.model_rebuild()
TransferEndpoint.model_rebuild()
TransferItem.model_rebuild()
TransferRequest.model_rebuild()
TransferSubject.model_rebuild()
V1BotConnectionState.model_rebuild()
V1BotSummary.model_rebuild()
V1ErrorDetail.model_rebuild()
V2GameStateCargoItem.model_rebuild()
V2GameStateLocation.model_rebuild()
V2GameStateLocationNearbyEmpireNpcsItem.model_rebuild()
V2GameStateLocationNearbyPiratesItem.model_rebuild()
V2GameStateMissionsActiveItem.model_rebuild()
V2GameStateModulesItem.model_rebuild()
V2GameStatePlayer.model_rebuild()
V2GameStatePlayerStandingsValue.model_rebuild()
V2GameStateShip.model_rebuild()
V2GameStateShipDefaultStance.model_rebuild()
V2GameStateSkillsValue.model_rebuild()
V2Personnel.model_rebuild()
V2Resource.model_rebuild()
VirtualCraftOrder.model_rebuild()
VirtualCraftOrderList.model_rebuild()
VirtualCraftOrderWrite.model_rebuild()
VirtualMarketOrder.model_rebuild()
VirtualOrderList.model_rebuild()
VirtualOrderWrite.model_rebuild()
WaitingPassengerView.model_rebuild()
WatchedMarketBook.model_rebuild()
WorldState.model_rebuild()
