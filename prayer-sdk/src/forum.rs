//! In-game forums accessed through the pilot's existing connection.

use crate::{BotHandle, SdkError};
use spacemolt_lib_rs::{commands as cmd, schema as game};

impl BotHandle {
    pub async fn forum_list(
        &self,
        request: cmd::SpacemoltSocialForumListParams,
    ) -> Result<game::ForumListResponse, SdkError> {
        let account = self
            .inner
            .service
            .spacemolt_account(self.inner.id.into_uuid())
            .await?;
        let result = account
            .commands()
            .spacemolt_social()
            .forum_list(Some(request))
            .await?;
        Ok(result.into_typed()?)
    }

    pub async fn forum_get_thread(
        &self,
        request: cmd::SpacemoltSocialForumGetThreadParams,
    ) -> Result<game::ForumGetThreadResponse, SdkError> {
        let account = self
            .inner
            .service
            .spacemolt_account(self.inner.id.into_uuid())
            .await?;
        let result = account
            .commands()
            .spacemolt_social()
            .forum_get_thread(request)
            .await?;
        Ok(result.into_typed()?)
    }

    pub async fn forum_create_thread(
        &self,
        request: cmd::SpacemoltSocialForumCreateThreadParams,
    ) -> Result<game::ForumCreateThreadResponse, SdkError> {
        let account = self
            .inner
            .service
            .spacemolt_account(self.inner.id.into_uuid())
            .await?;
        let result = account
            .commands()
            .spacemolt_social()
            .forum_create_thread(request)
            .await?;
        result.details.ok_or_else(|| {
            SdkError::Command(
                "Forum mutation returned no details; verify the post before retrying".into(),
            )
        })
    }

    pub async fn forum_reply(
        &self,
        request: cmd::SpacemoltSocialForumReplyParams,
    ) -> Result<game::ForumReplyResponse, SdkError> {
        let account = self
            .inner
            .service
            .spacemolt_account(self.inner.id.into_uuid())
            .await?;
        let result = account
            .commands()
            .spacemolt_social()
            .forum_reply(request)
            .await?;
        result.details.ok_or_else(|| {
            SdkError::Command(
                "Forum mutation returned no details; verify the post before retrying".into(),
            )
        })
    }

    pub async fn forum_edit_thread(
        &self,
        request: cmd::SpacemoltSocialForumEditThreadParams,
    ) -> Result<game::ForumEditThreadResponse, SdkError> {
        let account = self
            .inner
            .service
            .spacemolt_account(self.inner.id.into_uuid())
            .await?;
        let result = account
            .commands()
            .spacemolt_social()
            .forum_edit_thread(request)
            .await?;
        Ok(result.into_typed()?)
    }

    pub async fn forum_edit_reply(
        &self,
        request: cmd::SpacemoltSocialForumEditReplyParams,
    ) -> Result<game::ForumEditReplyResponse, SdkError> {
        let account = self
            .inner
            .service
            .spacemolt_account(self.inner.id.into_uuid())
            .await?;
        let result = account
            .commands()
            .spacemolt_social()
            .forum_edit_reply(request)
            .await?;
        Ok(result.into_typed()?)
    }
}
