//! Retained artifact content (ADR-0018).
//!
//! The content that [`OpenProject::write_artifact`] records is kept in the
//! `content` table of the project database, keyed by its SHA-256 digest, so
//! that a rollback can restore it later. Each content is stored once, in the
//! same transaction as the document and its history entry. Content larger
//! than [`MAX_RETAINED_CONTENT`] is recorded in the document but not
//! retained. Content recorded before this table existed, or recorded without
//! its bytes through [`OpenProject::apply`], is not retained either.
//!
//! Digest and size are checked before content is saved and again whenever it
//! is read, so damaged content is reported instead of returned.

use crate::artifacts::digest_bytes;
use crate::{OpenProject, StoreError};
use rusqlite::{Connection, OptionalExtension, params};
use text2create_ir::scalar::Digest;

/// The largest content that is retained, in bytes (64 MiB).
pub const MAX_RETAINED_CONTENT: u64 = 64 * 1024 * 1024;

/// Content to retain with a save, as recorded by its change set.
pub(crate) struct Retain<'a> {
    pub digest: &'a Digest,
    pub size_bytes: u64,
    pub bytes: &'a [u8],
}

impl Retain<'_> {
    fn retained(&self) -> bool {
        self.size_bytes <= MAX_RETAINED_CONTENT
    }

    /// Fails if the bytes do not have the recorded size, or, for content
    /// that is retained, the recorded digest. Called before the transaction
    /// that saves the content.
    pub(crate) fn check(&self) -> Result<(), StoreError> {
        let mismatch = || Err(StoreError::ContentMismatch(self.digest.clone()));
        if self.bytes.len() as u64 != self.size_bytes {
            return mismatch();
        }
        if self.retained() && digest_bytes(self.bytes).0 != *self.digest {
            return mismatch();
        }
        Ok(())
    }

    /// Stores checked content inside the caller's transaction, unless it is
    /// too large to retain. Content that is already stored is not stored
    /// again; a stored copy whose bytes differ (a damaged copy, since the
    /// digest is the same) is replaced with the checked bytes.
    pub(crate) fn save(&self, connection: &Connection) -> Result<(), StoreError> {
        if !self.retained() {
            return Ok(());
        }
        connection.execute(
            "INSERT INTO content (digest, size_bytes, bytes) VALUES (?1, ?2, ?3)
             ON CONFLICT (digest) DO UPDATE
             SET size_bytes = excluded.size_bytes, bytes = excluded.bytes
             WHERE content.size_bytes != excluded.size_bytes OR content.bytes != excluded.bytes",
            params![self.digest.as_str(), self.size_bytes as i64, self.bytes],
        )?;
        Ok(())
    }
}

impl OpenProject {
    /// The retained content with `digest` (ADR-0018), or `None` if it was
    /// not retained: content is retained only when
    /// [`OpenProject::write_artifact`] records it and it is at most
    /// [`MAX_RETAINED_CONTENT`] bytes, so content recorded before this
    /// version or through [`OpenProject::apply`] is not. The size and the
    /// SHA-256 digest of the stored bytes are checked; damaged content is
    /// reported as [`StoreError::Corrupt`] and never returned.
    pub fn retained_content(&self, digest: &Digest) -> Result<Option<Vec<u8>>, StoreError> {
        let row: Option<(i64, Vec<u8>)> = self
            .connection
            .query_row(
                "SELECT size_bytes, bytes FROM content WHERE digest = ?1",
                [digest.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((size_bytes, bytes)) = row else {
            return Ok(None);
        };
        let corrupt = |what: &str| {
            StoreError::Corrupt(format!("the retained content `{}` {what}", digest.as_str()))
        };
        if u64::try_from(size_bytes).ok() != Some(bytes.len() as u64) {
            return Err(corrupt("does not have its recorded size"));
        }
        if bytes.len() as u64 > MAX_RETAINED_CONTENT {
            return Err(corrupt("is larger than retained content can be"));
        }
        if digest_bytes(&bytes).0 != *digest {
            return Err(corrupt("does not match its digest"));
        }
        Ok(Some(bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn database() -> Connection {
        let mut connection = Connection::open_in_memory().unwrap();
        crate::schema::initialize(&mut connection).unwrap();
        connection
    }

    fn retain<'a>(digest: &'a Digest, size_bytes: u64, bytes: &'a [u8]) -> Retain<'a> {
        Retain {
            digest,
            size_bytes,
            bytes,
        }
    }

    fn count(connection: &Connection) -> i64 {
        connection
            .query_row("SELECT count(*) FROM content", [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn content_must_match_its_digest_and_size_before_it_is_saved() {
        let (digest, size) = digest_bytes(b"content");
        assert!(retain(&digest, size, b"content").check().is_ok());
        let other = digest_bytes(b"other").0;
        for wrong in [
            retain(&other, size, b"content"),
            retain(&digest, size + 1, b"content"),
            retain(&digest, size, b"CONTENT"),
            // Content too large to retain is still checked for its size.
            retain(&digest, MAX_RETAINED_CONTENT + 1, b"content"),
        ] {
            assert!(matches!(
                wrong.check(),
                Err(StoreError::ContentMismatch(d)) if d == *wrong.digest
            ));
        }
    }

    #[test]
    fn the_table_refuses_inconsistent_rows() {
        let connection = database();
        let (digest, _) = digest_bytes(b"content");
        let hex = &digest.as_str()["sha256:".len()..];
        let uppercase = format!("sha256:{}", hex.to_uppercase());
        let not_hex = format!("sha256:{}g", &hex[1..]);
        let other_prefix = format!("sha512:{hex}");
        for wrong in [&not_hex, &uppercase, &other_prefix] {
            assert_eq!(wrong.len(), 71);
            assert_ne!(wrong, digest.as_str());
        }
        for (digest, size, bytes) in [
            (digest.as_str(), 6, &b"content"[..]),
            ("md5:abc", 7, &b"content"[..]),
            // The right length, but not lowercase hexadecimal digits.
            (not_hex.as_str(), 7, &b"content"[..]),
            (uppercase.as_str(), 7, &b"content"[..]),
            (other_prefix.as_str(), 7, &b"content"[..]),
            (digest.as_str(), -1, &b""[..]),
        ] {
            assert!(
                connection
                    .execute(
                        "INSERT INTO content (digest, size_bytes, bytes) VALUES (?1, ?2, ?3)",
                        params![digest, size, bytes],
                    )
                    .is_err()
            );
        }
        let large = MAX_RETAINED_CONTENT as i64 + 1;
        assert!(
            connection
                .execute(
                    "INSERT INTO content (digest, size_bytes, bytes) VALUES (?1, ?2, zeroblob(?2))",
                    params![digest.as_str(), large],
                )
                .is_err()
        );
        assert_eq!(count(&connection), 0);

        // A valid row is accepted.
        connection
            .execute(
                "INSERT INTO content (digest, size_bytes, bytes) VALUES (?1, 7, ?2)",
                params![digest.as_str(), &b"content"[..]],
            )
            .unwrap();
        assert_eq!(count(&connection), 1);
    }

    #[test]
    fn saving_the_same_content_twice_stores_it_once() {
        let connection = database();
        let (digest, size) = digest_bytes(b"content");
        retain(&digest, size, b"content").save(&connection).unwrap();
        retain(&digest, size, b"content").save(&connection).unwrap();
        assert_eq!(count(&connection), 1);
    }
}
