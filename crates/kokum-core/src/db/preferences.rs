//! Settings by name.

use rusqlite::OptionalExtension;

use super::Db;
use crate::Result;

impl Db {
    pub fn preference(&self, key: &str) -> Result<Option<String>> {
        let mut query = self.conn.prepare_cached("SELECT value FROM preferences WHERE key = ?")?;
        Ok(query.query_row([key], |r| r.get(0)).optional()?)
    }

    pub fn set_preference(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute("INSERT OR REPLACE INTO preferences (key, value) VALUES (?, ?)", [key, value])?;
        Ok(())
    }
}
