use chrono::{DateTime, Utc};
use rb_kernel_core::enums::{LegalDocumentType, Locale};
use serde::{Deserialize, Serialize};

/// One published version of a document in one locale (table `legal_documents`).
#[derive(Debug, Clone, PartialEq)]
pub struct LegalDocument {
    pub id: String,
    pub doc_type: LegalDocumentType,
    pub locale: Locale,
    pub version: String,
    pub content: String,
    pub published_at: DateTime<Utc>,
}

/// The current version of one document type (`None` while nothing is published). Cached as JSON.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Version {
    pub doc_type: LegalDocumentType,
    pub version: Option<String>,
    pub published_at: Option<DateTime<Utc>>,
}
