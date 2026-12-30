//! Released local transport health and private cold connection projection.
//! The authorized launcher passes only the mounted handler's tool count,
//! never a credential or a saved connection/profile document.

use axum::{
    body::Body,
    http::{HeaderValue, header},
    response::Response,
};
use serde_json::{Value, json};
use std::path::Path;

#[derive(Clone, Copy)]
pub(super) struct LocalHealth {
    port: u16,
    mounted_tool_count: Option<usize>,
}

impl LocalHealth {
    /// None is not mounted. Some(0) is a live bearer-only MCP handler
    /// with discovery available but no file grant or advertised tools.
    pub(super) fn new(port: u16, mounted_tool_count: Option<usize>) -> Self {
        Self {
            port,
            mounted_tool_count,
        }
    }

    pub(super) fn mounted(self) -> bool {
        self.mounted_tool_count.is_some()
    }

    fn server_status(self) -> &'static str {
        if self.mounted() { "ready" } else { "stopped" }
    }

    pub(super) fn health(self) -> Value {
        let transports: &[&str] = if self.mounted() {
            &["streamable-http"]
        } else {
            &[]
        };
        // In 1.3.0 ok means the server state is not failed. Stopped
        // is still a responding Dashboard and does not mean MCP is ready.
        json!({
            "ok": true,
            "name": "Rel.AI MCP",
            "version": relai_mcp::RELEASE_APPLICATION_VERSION,
            "transports": transports,
            "serverStatus": self.server_status(),
            // The complete released manifest is not mounted in this port.
            "toolManifestVersion": "",
            "activeToolCount": self.mounted_tool_count.unwrap_or(0),
            "auth": if self.mounted() { "bearer" } else { "disabled" },
        })
    }

    /// The original JSON health representation carries a terminal LF.
    /// Preserve its byte count when the public HEAD branch discards the body.
    pub(super) fn public_response(self) -> Response {
        let mut body = self.health().to_string();
        body.push('\n');
        let length = HeaderValue::from(body.len());
        let mut response = Response::new(Body::from(body));
        let headers = response.headers_mut();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json; charset=utf-8"),
        );
        headers.insert(header::CONTENT_LENGTH, length);
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        response
    }

    /// Local endpoint summary shared by the authorized snapshots and direct
    /// connection route. State paths are labels only; no file is opened.
    pub(super) fn connection_summary(self, trusted_state_dir: Option<&Path>) -> Value {
        let base = format!("http://127.0.0.1:{}", self.port);
        let local_mcp = if self.mounted() {
            format!("{base}/mcp")
        } else {
            String::new()
        };
        let path_label = |file: &str| {
            trusted_state_dir
                .map(|dir| dir.join(file))
                .and_then(|path| path.to_str().map(str::to_owned))
                .unwrap_or_default()
        };
        json!({
            "ok":true,
            "localBaseUrl":base,
            "publicBaseUrl":"",
            "dashboardUrl":format!("{base}/dashboard"),
            "dashboardDataUrl":format!("{base}/api/dashboard/v10?limit=100&requireHttpToken=0"),
            "localBearerMcpUrl":local_mcp,
            "localMcpUrl":local_mcp,
            "bearerMcpUrl":"",
            "chatgptMcpUrl":"",
            "chatgptHealthUrl":"",
            "chatgptAuthMode":"OpenAI Secure MCP Tunnel; the local hop uses Rel.AI bearer authentication.",
            "oauthMetadataUrl":"",
            "authHeader":if self.mounted() {"Authorization: Bearer <REL_AI_MCP_TOKEN>"} else {"not configured"},
            "token":if self.mounted() {"set"} else {"missing"},
            "tokenFile":path_label(".env"),
            "profileFile":path_label("connection.json"),
            "permanentUrlConfigured":false,
            "tunnelId":"",
            "tunnelProvider":"openai-secure-mcp",
            "tunnelMode":"not configured",
            "nextSteps":[],
        })
    }

    pub(super) fn mcp_connection(self, generated_at: &str) -> Value {
        json!({
                "status":self.server_status(),
                // The released renderer interprets "no_requests" as a
                // ready tunnel. No tunnel/remote activity is observed here.
                "activityStatus":"stopped",
                "requestModel":"stateless",
                "protocolVersion":relai_rust::protocol::VERSION,
                "serverInstanceId":"",
                "configurationGeneration":0,
                "credentialGeneration":0,
                "toolManifestVersion":"",
                "toolManifestHash":"",
                "currentActiveToolCount":self.mounted_tool_count.unwrap_or(0),
                "disabledToolCount":0,
                "filteredToolCount":0,
                "externallyVisibleToolCount":0,
                "lastDisconnectReason":"",
                "activeRequestCount":0,
                "lastRequestAt":null,
                "lastRequestMethod":"",
                "lastPrincipal":"",
                "lastAuthenticatedAt":null,
                "lastAuthenticationFailureAt":null,
                "lastAuthMode":"",
                "lastCompletedRequestAt":null,
                "lastSuccessfulRequestAt":null,
                "lastFailedRequestAt":null,
                "lastRecoveredRequestAt":null,
                "lastRequestSucceeded":null,
                "metrics":{
                    "requestsReceived":0,
                    "requestsSucceeded":0,
                    "requestsFailed":0,
                    "requestRecoveries":0,
                    "discoveryRequests":0,
                    "toolListRequests":0,
                    "toolManifestChanges":0,
                },
                "recentEvents":[],
                "revision":0,
                "generatedAt":generated_at,
        })
    }

    pub(super) fn mcp_authentication(self) -> Value {
        json!({
                "status":"awaiting_authentication",
                "authMode":"",
                "lastAuthenticatedAt":null,
                "lastAuthenticationFailureAt":null,
                "staticBearerConfigured":self.mounted(),
        })
    }

    /// Direct endpoint composes the same local launch facts as the snapshot.
    pub(super) fn connection(self, trusted_state_dir: Option<&Path>, generated_at: &str) -> Value {
        let mut view = self.connection_summary(trusted_state_dir);
        view["mcpConnection"] = self.mcp_connection(generated_at);
        view["mcpAuthentication"] = self.mcp_authentication();
        view
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_health_headers_describe_the_get_representation() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        for count in [None, Some(0), Some(2)] {
            let health = LocalHealth::new(3300, count);
            let response = health.public_response();
            assert_eq!(response.status(), axum::http::StatusCode::OK);
            let headers = response.headers();
            assert_eq!(headers[header::CONTENT_TYPE], "application/json; charset=utf-8");
            assert_eq!(headers[header::CACHE_CONTROL], "no-store");
            assert!(!headers.contains_key(header::SET_COOKIE));
            let length = headers[header::CONTENT_LENGTH]
                .to_str()
                .unwrap()
                .parse::<usize>()
                .unwrap();
            let bytes = runtime
                .block_on(axum::body::to_bytes(response.into_body(), 1024))
                .unwrap();
            assert_eq!(bytes.len(), length);
            assert!(bytes.ends_with(b"}\n"));
            assert_eq!(
                serde_json::from_slice::<Value>(&bytes).unwrap(),
                health.health()
            );
        }
    }

    #[test]
    fn zero_tools_does_not_imply_unmounted() {
        for (tool_count, state, auth, url) in [
            (None, "stopped", false, ""),
            (Some(0), "ready", true, "http://127.0.0.1:3300/mcp"),
            (Some(2), "ready", true, "http://127.0.0.1:3300/mcp"),
        ] {
            let health = LocalHealth::new(3300, tool_count);
            let direct = health.connection(None, "stamp");
            let summary = health.connection_summary(None);
            assert_eq!(health.mounted(), auth);
            assert_eq!(health.health()["serverStatus"], state);
            assert_eq!(summary["localMcpUrl"], url);
            assert_eq!(direct["localMcpUrl"], summary["localMcpUrl"]);
            assert_eq!(direct["mcpConnection"], health.mcp_connection("stamp"));
            assert_eq!(direct["mcpAuthentication"], health.mcp_authentication());
            assert_eq!(direct["mcpConnection"]["status"], state);
            assert_eq!(
                direct["mcpConnection"]["currentActiveToolCount"],
                tool_count.unwrap_or(0)
            );
            assert_eq!(direct["mcpConnection"]["activityStatus"], "stopped");
            assert_eq!(
                direct["mcpAuthentication"]["status"],
                "awaiting_authentication"
            );
            assert_eq!(direct["mcpAuthentication"]["staticBearerConfigured"], auth);
            assert_eq!(direct["chatgptMcpUrl"], "");
            assert!(direct["localReadVerified"].is_null());
        }
    }
}
