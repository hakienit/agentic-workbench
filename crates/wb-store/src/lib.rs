//! Postgres access of the control plane (`docs/p0/02` section 5). No `tokio_postgres` type is public.

pub mod migrate;

pub use migrate::{MigrateError, MigrateReport, Migration, embedded, migrate, migrate_with};
