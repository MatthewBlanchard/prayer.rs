//! Public arbitrage DTOs, enums, score options, and compatibility constants.

use crate::economy::EconomyReadState;

fn normalized_passenger_class(class_name: &str) -> String {
    class_name.trim().to_ascii_lowercase().replace(['-', ' '], "_").trim_end_matches("_class").to_string()
}

pub const RECENCY_HALF_LIFE_SECS: f64 = 60.0;
pub const ARBITRAGE_SCORE_TRIP_OVERHEAD_JUMPS: usize = 2;
pub const RISK_FREE_BREAK_EVEN_COVER: f64 = f64::MAX;
pub const DEFAULT_THIN_FILLER_MARGIN_FLOOR: f64 = 0.05;
pub const MAX_PACKAGE_CANDIDATES_PER_ROUTE: usize = 256;

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct ArbitrageScoreOptions {
    pub min_gross_margin: Option<f64>,
    pub min_break_even_cover: Option<f64>,
}

impl ArbitrageScoreOptions {
    pub fn accepts(self, gross_margin: f64, break_even_cover: f64) -> bool {
        self.min_gross_margin.filter(|m| m.is_finite()).is_none_or(|m| gross_margin >= m)
            && self.min_break_even_cover.filter(|m| m.is_finite()).is_none_or(|m| break_even_cover >= m)
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct ArbitradePackageOptimizationStats {
    pub passenger_fares_ms: u128,
    pub route_overlay_ms: u128,
    pub rank_sort_ms: u128,
    pub greedy_select_ms: u128,
    pub package_materialize_ms: u128,
    pub final_sort_ms: u128,
    pub routes_considered: usize,
    pub ranked_units: usize,
    pub selected_units: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArbitrageRiskBand { Low, Medium, High, Thin }

impl ArbitrageRiskBand {
    pub fn as_str(self) -> &'static str {
        match self { Self::Low => "low", Self::Medium => "medium", Self::High => "high", Self::Thin => "thin" }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum ArbitrageAcquireFrom { #[default] Market }
impl ArbitrageAcquireFrom { pub fn kind(&self) -> &'static str { match self { Self::Market => "market" } } }

#[derive(Debug, Default, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum ArbitrageDisposeTo { #[default] Market }
impl ArbitrageDisposeTo { pub fn kind(&self) -> &'static str { match self { Self::Market => "market" } } }

#[derive(Debug, Clone, PartialEq)]
pub struct ArbitrageDeal {
    pub item_id: String,
    pub buy_station_id: String,
    pub buy_system_id: String,
    pub acquire_from: ArbitrageAcquireFrom,
    pub sell_station_id: String,
    pub sell_system_id: String,
    pub dispose_to: ArbitrageDisposeTo,
    pub buy_price: f64,
    pub sell_price: f64,
    pub profit_per_unit: f64,
    pub item_size: i64,
    pub quantity: i64,
    pub total_profit: i64,
    pub capital_required: i64,
    pub roi: f64,
    pub gross_margin: f64,
    pub break_even_cover: f64,
    pub risk_band: ArbitrageRiskBand,
    pub jumps_to_buy: usize,
    pub jumps_buy_to_sell: usize,
    pub data_age_seconds: Option<i64>,
    pub raw_score: f64,
    pub score: f64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PassengerBerthUsage { pub economy: i64, pub business: i64, pub first: i64 }

impl PassengerBerthUsage {
    pub fn available_from_state(s: &EconomyReadState) -> Self {
        let p = &s.passengers;
        Self {
            economy: (p.economy_berths.max - p.economy_berths.current).max(0),
            business: (p.business_berths.max - p.business_berths.current).max(0),
            first: (p.first_berths.max - p.first_berths.current).max(0),
        }
    }

    pub fn capacity_from_state(s: &EconomyReadState) -> Self {
        let p = &s.passengers;
        Self { economy: p.economy_berths.max.max(0), business: p.business_berths.max.max(0), first: p.first_berths.max.max(0) }
    }

    pub fn add_berth_class(&mut self, berth_class: &str, units: i64) {
        let slot = match berth_class { "business" => &mut self.business, "first" => &mut self.first, _ => &mut self.economy };
        *slot = slot.saturating_add(units);
    }

    pub fn consumable_berth_class(&self, class_name: &str, units: i64) -> Option<&'static str> {
        match normalized_passenger_class(class_name).as_str() {
            "first" if self.first >= units => Some("first"),
            "business" if self.business >= units => Some("business"),
            "business" if self.first >= units => Some("first"),
            "economy" if self.economy >= units => Some("economy"),
            "economy" if self.business >= units => Some("business"),
            "economy" if self.first >= units => Some("first"),
            _ => None,
        }
    }

    pub fn consume(&mut self, class_name: &str, units: i64) -> Option<&'static str> {
        let bc = self.consumable_berth_class(class_name, units)?;
        let slot = match bc { "business" => &mut self.business, "first" => &mut self.first, _ => &mut self.economy };
        *slot = slot.saturating_sub(units);
        Some(bc)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PassengerFareDeal {
    pub citizen_id: String,
    pub name: String,
    pub class_name: String,
    pub origin_station_id: String,
    pub origin_system_id: String,
    pub destination_station_id: String,
    pub destination_system_id: Option<String>,
    pub estimated_fare: i64,
    pub base_fare: Option<i64>,
    pub speed_bonus: Option<i64>,
    pub berth_units: i64,
    pub total_jumps: usize,
    pub fare_per_jump: f64,
    pub score: f64,
    pub risk_band: &'static str,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ArbitradePackageMember { ItemDeal(ArbitrageDeal), PassengerFare(PassengerFareDeal) }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArbitradePackageAnchorKind { ItemDeal, PassengerFare }

impl ArbitradePackageAnchorKind {
    pub fn as_str(self) -> &'static str {
        match self { Self::ItemDeal => "item_deal", Self::PassengerFare => "passenger_fare" }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ArbitradePackage {
    pub buy_station_id: String,
    pub buy_system_id: String,
    pub sell_station_id: String,
    pub sell_system_id: String,
    pub deals: Vec<ArbitrageDeal>,
    pub members: Vec<ArbitradePackageMember>,
    pub passenger_fares: Vec<PassengerFareDeal>,
    pub cargo_used: i64,
    pub cargo_capacity: i64,
    pub capital_required: i64,
    pub total_profit: i64,
    pub passenger_revenue: i64,
    pub berth_used: PassengerBerthUsage,
    pub berth_capacity: PassengerBerthUsage,
    pub roi: f64,
    pub gross_margin: f64,
    pub break_even_cover: f64,
    pub risk_band: ArbitrageRiskBand,
    pub jumps_to_buy: usize,
    pub jumps_buy_to_sell: usize,
    pub data_age_seconds: Option<i64>,
    pub raw_score: f64,
    pub score: f64,
    pub anchor_kind: ArbitradePackageAnchorKind,
}
