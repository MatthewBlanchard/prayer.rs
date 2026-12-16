//! Narrow operations used by HTTP administration adapters.
//!
//! This handle deliberately exposes operations, not the runtime service itself.

use std::sync::Arc;

use crate::RuntimeService;

#[derive(Clone)]
pub struct PrayerAdministration {
    pub(crate) service: Arc<RuntimeService>,
}

#[cfg(feature = "test-support")]
impl Default for PrayerAdministration {
    fn default() -> Self {
        Self {
            service: Arc::new(RuntimeService::default()),
        }
    }
}

impl PrayerAdministration {
    pub fn validate_journals(&self) -> std::io::Result<()> {
        self.service.validate_journals()
    }
}
