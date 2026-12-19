//! Current schema initialization for the unreleased product.

mod ddl;

use rusqlite::Connection;

use self::ddl::CURRENT_SCHEMA;
use crate::Result;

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
    connection.execute_batch(CURRENT_SCHEMA)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_database_creates_and_reopens_current_schema() {
        let mut connection = Connection::open_in_memory().expect("open sqlite");
        configure(&connection).expect("configure");
        run(&mut connection).expect("create current schema");
        run(&mut connection).expect("reopen current schema");
    }
}
