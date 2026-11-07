//! Per-profile encrypted storage. Blocking API; call it off the UI thread.
//!
//! # Layout
//!
//! ```text
//! <data_dir>/profiles.json              registry: profile metadata and wrapped keys
//! <data_dir>/profiles/<id>/library.db   games, sources, sessions, tags, settings, ...
//! <data_dir>/profiles/<id>/blobs.db     encrypted art/metadata cache (see [`BlobStore`])
//! ```
//!
//! # Keys
//!
//! Each profile has a random 256-bit data key. It encrypts the library DB (SQLCipher) and the
//! blob store (ChaCha20-Poly1305). Where the data key lives depends on the profile:
//!
//! - No PIN: in the OS keychain through a [`KeyStore`] ([`OsKeyStore`]; [`MemoryKeyStore`] for tests).
//! - PIN: sealed under `Argon2id(PIN, salt)` in the registry. A wrong PIN fails authentication
//!   ([`Error::WrongPin`]). Setting a PIN also yields a one-time recovery key that seals the same
//!   data key, so a forgotten PIN can be reset without re-encrypting the database.
//!
//! Changing or removing the PIN only rewraps the data key. [`ProfileDb::lock`] (or drop) closes
//! the database and zeroizes the key.
//!
//! # SQLCipher
//!
//! The `sqlcipher` cargo feature (off by default) switches rusqlite to
//! `bundled-sqlcipher-vendored-openssl` and keys the DB file with `PRAGMA key`; without it the
//! library DB is plain SQLite (the blob store and the key handling are always encrypted).
//! It builds on this Windows 11 / MSVC machine, but only with Strawberry Perl and NASM ahead of
//! MSYS/Git perl on `PATH` (e.g. `C:\Strawberry\perl\bin;C:\Strawberry\c\bin`), and the first
//! OpenSSL build takes several minutes. Check [`ProfileDb::is_encrypted`] at runtime.
//!
//! # Data model notes
//!
//! - `upsert_game` writes fetched metadata only; hidden flag, tags, collections and
//!   [`GameOverride`]s are user state that a re-sync never touches.
//! - Source playtime and last-played only move forward on upsert, so local tracking survives a
//!   provider sync that reports less.
//! - Merge/split decisions are stored per source pair ([`MergeOverride`]) and are reversible.
//! - Account rows hold non-secret config only; secrets go in the keychain.

mod blobs;
mod crypto;
mod db;
mod error;
mod keystore;
mod profiles;
mod types;

pub use blobs::BlobStore;
pub use crypto::{KdfParams, Key};
pub use db::ProfileDb;
pub use error::{Error, Result};
pub use keystore::{KeyStore, MemoryKeyStore, OsKeyStore};
pub use profiles::{CreatedProfile, ProfileManager};
pub use types::*;
