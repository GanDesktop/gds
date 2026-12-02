//! Shared catalog sort keys and ordering preferences.

use serde::{Deserialize, Serialize};

/// Primary field used to order sibling images in the catalog.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogSortKey {
    #[default]
    Name,
    Modified,
    Size,
}

/// Direction applied to the active [`CatalogSortKey`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogSortDirection {
    #[default]
    Ascending,
    Descending,
}

impl CatalogSortDirection {
    pub const fn toggled(self) -> Self {
        match self {
            Self::Ascending => Self::Descending,
            Self::Descending => Self::Ascending,
        }
    }
}

/// Complete ordering specification for the image filmstrip catalog.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct CatalogSort {
    pub key: CatalogSortKey,
    pub direction: CatalogSortDirection,
}

impl CatalogSort {
    #[cfg(test)]
    pub const fn new(key: CatalogSortKey, direction: CatalogSortDirection) -> Self {
        Self { key, direction }
    }

    pub const fn toggled_direction(self) -> Self {
        Self {
            key: self.key,
            direction: self.direction.toggled(),
        }
    }

    /// Selects `key`, adopting a natural default direction when switching keys
    /// (newest-first for Modified, largest-first for Size, A→Z for Name) or
    /// toggling direction if `key` is already active.
    pub const fn select_key(self, key: CatalogSortKey) -> Self {
        if self.key as u8 == key as u8 {
            return self.toggled_direction();
        }
        let direction = match key {
            CatalogSortKey::Name => CatalogSortDirection::Ascending,
            CatalogSortKey::Modified | CatalogSortKey::Size => CatalogSortDirection::Descending,
        };
        Self { key, direction }
    }
}
