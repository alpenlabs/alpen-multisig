//! HTTP implementation of the `OrchestratorClient` trait.

use crate::application::orchestrator_client::{
    CompleteOrchestratorAuthRequest, OrchestratorAuthChallenge, OrchestratorAuthSession,
    OrchestratorClient, OrchestratorError, StartOrchestratorAuthRequest,
};
use asm_admin_core::{
    bundle::BundleFile,
    wire::{OutcomesResponse, BUNDLES, OUTCOMES},
};
use serde_json::value::RawValue;

pub struct HttpOrchestratorClient {
    origin: String,
    client: reqwest::Client,
    token: Option<String>,
}

impl HttpOrchestratorClient {
    pub fn new(base_url: String) -> Self {
        let base_url = base_url.trim_end_matches('/');
        let origin = base_url.strip_suffix("/api/v1").unwrap_or(base_url);

        Self {
            origin: origin.to_string(),
            client: super::rpc_timeout::rpc_client(),
            token: None,
        }
    }

    pub fn with_bearer_token(mut self, token: String) -> Self {
        self.token = Some(token);
        self
    }

    fn with_auth_headers(
        &self,
        request: reqwest::RequestBuilder,
    ) -> Result<reqwest::RequestBuilder, OrchestratorError> {
        let Some(token) = &self.token else {
            return Err(OrchestratorError::Request(
                "missing orchestrator bearer token".to_string(),
            ));
        };

        Ok(request.header("authorization", format!("Bearer {token}")))
    }

    async fn send_and_parse<T: serde::de::DeserializeOwned>(
        &self,
        request: reqwest::RequestBuilder,
    ) -> Result<T, OrchestratorError> {
        let request_id = uuid::Uuid::new_v4().to_string();
        let res = request
            .header("x-request-id", &request_id)
            .send()
            .await
            .map_err(|e| OrchestratorError::Request(e.to_string()))?;

        if !res.status().is_success() {
            let status = res.status().as_u16();
            let message = res.text().await.unwrap_or_default();
            return Err(OrchestratorError::Backend { status, message });
        }

        res.json()
            .await
            .map_err(|e| OrchestratorError::Deserialization(e.to_string()))
    }
}

#[async_trait::async_trait]
impl OrchestratorClient for HttpOrchestratorClient {
    async fn auth_challenge(
        &self,
        request: StartOrchestratorAuthRequest,
    ) -> Result<OrchestratorAuthChallenge, OrchestratorError> {
        let req = self
            .client
            .post(format!("{}/api/v1/auth/challenge", self.origin))
            .json(&request);
        self.send_and_parse(req).await
    }

    async fn auth_verify(
        &self,
        request: CompleteOrchestratorAuthRequest,
    ) -> Result<OrchestratorAuthSession, OrchestratorError> {
        let req = self
            .client
            .post(format!("{}/api/v1/auth/verify", self.origin))
            .json(&request);
        self.send_and_parse(req).await
    }

    async fn auth_logout(&self) -> Result<(), OrchestratorError> {
        let req = self.with_auth_headers(
            self.client
                .post(format!("{}/api/v1/auth/logout", self.origin)),
        )?;
        let res = req
            .send()
            .await
            .map_err(|e| OrchestratorError::Request(e.to_string()))?;
        if !res.status().is_success() {
            let status = res.status().as_u16();
            let message = res.text().await.unwrap_or_default();
            return Err(OrchestratorError::Backend { status, message });
        }
        Ok(())
    }

    async fn bundles(&self) -> Result<Vec<Box<RawValue>>, OrchestratorError> {
        self.send_and_parse(
            self.with_auth_headers(self.client.get(format!("{}{BUNDLES}", self.origin)))?,
        )
        .await
    }

    async fn upload(&self, file: &BundleFile) -> Result<Box<RawValue>, OrchestratorError> {
        self.send_and_parse(
            self.with_auth_headers(
                self.client
                    .post(format!("{}{BUNDLES}", self.origin))
                    .json(file),
            )?,
        )
        .await
    }

    async fn outcomes(&self) -> Result<OutcomesResponse, OrchestratorError> {
        let request = self.client.get(format!("{}{OUTCOMES}", self.origin));

        match self.send_and_parse(self.with_auth_headers(request)?).await {
            Err(OrchestratorError::Backend { status: 404, .. }) => Ok(OutcomesResponse::new()),
            answer => answer,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn every_request_carries_x_request_id_header() {
        use tokio::io::AsyncReadExt;
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = stream.read(&mut buf).await.unwrap();
            String::from_utf8_lossy(&buf[..n]).to_string()
        });

        let client = HttpOrchestratorClient::new(format!("http://127.0.0.1:{port}"))
            .with_bearer_token("tok".to_string());

        // fires a request; response will be garbled but server captures the raw headers
        let _ = client.bundles().await;
        let raw = server.await.unwrap();
        assert!(
            raw.to_lowercase().contains("x-request-id"),
            "expected X-Request-Id header in outgoing request, got:\n{raw}"
        );
    }
}
