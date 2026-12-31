use sqlx::{Pool, Sqlite};

use crate::error::Result;

const MAX_DEVICES: i64 = 50;

#[derive(Clone)]
pub struct WolDeviceStore {
    pool: Pool<Sqlite>,
}

impl WolDeviceStore {
    pub(crate) fn new(pool: Pool<Sqlite>) -> Self {
        Self { pool }
    }

    pub async fn list(&self) -> Result<Vec<(String, String)>> {
        Ok(sqlx::query_as(
            "SELECT mac_address, alias FROM wol_devices ORDER BY alias COLLATE NOCASE, mac_address",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    /// Returns false if inserting a new device would exceed capacity.
    pub async fn upsert(&self, mac_address: &str, alias: &str) -> Result<bool> {
        // Check capacity in the write statement so concurrent inserts cannot overfill the table.
        let result = sqlx::query(
            "INSERT INTO wol_devices (mac_address, alias)
             SELECT ?1, ?2
             WHERE EXISTS (SELECT 1 FROM wol_devices WHERE mac_address = ?1)
                OR (SELECT COUNT(*) FROM wol_devices) < ?3
             ON CONFLICT(mac_address) DO UPDATE SET alias = excluded.alias",
        )
        .bind(mac_address)
        .bind(alias)
        .bind(MAX_DEVICES)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() != 0)
    }

    pub async fn remove(&self, mac_address: &str) -> Result<()> {
        sqlx::query("DELETE FROM wol_devices WHERE mac_address = ?1")
            .bind(mac_address)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}
