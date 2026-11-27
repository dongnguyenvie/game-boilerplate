//! The S3-compatible driver (AWS S3, MinIO, R2) on aws-sdk-s3. Blank credentials still build the
//! driver: the app boots and only the first storage call fails.

use std::collections::BTreeMap;
use std::time::Duration;

use async_trait::async_trait;
use aws_sdk_s3::Client;
use aws_sdk_s3::config::{BehaviorVersion, Credentials, Region};
use aws_sdk_s3::error::{DisplayErrorContext, SdkError};
use aws_sdk_s3::presigning::PresigningConfig;
use aws_sdk_s3::primitives::ByteStream;
use chrono::Utc;

use crate::{ObjectInfo, ObjectStore, PutRequest, StorageError, StorageResult};

/// Options of the driver (the `S3_*` env, mapped by `app`).
#[derive(Debug, Clone, Default)]
pub struct S3Options {
    pub bucket: String,
    pub region: String,
    pub access_key_id: Option<String>,
    pub secret_access_key: Option<String>,
    /// A custom endpoint (MinIO, R2); addressed path-style.
    pub endpoint: Option<String>,
    /// Prepended to every key; a `/` is added when missing.
    pub key_prefix: String,
}

/// The S3 [`ObjectStore`].
pub struct S3Store {
    client: Client,
    bucket: String,
    prefix: String,
}

impl S3Store {
    /// Builds the client (no network call).
    pub fn new(o: S3Options) -> StorageResult<Self> {
        let mut c = aws_sdk_s3::Config::builder()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new(o.region.clone()))
            .force_path_style(true);
        if let Some(k) = o.access_key_id.as_deref().filter(|k| !k.is_empty()) {
            c = c.credentials_provider(Credentials::new(
                k,
                o.secret_access_key.clone().unwrap_or_default(),
                None,
                None,
                "rb-static",
            ));
        }
        if let Some(e) = o.endpoint.as_deref().filter(|e| !e.is_empty()) {
            c = c.endpoint_url(e);
        }
        let client = Client::from_conf(c.build());
        let mut prefix = o.key_prefix;
        if !prefix.is_empty() && !prefix.ends_with('/') {
            prefix.push('/');
        }
        Ok(Self {
            client,
            bucket: o.bucket,
            prefix,
        })
    }

    fn key(&self, k: &str) -> String {
        format!("{}{}", self.prefix, k.trim_start_matches('/'))
    }
}

fn map<E>(e: SdkError<E>) -> StorageError
where
    E: std::error::Error + Send + Sync + 'static,
{
    if let SdkError::ServiceError(s) = &e
        && s.raw().status().as_u16() == 404
    {
        return StorageError::NotFound;
    }
    StorageError::Backend(DisplayErrorContext(&e).to_string())
}

fn presign_cfg(ttl: Duration) -> StorageResult<PresigningConfig> {
    PresigningConfig::expires_in(ttl).map_err(|e| StorageError::Config(e.to_string()))
}

#[async_trait]
impl ObjectStore for S3Store {
    async fn presign_put(
        &self,
        key: &str,
        content_type: &str,
        size: u64,
        ttl: Duration,
    ) -> StorageResult<PutRequest> {
        // Content-Type and Content-Length are signed: a body of another size or
        // type is rejected by the store.
        let req = self
            .client
            .put_object()
            .bucket(&self.bucket)
            .key(self.key(key))
            .content_type(content_type)
            .content_length(i64::try_from(size).unwrap_or(i64::MAX))
            .presigned(presign_cfg(ttl)?)
            .await
            .map_err(map)?;
        let headers: BTreeMap<String, String> = req
            .headers()
            .filter(|(n, _)| !n.eq_ignore_ascii_case("host"))
            .map(|(n, v)| (n.to_owned(), v.to_owned()))
            .collect();
        let expires_at = Utc::now() + chrono::Duration::from_std(ttl).unwrap_or_default();
        Ok(PutRequest {
            url: req.uri().to_owned(),
            method: req.method().to_owned(),
            headers,
            expires_at,
        })
    }

    async fn presign_get(&self, key: &str, ttl: Duration) -> StorageResult<String> {
        let req = self
            .client
            .get_object()
            .bucket(&self.bucket)
            .key(self.key(key))
            .presigned(presign_cfg(ttl)?)
            .await
            .map_err(map)?;
        Ok(req.uri().to_owned())
    }

    async fn head(&self, key: &str) -> StorageResult<ObjectInfo> {
        let m = self
            .client
            .head_object()
            .bucket(&self.bucket)
            .key(self.key(key))
            .send()
            .await
            .map_err(map)?;
        Ok(ObjectInfo {
            size: u64::try_from(m.content_length().unwrap_or(0)).unwrap_or(0),
            content_type: m.content_type().unwrap_or_default().to_owned(),
            etag: m.e_tag().unwrap_or_default().trim_matches('"').to_owned(),
        })
    }

    async fn delete(&self, key: &str) -> StorageResult<()> {
        self.client
            .delete_object()
            .bucket(&self.bucket)
            .key(self.key(key))
            .send()
            .await
            .map(|_| ())
            .map_err(map)
    }

    async fn get(&self, key: &str) -> StorageResult<Vec<u8>> {
        let o = self
            .client
            .get_object()
            .bucket(&self.bucket)
            .key(self.key(key))
            .send()
            .await
            .map_err(map)?;
        let b = o
            .body
            .collect()
            .await
            .map_err(|e| StorageError::Backend(e.to_string()))?;
        Ok(b.into_bytes().to_vec())
    }

    async fn put(&self, key: &str, data: Vec<u8>, content_type: &str) -> StorageResult<()> {
        self.client
            .put_object()
            .bucket(&self.bucket)
            .key(self.key(key))
            .content_type(content_type)
            .body(ByteStream::from(data))
            .send()
            .await
            .map(|_| ())
            .map_err(map)
    }

    async fn copy(&self, src_key: &str, dst_key: &str) -> StorageResult<()> {
        let src = format!("{}/{}", self.bucket, self.key(src_key));
        self.client
            .copy_object()
            .bucket(&self.bucket)
            .copy_source(src)
            .key(self.key(dst_key))
            .send()
            .await
            .map(|_| ())
            .map_err(map)
    }

    fn bucket(&self) -> &str {
        &self.bucket
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn store(prefix: &str, endpoint: &str) -> S3Store {
        S3Store::new(S3Options {
            bucket: "bkt".into(),
            region: "us-east-1".into(),
            access_key_id: Some("AKIDEXAMPLE".into()),
            secret_access_key: Some("secret".into()),
            endpoint: Some(endpoint.into()),
            key_prefix: prefix.into(),
        })
        .unwrap()
    }

    #[test]
    fn key_prefix_normalised() {
        let e = "http://localhost:9";
        assert_eq!(store("", e).key("a/b.jpg"), "a/b.jpg");
        assert_eq!(store("env", e).key("a/b.jpg"), "env/a/b.jpg");
        assert_eq!(store("env/", e).key("a/b.jpg"), "env/a/b.jpg");
        assert_eq!(store("env", e).key("/a/b.jpg"), "env/a/b.jpg");
        assert_eq!(store("env/", e).key("///a"), "env/a");
    }

    #[tokio::test]
    async fn presign_put_headers() {
        let s = store("env", "http://localhost:9000");
        let r = s
            .presign_put(
                "photos/1.jpg",
                "image/jpeg",
                12345,
                Duration::from_secs(300),
            )
            .await
            .unwrap();
        assert_eq!(r.method, "PUT");
        assert!(
            r.url
                .starts_with("http://localhost:9000/bkt/env/photos/1.jpg?"),
            "{}",
            r.url
        );
        assert!(r.url.contains("X-Amz-Signature="));
        assert!(r.url.contains("X-Amz-Expires=300"));
        // content-length and content-type are part of the signature
        let signed = r.url.split("X-Amz-SignedHeaders=").nth(1).unwrap();
        let signed = signed.split('&').next().unwrap().replace("%3B", ";");
        for h in ["content-length", "content-type", "host"] {
            assert!(
                signed.split(';').any(|x| x == h),
                "{h} not signed: {signed}"
            );
        }
        // the client is told to send them, but not host
        assert_eq!(
            r.headers.get("content-type").map(String::as_str),
            Some("image/jpeg")
        );
        assert_eq!(
            r.headers.get("content-length").map(String::as_str),
            Some("12345")
        );
        assert!(!r.headers.keys().any(|k| k.eq_ignore_ascii_case("host")));
        let left = (r.expires_at - chrono::Utc::now()).num_seconds();
        assert!((290..=300).contains(&left), "{left}");
        // another size gives another signature
        let r2 = s
            .presign_put("photos/1.jpg", "image/jpeg", 999, Duration::from_secs(300))
            .await
            .unwrap();
        assert_ne!(
            r.url.split("X-Amz-Signature=").nth(1),
            r2.url.split("X-Amz-Signature=").nth(1)
        );
        // a ttl over 7 days is a config error, not a panic
        assert!(matches!(
            s.presign_put("k", "t", 1, Duration::from_secs(8 * 86400))
                .await,
            Err(StorageError::Config(_))
        ));
        assert_eq!(s.bucket(), "bkt");
    }

    #[tokio::test]
    async fn presign_get_url() {
        let s = store("env/", "http://localhost:9000");
        let u = s
            .presign_get("/a.jpg", Duration::from_secs(60))
            .await
            .unwrap();
        assert!(u.starts_with("http://localhost:9000/bkt/env/a.jpg?"), "{u}");
        assert!(u.contains("X-Amz-Signature=") && u.contains("X-Amz-Expires=60"));
    }

    async fn serve(app: axum::Router) -> String {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        base
    }

    #[tokio::test]
    async fn head_missing_is_not_found() {
        use axum::http::StatusCode;
        use axum::routing::any;
        // MinIO is not available on this machine (image pull denied), so a mock S3 answers.
        let base =
            serve(axum::Router::new().fallback(any(|| async { StatusCode::NOT_FOUND }))).await;
        let s = store("", &base);
        assert!(matches!(
            s.head("missing.jpg").await,
            Err(StorageError::NotFound)
        ));
        // an unreachable store is a backend error
        let down = store("", "http://127.0.0.1:1");
        assert!(matches!(
            down.head("x").await,
            Err(StorageError::Backend(_))
        ));
    }

    #[tokio::test]
    async fn head_reads_metadata() {
        use axum::http::{HeaderMap, HeaderValue, StatusCode};
        use axum::routing::any;
        let base = serve(axum::Router::new().fallback(any(|| async {
            let mut h = HeaderMap::new();
            h.insert("content-type", HeaderValue::from_static("image/png"));
            h.insert("content-length", HeaderValue::from_static("42"));
            h.insert("etag", HeaderValue::from_static("\"abc123\""));
            (StatusCode::OK, h)
        })))
        .await;
        let info = store("env", &base).head("a.png").await.unwrap();
        assert_eq!(info.size, 42);
        assert_eq!(info.content_type, "image/png");
        assert_eq!(info.etag, "abc123");
    }
}
