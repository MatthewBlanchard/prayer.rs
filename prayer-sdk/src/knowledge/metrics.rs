use super::*;

#[derive(Debug, Clone, Copy, Default)]
pub struct WorldKnowledgeCounts {
    pub galaxy_systems: usize,
    pub galaxy_pois: usize,
}

impl WorldKnowledgeCounts {
    pub fn from_knowledge(k: &WorldState) -> Self {
        Self { galaxy_systems: k.galaxy.system_records.len(), galaxy_pois: k.galaxy.poi_records.len() }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct WorldKnowledgeByteBreakdown {
    pub catalog_bytes: usize,
    pub galaxy_bytes: usize,
}

impl WorldKnowledgeByteBreakdown {
    pub fn from_knowledge(k: &WorldState) -> Self {
        Self { catalog_bytes: serialized_len(&k.catalog), galaxy_bytes: serialized_len(&k.galaxy) }
    }
}

pub fn serialized_len<T: serde::Serialize + ?Sized>(value: &T) -> usize {
    serde_json::to_vec(value).map_or(0, |b| b.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_and_discovered_world_payloads_are_measured_independently() {
        let mut knowledge = WorldState::default();
        Arc::make_mut(&mut knowledge.catalog).version = Some("0.377.0".into());
        Arc::make_mut(&mut knowledge.galaxy).system_records = (0..100).map(|i| {
            let id = format!("system_{i:03}");
            (id.clone(), prayer_state::SystemKnowledge { id, name: Some(format!("System {i}")), ..Default::default() })
        }).collect();
        let bytes = WorldKnowledgeByteBreakdown::from_knowledge(&knowledge);
        assert!(bytes.catalog_bytes > 0 && bytes.galaxy_bytes > bytes.catalog_bytes);
        let catalog_json = serde_json::to_value(&knowledge.catalog).expect("catalog JSON");
        let galaxy_json = serde_json::to_value(&knowledge.galaxy).expect("galaxy JSON");
        assert!(catalog_json.get("items").is_some() && galaxy_json.get("items").is_none());
        assert!(catalog_json.get("systems").is_none() && galaxy_json.get("systems").is_none() && galaxy_json.get("system_records").is_some());
    }
}
