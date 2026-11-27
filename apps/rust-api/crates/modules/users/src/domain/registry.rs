//! The user-data registry: what the account purge does to each table. Tables hold
//! member ids as bare uuid columns (no cross-module foreign keys), so this list is the one place
//! that says a table is covered; `pnpm --filter rust-api check:user-data` fails when a table of
//! `apps/rust-api/migrations` with a member-id column is missing here or a listed table does not
//! exist. The check reads the `table: "<name>"` fields.

/// What the purge does to one table's rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fate {
    /// The module (`crates/modules/<name>`) that deletes the member's rows, in the users purge
    /// job (users) or in its `users.purged` listener.
    Purge(&'static str),
    /// The rows outlive the purge on purpose; the reason says why.
    Keep(&'static str),
    /// The table holds no member data.
    None,
}

/// One table of the registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DataFate {
    pub table: &'static str,
    pub fate: Fate,
}

/// The user-data registry.
pub const REGISTRY: &[DataFate] = &[
    // users, auth: the users purge job (app/purge) and the data export cleanup.
    DataFate {
        table: "users",
        fate: Fate::Keep("Anonymised tombstone so audit rows keep their reference."),
    },
    DataFate {
        table: "identities",
        fate: Fate::Purge("users"),
    },
    DataFate {
        table: "sessions",
        fate: Fate::Purge("users"),
    },
    DataFate {
        table: "consents",
        fate: Fate::Purge("users"),
    },
    DataFate {
        table: "data_exports",
        fate: Fate::Purge("users"),
    },
    // matchmaking
    DataFate {
        table: "matchmaking_requests",
        fate: Fate::Keep(
            "Queue and match slots keyed by the user id only (no personal data); the purge keeps the anonymised users row they point to.",
        ),
    },
    // admin, app-config: staff and product data, no member rows
    DataFate {
        table: "admin_accounts",
        fate: Fate::None,
    },
    DataFate {
        table: "admin_recovery_codes",
        fate: Fate::None,
    },
    DataFate {
        table: "admin_sessions",
        fate: Fate::None,
    },
    DataFate {
        table: "admin_audit_events",
        fate: Fate::Keep("Accountability log; before/after are redacted at write time."),
    },
    DataFate {
        table: "daily_metrics",
        fate: Fate::None,
    },
    DataFate {
        table: "app_configs",
        fate: Fate::None,
    },
    DataFate {
        table: "legal_documents",
        fate: Fate::None,
    },
    // infra/events: the outbox; payloads name members but no column is a member id, and
    // relayed rows are swept after 7 days.
    DataFate {
        table: "outbox_events",
        fate: Fate::None,
    },
];
