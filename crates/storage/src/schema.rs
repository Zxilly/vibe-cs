//! Exact schema contract for the current, unreleased product.

mod ddl;

use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};

use self::ddl::CURRENT_SCHEMA;
use crate::{Result, StorageError};

pub(crate) fn configure(connection: &Connection) -> Result<()> {
    connection.busy_timeout(std::time::Duration::from_secs(5))?;
    connection.execute_batch(
        "PRAGMA foreign_keys = ON;\n\
         PRAGMA journal_mode = WAL;\n\
         PRAGMA synchronous = NORMAL;",
    )?;
    Ok(())
}

pub(crate) fn run(connection: &mut Connection) -> Result<()> {
    let table_count = connection.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
        [],
        |row| row.get::<_, i64>(0),
    )?;
    let fingerprint = schema_fingerprint();
    if table_count == 0 {
        let transaction = connection.transaction()?;
        transaction.execute_batch(CURRENT_SCHEMA)?;
        transaction.execute(
            "INSERT INTO storage_contract(singleton, fingerprint) VALUES (1, ?1)",
            params![fingerprint],
        )?;
        transaction.commit()?;
        return Ok(());
    }

    let stored = connection
        .query_row(
            "SELECT fingerprint FROM storage_contract WHERE singleton = 1",
            [],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(|error| match error {
            rusqlite::Error::SqliteFailure(_, Some(message))
                if message.contains("no such table: storage_contract") =>
            {
                StorageError::CurrentSchemaRequired
            }
            other => StorageError::Database(other),
        })?;
    if stored.as_deref() != Some(fingerprint.as_str()) {
        return Err(StorageError::CurrentSchemaRequired);
    }
    Ok(())
}

fn schema_fingerprint() -> String {
    hex::encode(Sha256::digest(CURRENT_SCHEMA.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_database_uses_only_the_current_schema_contract() {
        let mut connection = Connection::open_in_memory().expect("open sqlite");
        configure(&connection).expect("configure");
        run(&mut connection).expect("create current schema");
        run(&mut connection).expect("reopen current schema");

        assert_eq!(
            connection
                .query_row(
                    "SELECT fingerprint FROM storage_contract WHERE singleton = 1",
                    [],
                    |row| row.get::<_, String>(0),
                )
                .expect("current contract"),
            schema_fingerprint()
        );
    }

    #[test]
    fn pre_contract_database_is_rejected() {
        let mut connection = Connection::open_in_memory().expect("open sqlite");
        connection
            .execute_batch("CREATE TABLE experimental_product_data(id TEXT PRIMARY KEY);")
            .expect("non-current schema fixture");

        assert!(matches!(
            run(&mut connection),
            Err(StorageError::CurrentSchemaRequired)
        ));
    }

    #[test]
    fn different_contract_is_rejected() {
        let mut connection = Connection::open_in_memory().expect("open sqlite");
        connection
            .execute_batch(
                "CREATE TABLE storage_contract(\
                    singleton INTEGER PRIMARY KEY NOT NULL,\
                    fingerprint TEXT NOT NULL\
                 );\
                 INSERT INTO storage_contract(singleton, fingerprint) VALUES (1, 'other');",
            )
            .expect("different contract fixture");

        assert!(matches!(
            run(&mut connection),
            Err(StorageError::CurrentSchemaRequired)
        ));
    }
}
