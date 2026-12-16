//! Generated OpenAPI schema DTOs.

#![allow(clippy::derivable_impls, clippy::large_enum_variant)]

include!(concat!(env!("OUT_DIR"), "/types.gen.rs"));

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct IntelHazard {
    #[serde(rename = "type")]
    pub type_: String,
    #[serde(deserialize_with = "hazard_severity")]
    #[schemars(range(min = 1, max = 4))]
    pub severity: u8,
}

fn hazard_severity<'de, D: serde::Deserializer<'de>>(de: D) -> Result<u8, D::Error> {
    match <u8 as serde::Deserialize>::deserialize(de)? {
        n @ 1..=4 => Ok(n),
        _ => Err(serde::de::Error::custom("expected hazard severity 1..=4")),
    }
}

impl CatalogDumpItemsItem {
    pub fn id(&self) -> &str { match self { Self::Item(v) => &v.id, Self::Module(v) => &v.id } }
    pub fn name(&self) -> &str { match self { Self::Item(v) => &v.name, Self::Module(v) => &v.name } }
    pub fn cargo_size(&self) -> Option<i64> { match self { Self::Item(v) => Some(v.size), Self::Module(v) => Some(v.size) } }
    pub fn module_type(&self) -> Option<&str> { match self { Self::Item(_) => None, Self::Module(v) => Some(&v.type_) } }
}

impl CatalogResponseItemsItem {
    pub fn id(&self) -> &str {
        match self {
            Self::Item(v) => &v.id, Self::Module(v) => &v.id, Self::ShipClass(v) => &v.id,
            Self::MobileBaseShipClass(v) => &v.id, Self::Skill(v) => &v.id,
            Self::CatalogRecipe(v) => &v.id, Self::FacilityDefinition(v) => &v.id,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Item(v) => &v.name, Self::Module(v) => &v.name, Self::ShipClass(v) => &v.name,
            Self::MobileBaseShipClass(v) => &v.name, Self::Skill(v) => &v.name,
            Self::CatalogRecipe(v) => &v.name, Self::FacilityDefinition(v) => &v.name,
        }
    }

    pub fn cargo_size(&self) -> Option<i64> {
        match self { Self::Item(v) => Some(v.size), Self::Module(v) => Some(v.size), _ => None }
    }

    pub fn module_type(&self) -> Option<&str> {
        match self { Self::Module(v) => Some(&v.type_), _ => None }
    }
}
