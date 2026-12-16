//! The SQLite store: one writer thread, a small read pool. Owned by stream S1.

use std::path::Path;

use crate::StoreError;

pub struct Store {
    _private: (),
}

impl Store {
    /// Opens the database and runs migrations.
    pub fn open(path: &Path) -> Result<Store, StoreError> {
        Err(StoreError::Other(format!(
            "store not built yet ({})",
            path.display()
        )))
    }

    /// An in-memory database, for tests.
    pub fn open_in_memory() -> Result<Store, StoreError> {
        Err(StoreError::Other("store not built yet".into()))
    }
}
