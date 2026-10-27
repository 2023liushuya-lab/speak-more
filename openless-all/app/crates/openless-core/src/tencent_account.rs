//! Backend-only Tencent account discovery. Never persists derived account IDs.
use crate::provider_transport::{
    ProviderCancellation, ProviderTransport, ProviderTransportError, ProviderTransportRequest,
};
use crate::{BackendError, BackendErrorCode};
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};
use std::{sync::Arc, time::Duration};

const TIMEOUT: Duration = Duration::from_secs(5);
const HOST: &str = "cam.tencentcloudapi.com";
// Tencent API v3 only accepts form content type for GET. The canonical
// request and the transmitted header must agree; JSON is POST-only.
const CONTENT_TYPE: &str = "application/x-www-form-urlencoded";
pub(crate) const PERMISSION: &str =
    "无法查询腾讯云账号，请为该密钥补充 cam:GetUserAppId 权限后重试。";
pub(crate) const AUTH: &str = "腾讯云账号查询鉴权失败，请检查 SecretId 和 SecretKey 是否匹配。";
pub(crate) const INVALID: &str = "腾讯云账号查询返回无效结果，请稍后重试。";
pub(crate) const FAILED: &str = "腾讯云账号查询失败，请检查账号状态后重试。";
pub(crate) const NETWORK: &str = "无法连接腾讯云账号查询服务，请检查网络后重试。";
pub(crate) const TIMED_OUT: &str = "腾讯云账号查询超时，请检查网络后重试。";
pub(crate) const CANCELLED: &str = "已取消腾讯云账号查询。";
pub(crate) const HTTP_AUTH: &str =
    "腾讯云账号查询被拒绝，请检查密钥及 cam:GetUserAppId 权限后重试。";
pub(crate) const HTTP_FAILED: &str = "腾讯云账号查询请求失败，请稍后重试。";

pub(crate) fn safe_error(message: &str) -> bool {
    [
        PERMISSION,
        AUTH,
        INVALID,
        FAILED,
        NETWORK,
        TIMED_OUT,
        CANCELLED,
        HTTP_AUTH,
        HTTP_FAILED,
    ]
    .contains(&message)
}
fn failure(message: &str) -> BackendError {
    BackendError::new(BackendErrorCode::Provider, message)
        .retryable(matches!(message, NETWORK | TIMED_OUT | HTTP_FAILED))
}
fn hmac(key: &[u8], value: &str) -> Vec<u8> {
    let mut mac =
        <Hmac<Sha256> as KeyInit>::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(value.as_bytes());
    mac.finalize().into_bytes().to_vec()
}
fn signed_request(secret_id: &str, secret_key: &str, timestamp: i64) -> ProviderTransportRequest {
    let date = chrono::DateTime::from_timestamp(timestamp, 0)
        .expect("valid timestamp")
        .format("%Y-%m-%d")
        .to_string();
    let scope = format!("{date}/cam/tc3_request");
    // TC3 GET has no query parameters or payload. Never put key material in a URL.
    let canonical = format!(
        "GET\n/\n\ncontent-type:{CONTENT_TYPE}\nhost:{HOST}\n\ncontent-type;host\n{}",
        hex::encode(Sha256::digest(b""))
    );
    let string_to_sign = format!(
        "TC3-HMAC-SHA256\n{timestamp}\n{scope}\n{}",
        hex::encode(Sha256::digest(canonical.as_bytes()))
    );
    let date_key = hmac(format!("TC3{secret_key}").as_bytes(), &date);
    let service_key = hmac(&date_key, "cam");
    let signing_key = hmac(&service_key, "tc3_request");
    let signature = hex::encode(hmac(&signing_key, &string_to_sign));
    ProviderTransportRequest {
        url: format!("https://{HOST}/"),
        headers: vec![
            ("Content-Type".into(), CONTENT_TYPE.into()),
            ("Host".into(), HOST.into()),
            ("X-TC-Action".into(), "GetUserAppId".into()),
            ("X-TC-Version".into(), "2019-01-16".into()),
            ("X-TC-Timestamp".into(), timestamp.to_string()),
            ("Authorization".into(), format!("TC3-HMAC-SHA256 Credential={secret_id}/{scope}, SignedHeaders=content-type;host, Signature={signature}")),
        ],
        timeout: TIMEOUT,
        max_response_bytes: 32 * 1024,
    }
}
pub(crate) async fn wait_for_cancellation(cancellation: ProviderCancellation) {
    while !cancellation.is_cancelled() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
pub(crate) async fn lookup_app_id(
    secret_id: &str,
    secret_key: &str,
    transport: Arc<dyn ProviderTransport>,
    cancellation: ProviderCancellation,
) -> Result<String, BackendError> {
    if cancellation.is_cancelled() {
        return Err(failure(CANCELLED));
    }
    let request = signed_request(secret_id, secret_key, chrono::Utc::now().timestamp());
    let cancel = cancellation.clone();
    let response = tokio::select! {
        _ = wait_for_cancellation(cancel) => return Err(failure(CANCELLED)),
        response = tokio::time::timeout(TIMEOUT, transport.execute(request, cancellation)) => response.map_err(|_| failure(TIMED_OUT))?.map_err(|err| failure(match err {
            ProviderTransportError::Timeout => TIMED_OUT,
            ProviderTransportError::Cancelled => CANCELLED,
            ProviderTransportError::ResponseTooLarge => INVALID,
            ProviderTransportError::Request => FAILED,
            ProviderTransportError::Connection => NETWORK,
        }))?,
    };
    if !(200..300).contains(&response.status) {
        return Err(failure(if matches!(response.status, 401 | 403) {
            HTTP_AUTH
        } else {
            HTTP_FAILED
        }));
    }
    if response.body.len() > 32 * 1024 {
        return Err(failure(INVALID));
    }
    let value: serde_json::Value =
        serde_json::from_slice(&response.body).map_err(|_| failure(INVALID))?;
    let response = &value["Response"];
    if let Some(code) = response["Error"]["Code"].as_str() {
        return Err(failure(if code.starts_with("UnauthorizedOperation") {
            PERMISSION
        } else if code.starts_with("AuthFailure") {
            AUTH
        } else {
            FAILED
        }));
    }
    response["AppId"]
        .as_u64()
        .filter(|id| *id > 0)
        .map(|id| id.to_string())
        .ok_or_else(|| failure(INVALID))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider_transport::{ProviderTransportRequest, ProviderTransportResponse};
    use futures_util::future::BoxFuture;
    use std::sync::{Arc, Mutex};

    /// Explicit opt-in only: never runs in ordinary tests or prints credentials
    /// or the discovered account. This is an account lookup, not an ASR call.
    #[tokio::test]
    #[ignore = "requires explicitly supplied Tencent credentials and network"]
    async fn live_account_lookup_with_production_transport() {
        let id = std::env::var("SPEAK_MORE_TEST_TENCENT_ID").expect("test ID required");
        let key = std::env::var("SPEAK_MORE_TEST_TENCENT_KEY").expect("test key required");
        let result = lookup_app_id(
            &id,
            &key,
            Arc::new(crate::provider_transport::ReqwestProviderTransport::new()),
            ProviderCancellation::new(),
        )
        .await;
        match result {
            Ok(app_id) => assert!(app_id.parse::<u64>().is_ok_and(|id| id > 0)),
            Err(error) => panic!("account lookup failed: {}", error.message),
        }
    }

    #[tokio::test]
    #[ignore = "requires Tencent credentials; connects ASR then cancels without audio"]
    async fn live_asr_authentication_with_discovered_account() {
        use crate::asr::tencent_cloud::{TencentCloudCredentials, TencentCloudStreamingASR};
        let id = std::env::var("SPEAK_MORE_TEST_TENCENT_ID").expect("test ID required");
        let key = std::env::var("SPEAK_MORE_TEST_TENCENT_KEY").expect("test key required");
        let app_id = lookup_app_id(
            &id,
            &key,
            Arc::new(crate::provider_transport::ReqwestProviderTransport::new()),
            ProviderCancellation::new(),
        )
        .await
        .expect("account discovery failed");
        let client = Arc::new(TencentCloudStreamingASR::new(TencentCloudCredentials {
            app_id,
            secret_id: id,
            secret_key: key,
            model: "Hy-ASR-3.0-preview".into(),
        }));
        let result = client.open_session().await;
        client.cancel();
        assert!(result.is_ok(), "ASR handshake failed: {:?}", result.err());
    }

    struct MockTransport {
        requests: Arc<Mutex<Vec<ProviderTransportRequest>>>,
        body: &'static str,
    }
    impl ProviderTransport for MockTransport {
        fn execute(
            &self,
            request: ProviderTransportRequest,
            _: ProviderCancellation,
        ) -> BoxFuture<'static, Result<ProviderTransportResponse, ProviderTransportError>> {
            self.requests.lock().unwrap().push(request);
            let body = self.body.as_bytes().to_vec();
            Box::pin(async move { Ok(ProviderTransportResponse { status: 200, body }) })
        }
    }
    struct TencentProtocolTransport;
    impl ProviderTransport for TencentProtocolTransport {
        fn execute(
            &self,
            request: ProviderTransportRequest,
            _: ProviderCancellation,
        ) -> BoxFuture<'static, Result<ProviderTransportResponse, ProviderTransportError>> {
            // TC3 GET supports form content type only (Tencent API v3 docs).
            // Mirror the real UnsupportedProtocol response; do not accept a
            // synthetic happy path for a request rejected by the real service.
            let supported = request.headers.iter().any(|(name, value)| {
                name.eq_ignore_ascii_case("Content-Type")
                    && value == "application/x-www-form-urlencoded"
            });
            Box::pin(async move {
                Ok(ProviderTransportResponse {
                    status: 200,
                    body: if supported {
                        br#"{"Response":{"AppId":1234567890}}"#.to_vec()
                    } else {
                        br#"{"Response":{"Error":{"Code":"UnsupportedProtocol"}}}"#.to_vec()
                    },
                })
            })
        }
    }
    #[tokio::test]
    async fn discovers_account_using_tencent_supported_get_protocol() {
        assert_eq!(
            lookup_app_id(
                "synthetic-id",
                "synthetic-key",
                Arc::new(TencentProtocolTransport),
                ProviderCancellation::new()
            )
            .await
            .unwrap(),
            "1234567890"
        );
    }
    #[tokio::test]
    async fn discovers_account_from_only_the_supplied_keys_and_ignores_server_text() {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let transport = Arc::new(MockTransport {
            requests: requests.clone(),
            body: r#"{"Response":{"AppId":1234567890,"RequestId":"ignored"}}"#,
        });
        assert_eq!(
            lookup_app_id(
                "synthetic-id",
                "synthetic-key",
                transport,
                ProviderCancellation::new()
            )
            .await
            .unwrap(),
            "1234567890"
        );
        let requests = requests.lock().unwrap();
        assert_eq!(requests[0].url, "https://cam.tencentcloudapi.com/");
        assert!(requests[0]
            .headers
            .iter()
            .any(|(k, v)| k == "X-TC-Action" && v == "GetUserAppId"));
        assert!(!format!("{:?}", requests[0]).contains("synthetic"));
    }
    #[test]
    fn tc3_get_signature_matches_independent_python_hmac_vector() {
        // Computed independently with Python hashlib/hmac from Tencent's TC3
        // canonical GET recipe; synthetic inputs only, fixed UTC timestamp.
        let request = signed_request("synthetic-id", "synthetic-key", 1551113065);
        let auth = request
            .headers
            .iter()
            .find(|(k, _)| k == "Authorization")
            .unwrap();
        assert_eq!(auth.1, "TC3-HMAC-SHA256 Credential=synthetic-id/2019-02-25/cam/tc3_request, SignedHeaders=content-type;host, Signature=f10afe8db5a55942368243a22f0338001184f7928ea81f147f1765e883f88027");
    }

    #[test]
    fn changing_either_key_changes_authorization_without_reusing_an_account() {
        let header = |id, key| {
            signed_request(id, key, 1551113065)
                .headers
                .into_iter()
                .find(|(name, _)| name == "Authorization")
                .unwrap()
                .1
        };
        assert_eq!(header("synthetic-id", "rotated-key"), "TC3-HMAC-SHA256 Credential=synthetic-id/2019-02-25/cam/tc3_request, SignedHeaders=content-type;host, Signature=21cb94433be331af66b77660a111cbe59482d507c7c1c9d24a5e33d1ead32ad5");
        assert_eq!(header("rotated-id", "synthetic-key"), "TC3-HMAC-SHA256 Credential=rotated-id/2019-02-25/cam/tc3_request, SignedHeaders=content-type;host, Signature=f10afe8db5a55942368243a22f0338001184f7928ea81f147f1765e883f88027");
    }

    #[tokio::test]
    async fn rejects_invalid_account_responses_without_exposing_response_text() {
        for body in [
            "not-json SENSITIVE",
            "{}",
            r#"{"Response":{"AppId":0}}"#,
            r#"{"Response":{"AppId":"123"}}"#,
            r#"{"Response":{"AppId":-1}}"#,
        ] {
            let transport = Arc::new(MockTransport {
                requests: Arc::default(),
                body,
            });
            let error = lookup_app_id("id", "key", transport, ProviderCancellation::new())
                .await
                .unwrap_err();
            assert_eq!(error.message, INVALID);
            assert!(!error.message.contains("SENSITIVE"));
        }
        for (body, expected) in [
            (
                r#"{"Response":{"Error":{"Code":"UnauthorizedOperation","Message":"SENSITIVE"}}}"#,
                PERMISSION,
            ),
            (
                r#"{"Response":{"Error":{"Code":"AuthFailure.SignatureFailure","Message":"SENSITIVE"}}}"#,
                AUTH,
            ),
            (
                r#"{"Response":{"Error":{"Code":"InternalError","Message":"SENSITIVE"}}}"#,
                FAILED,
            ),
        ] {
            let transport = Arc::new(MockTransport {
                requests: Arc::default(),
                body,
            });
            assert_eq!(
                lookup_app_id("id", "key", transport, ProviderCancellation::new())
                    .await
                    .unwrap_err()
                    .message,
                expected
            );
        }
    }

    struct PendingTransport;
    impl ProviderTransport for PendingTransport {
        fn execute(
            &self,
            _: ProviderTransportRequest,
            _: ProviderCancellation,
        ) -> BoxFuture<'static, Result<ProviderTransportResponse, ProviderTransportError>> {
            Box::pin(std::future::pending())
        }
    }
    #[tokio::test(start_paused = true)]
    async fn bounds_hung_transports_and_observes_cancellation() {
        let error = lookup_app_id(
            "id",
            "key",
            Arc::new(PendingTransport),
            ProviderCancellation::new(),
        )
        .await
        .unwrap_err();
        assert_eq!(error.message, TIMED_OUT);
        assert!(error.retryable);
        let token = ProviderCancellation::new();
        let task_token = token.clone();
        let task = tokio::spawn(async move {
            lookup_app_id("id", "key", Arc::new(PendingTransport), task_token).await
        });
        tokio::task::yield_now().await;
        token.cancel();
        let error = task.await.unwrap().unwrap_err();
        assert_eq!(error.message, CANCELLED);
        assert!(!error.retryable);
    }

    struct ErrorTransport(Option<u16>, Option<ProviderTransportError>);
    impl ProviderTransport for ErrorTransport {
        fn execute(
            &self,
            _: ProviderTransportRequest,
            _: ProviderCancellation,
        ) -> BoxFuture<'static, Result<ProviderTransportResponse, ProviderTransportError>> {
            let result = self.1.map(Err).unwrap_or_else(|| {
                Ok(ProviderTransportResponse {
                    status: self.0.unwrap(),
                    body: b"SENSITIVE https://secret-url".to_vec(),
                })
            });
            Box::pin(async move { result })
        }
    }
    #[tokio::test]
    async fn classifies_http_and_transport_errors_without_leaking_details() {
        for (transport, expected) in [
            (ErrorTransport(Some(403), None), HTTP_AUTH),
            (ErrorTransport(Some(503), None), HTTP_FAILED),
            (
                ErrorTransport(None, Some(ProviderTransportError::Connection)),
                NETWORK,
            ),
            (
                ErrorTransport(None, Some(ProviderTransportError::Request)),
                FAILED,
            ),
            (
                ErrorTransport(None, Some(ProviderTransportError::ResponseTooLarge)),
                INVALID,
            ),
            (
                ErrorTransport(None, Some(ProviderTransportError::Timeout)),
                TIMED_OUT,
            ),
            (
                ErrorTransport(None, Some(ProviderTransportError::Cancelled)),
                CANCELLED,
            ),
        ] {
            assert_eq!(
                lookup_app_id(
                    "id",
                    "key",
                    Arc::new(transport),
                    ProviderCancellation::new()
                )
                .await
                .unwrap_err()
                .message,
                expected
            );
        }
    }
}
