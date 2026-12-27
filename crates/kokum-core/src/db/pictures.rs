//! Artwork that the user chose.

use rusqlite::{OptionalExtension, params};

use super::Db;
use crate::{Error, Result};

impl Db {
    pub fn picture(&self, id: &str) -> Result<Option<Vec<u8>>> {
        let mut statement = self.conn.prepare_cached("SELECT data FROM pictures WHERE id = ?")?;
        Ok(statement.query_row([id], |r| r.get(0)).optional()?)
    }

    /// Without a picture it has its own artwork again.
    pub fn set_playlist_picture(&mut self, id: i64, picture: Option<&[u8]>) -> Result<()> {
        self.set_picture("playlists", id, picture)
    }

    pub fn set_smart_picture(&mut self, id: i64, picture: Option<&[u8]>) -> Result<()> {
        self.set_picture("smart_playlists", id, picture)
    }

    pub fn set_station_picture(&mut self, id: i64, picture: Option<&[u8]>) -> Result<()> {
        self.set_picture("stations", id, picture)
    }

    /// Triggers delete the old picture. `table` is a name from this file, never user input.
    fn set_picture(&mut self, table: &str, id: i64, picture: Option<&[u8]>) -> Result<()> {
        let tx = self.conn.transaction()?;
        let new = match picture {
            Some(data) => {
                tx.execute("INSERT INTO pictures (data) VALUES (?)", [data])?;
                Some(tx.last_insert_rowid())
            }
            None => None,
        };
        if tx.execute(&format!("UPDATE {table} SET picture = ? WHERE id = ?"), params![new, id])? == 0 {
            // Removed meanwhile; this also takes the picture back.
            return Err(Error::NotFound(if table == "stations" { "station" } else { "playlist" }));
        }
        tx.commit()?;
        Ok(())
    }
}
