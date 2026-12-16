//! Typed facility freshness helpers.

use super::*;

pub fn facility_snapshot_fresh(snapshot: &PoiFacilitiesSnapshot, now_unix: i64) -> bool {
    prayer_runtime::knowledge::facility_snapshot_fresh(
        snapshot,
        now_unix,
        FACILITY_POI_SNAPSHOT_TTL_SECS,
    )
}
