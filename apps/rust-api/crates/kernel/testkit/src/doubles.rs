//! Test doubles of the infra traits: an in-memory object store and a
//! mailer that record what they are given and can be told to fail. Additive: no suite depends on
//! them but the ones that name them.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use chrono::Utc;
use rb_infra_mailer::{BoxFuture as MailFuture, MailError, Mailer, Message as MailMessage};
use rb_infra_storage::{ObjectInfo, ObjectStore, PutRequest, StorageError, StorageResult};

/// An object store in memory (the "fake S3"): `presign_put` hands out a `memory://` URL, a test
/// stores the object with [`MemoryStore::upload`] and `head` reads it back. With `fail_put` on,
/// every [`ObjectStore::put`] fails.
#[derive(Default)]
pub struct MemoryStore {
    objects: Mutex<HashMap<String, (Vec<u8>, String)>>,
    pub fail_put: AtomicBool,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// What the client does with the presigned PUT.
    pub fn upload(&self, key: &str, data: Vec<u8>, content_type: &str) {
        self.objects
            .lock()
            .unwrap()
            .insert(key.to_owned(), (data, content_type.to_owned()));
    }

    pub fn contains(&self, key: &str) -> bool {
        self.objects.lock().unwrap().contains_key(key)
    }

    pub fn keys(&self) -> Vec<String> {
        let mut k: Vec<String> = self.objects.lock().unwrap().keys().cloned().collect();
        k.sort();
        k
    }
}

#[async_trait]
impl ObjectStore for MemoryStore {
    async fn presign_put(
        &self,
        key: &str,
        content_type: &str,
        _size: u64,
        ttl: Duration,
    ) -> StorageResult<PutRequest> {
        let mut headers = BTreeMap::new();
        headers.insert("content-type".to_owned(), content_type.to_owned());
        Ok(PutRequest {
            url: format!("memory://test-bucket/{key}"),
            method: "PUT".into(),
            headers,
            expires_at: Utc::now() + chrono::Duration::from_std(ttl).unwrap(),
        })
    }

    async fn presign_get(&self, key: &str, _ttl: Duration) -> StorageResult<String> {
        Ok(format!("memory://test-bucket/{key}?get"))
    }

    async fn head(&self, key: &str) -> StorageResult<ObjectInfo> {
        let g = self.objects.lock().unwrap();
        let (data, ct) = g.get(key).ok_or(StorageError::NotFound)?;
        Ok(ObjectInfo {
            size: data.len() as u64,
            content_type: ct.clone(),
            etag: format!("etag-{}", data.len()),
        })
    }

    async fn delete(&self, key: &str) -> StorageResult<()> {
        self.objects.lock().unwrap().remove(key);
        Ok(())
    }

    async fn get(&self, key: &str) -> StorageResult<Vec<u8>> {
        self.objects
            .lock()
            .unwrap()
            .get(key)
            .map(|(d, _)| d.clone())
            .ok_or(StorageError::NotFound)
    }

    async fn put(&self, key: &str, data: Vec<u8>, content_type: &str) -> StorageResult<()> {
        if self.fail_put.load(Ordering::SeqCst) {
            return Err(StorageError::Backend("storage down".into()));
        }
        self.upload(key, data, content_type);
        Ok(())
    }

    async fn copy(&self, src_key: &str, dst_key: &str) -> StorageResult<()> {
        let v = self
            .objects
            .lock()
            .unwrap()
            .get(src_key)
            .cloned()
            .ok_or(StorageError::NotFound)?;
        self.objects.lock().unwrap().insert(dst_key.to_owned(), v);
        Ok(())
    }

    fn bucket(&self) -> &str {
        "test-bucket"
    }
}

/// A mailer that records every message; [`CaptureMailer::fail`] makes `send` fail.
#[derive(Default)]
pub struct CaptureMailer {
    sent: Mutex<Vec<MailMessage>>,
    pub fail: AtomicBool,
}

impl CaptureMailer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sent(&self) -> Vec<MailMessage> {
        self.sent.lock().unwrap().clone()
    }

    /// The messages sent to `address`.
    pub fn to(&self, address: &str) -> Vec<MailMessage> {
        self.sent()
            .into_iter()
            .filter(|m| m.to.iter().any(|t| t == address))
            .collect()
    }
}

impl Mailer for CaptureMailer {
    fn send<'a>(&'a self, message: &'a MailMessage) -> MailFuture<'a, Result<(), MailError>> {
        Box::pin(async move {
            if self.fail.load(Ordering::SeqCst) {
                return Err(MailError::Send("fake smtp down".into()));
            }
            self.sent.lock().unwrap().push(message.clone());
            Ok(())
        })
    }
}
