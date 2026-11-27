//! `rb_infra_storage`: object storage through presigned URLs. Keys passed in are logical (no
//! `S3_KEY_PREFIX`); the driver adds the prefix. The trait is [`ObjectStore`]; the S3 driver is
//! behind the `s3` feature.

use std::collections::BTreeMap;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};

#[cfg(feature = "s3")]
pub mod s3;

/// What a storage call can refuse with.
#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    /// The object does not exist (`head`, `get`).
    #[error("storage: object not found")]
    NotFound,
    /// The driver could not be built from its options.
    #[error("storage: bad configuration: {0}")]
    Config(String),
    /// Any other driver failure (network, credentials, signing).
    #[error("storage: {0}")]
    Backend(String),
}

/// Result of a storage call.
pub type StorageResult<T> = Result<T, StorageError>;

/// What the client needs to upload directly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PutRequest {
    /// The presigned URL.
    pub url: String,
    /// The HTTP method (`PUT`).
    pub method: String,
    /// Headers the client must send (the signed ones, without `host`).
    pub headers: BTreeMap<String, String>,
    /// When the URL stops working.
    pub expires_at: DateTime<Utc>,
}

/// The metadata of a stored object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectInfo {
    /// Size in bytes.
    pub size: u64,
    /// The stored content type (empty when none).
    pub content_type: String,
    /// The entity tag, without quotes.
    pub etag: String,
}

/// Presigns uploads and downloads and manages objects; modules see only this trait.
#[async_trait]
pub trait ObjectStore: Send + Sync {
    /// A presigned PUT for `key`; `content_type` and `size` are part of the signature.
    async fn presign_put(
        &self,
        key: &str,
        content_type: &str,
        size: u64,
        ttl: Duration,
    ) -> StorageResult<PutRequest>;

    /// A presigned GET URL for `key`.
    async fn presign_get(&self, key: &str, ttl: Duration) -> StorageResult<String>;

    /// The metadata of `key`; [`StorageError::NotFound`] when missing.
    async fn head(&self, key: &str) -> StorageResult<ObjectInfo>;

    /// Deletes `key`; a missing object is not an error.
    async fn delete(&self, key: &str) -> StorageResult<()>;

    /// Reads a whole object.
    async fn get(&self, key: &str) -> StorageResult<Vec<u8>>;

    /// Writes a whole object.
    async fn put(&self, key: &str, data: Vec<u8>, content_type: &str) -> StorageResult<()>;

    /// Copies an object inside the bucket.
    async fn copy(&self, src_key: &str, dst_key: &str) -> StorageResult<()>;

    /// The bucket the keys live in.
    fn bucket(&self) -> &str;
}
