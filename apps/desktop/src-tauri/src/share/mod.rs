use anyhow::Result;

pub struct ShareClient {
    pub base_url: String,
    pub session_token: Option<String>,
}

impl ShareClient {
    pub fn new(base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            session_token: None,
        }
    }

    pub async fn request_magic_link(&self, _email: &str) -> Result<()> {
        // TODO: POST /auth/magic-link
        unimplemented!()
    }

    pub async fn exchange_magic_link(&mut self, _token: &str) -> Result<()> {
        // TODO: POST /auth/exchange, store session_token
        unimplemented!()
    }

    pub async fn invite_workspace_member(&self, _email: &str) -> Result<()> {
        // TODO: POST /workspace/invite
        unimplemented!()
    }

    pub async fn upload_artifact(
        &self,
        _session_id: &str,
        _body: Vec<u8>,
    ) -> Result<String> {
        // TODO: POST /artifacts, return share URL
        unimplemented!()
    }

    pub async fn fetch_artifact(&self, _artifact_id: &str) -> Result<Vec<u8>> {
        // TODO: GET /artifacts/:id
        unimplemented!()
    }

    pub async fn revoke_artifact(&self, _artifact_id: &str) -> Result<()> {
        // TODO: DELETE /artifacts/:id
        unimplemented!()
    }
}
