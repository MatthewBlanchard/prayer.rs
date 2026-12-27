use crate::{BotHandle, SdkError};
use spacemolt_lib_rs::commands as sm;

fn station(key: &str) -> Result<sm::SpacemoltListStationPassengersParams, SdkError> {
    if key.is_empty()
        || key.len() > 128
        || !key
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    {
        return Err(SdkError::BadRequest("Expected charted station ID".into()));
    }
    Ok(sm::SpacemoltListStationPassengersParams {
        id: Some(key.into()),
    })
}

impl BotHandle {
    pub async fn passenger_board(&self, poi: &str) -> Result<serde_json::Value, SdkError> {
        Ok(serde_json::json!(self.station_passengers(poi).await?))
    }

    pub async fn station_passengers(&self, poi: &str) -> Result<sm::StationPassengersResponse, SdkError> {
        let query = station(poi)?;
        let account = self
            .inner
            .service
            .spacemolt_account(self.inner.id.into_uuid())
            .await?;
        let board = account
            .commands()
            .spacemolt()
            .list_station_passengers(Some(query))
            .await?
            .into_typed()?;
        Ok(board)
    }
}

#[test]
fn passenger_board_requires_specific_station() {
    assert_eq!(
        station("remote_port-1").unwrap().id.as_deref(),
        Some("remote_port-1")
    );
    for invalid in ["", " ", "/", "?id=a", &"a".repeat(129)] {
        assert!(station(invalid).is_err());
    }
}
