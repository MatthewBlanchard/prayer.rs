//! Fresh mission reads for quest planning and progress verification.
use crate::{BotHandle, SdkError};
pub use spacemolt_lib_rs::schema::{CompletedMissionsResponse, GetMissionsResponse, V2Missions};

impl BotHandle {
    pub async fn mission_board(&self) -> Result<GetMissionsResponse, SdkError> {
        let account = self
            .inner
            .service
            .spacemolt_account(self.inner.id.into_uuid())
            .await?;
        Ok(account
            .commands()
            .spacemolt()
            .get_missions()
            .await?
            .into_typed()?)
    }

    pub async fn completed_missions(&self) -> Result<CompletedMissionsResponse, SdkError> {
        let account = self
            .inner
            .service
            .spacemolt_account(self.inner.id.into_uuid())
            .await?;
        Ok(account
            .commands()
            .spacemolt()
            .completed_missions()
            .await?
            .into_typed()?)
    }

    pub async fn active_missions(&self) -> Result<V2Missions, SdkError> {
        let account = self
            .inner
            .service
            .spacemolt_account(self.inner.id.into_uuid())
            .await?;
        account
            .commands()
            .spacemolt()
            .get_active_missions()
            .await?
            .into_typed()?
            .missions
            .ok_or_else(|| SdkError::Command("active missions response omitted missions".into()))
    }
}
