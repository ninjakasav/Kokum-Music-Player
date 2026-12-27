//! Radio stations.

use rusqlite::params;

use super::Db;
use crate::{Error, Result, Station};

impl Db {
    pub fn stations(&self) -> Result<Vec<Station>> {
        let mut statement = self
            .conn
            .prepare_cached("SELECT id, name, url, picture FROM stations ORDER BY name COLLATE NOCASE, id")?;
        let rows = statement.query_map([], |r| {
            Ok(Station { id: r.get(0)?, name: r.get(1)?, url: r.get(2)?, picture: r.get(3)? })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn add_station(&self, name: &str, url: &str) -> Result<i64> {
        let added =
            self.conn.execute("INSERT OR IGNORE INTO stations (name, url) VALUES (?, ?)", [name, url])?;
        if added == 0 {
            return Err(Error::Settings("This station is already in the list".into()));
        }
        Ok(self.conn.last_insert_rowid())
    }

    pub fn edit_station(&self, id: i64, name: &str, url: &str) -> Result<()> {
        let sql = "UPDATE OR IGNORE stations SET name = ?2, url = ?3 WHERE id = ?1";
        if self.conn.execute(sql, params![id, name, url])? == 0 {
            return Err(Error::Settings("Another station has this address".into()));
        }
        Ok(())
    }

    pub fn remove_station(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM stations WHERE id = ?", [id])?;
        Ok(())
    }
}
