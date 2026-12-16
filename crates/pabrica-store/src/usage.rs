//! Claude usage per turn (DECISIONS U3).

use pabrica_core::{Timestamp, UsageRecord};

use crate::sqlite::{ms, query_all, to_json};
use crate::{Store, StoreError};

impl Store {
    pub fn add_usage(&self, r: &UsageRecord) -> Result<(), StoreError> {
        let json = to_json(r)?;
        self.write(|tx| {
            tx.execute(
                "INSERT INTO usage(at, row_id, operation, model, data) VALUES (?1, ?2, ?3, ?4, ?5)",
                (
                    ms(r.at),
                    r.row.as_ref().map(|x| x.0.as_str()),
                    &r.operation,
                    &r.model,
                    json,
                ),
            )?;
            Ok(())
        })
    }

    /// Usage at or after `since` (everything when `None`), oldest first.
    pub fn usage_since(&self, since: Option<Timestamp>) -> Result<Vec<UsageRecord>, StoreError> {
        let from = since.map(ms).unwrap_or(i64::MIN);
        self.read(|c| {
            query_all(
                c,
                "SELECT data FROM usage WHERE at >= ?1 ORDER BY at, id",
                [from],
            )
        })
    }
}
