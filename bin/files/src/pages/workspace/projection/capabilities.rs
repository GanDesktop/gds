//! Unified capability matrix for workspace locations and loaded tab contents.

use super::super::state::model::Contents;
use crate::entities::{file::columns::Column, location::Location};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::pages::workspace) enum FilterAvailability {
    Always,
    WhenActionsExpanded,
    Never,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::pages::workspace) struct LocationCapabilities {
    pub allowed_in_picker: bool,
    pub supports_grid: bool,
    pub filter: FilterAvailability,
}

impl LocationCapabilities {
    pub(in crate::pages::workspace) const fn for_location(location: &Location) -> Self {
        match location {
            Location::Directory(_) | Location::Volume { .. } => Self {
                allowed_in_picker: true,
                supports_grid: true,
                filter: FilterAvailability::Always,
            },
            Location::Remote(_) | Location::Archive(_) => Self {
                allowed_in_picker: false,
                supports_grid: true,
                filter: FilterAvailability::Always,
            },
            Location::Recent | Location::Favorites | Location::Tags(_) => Self {
                allowed_in_picker: true,
                supports_grid: true,
                filter: FilterAvailability::WhenActionsExpanded,
            },
            Location::Network | Location::Volumes | Location::Trash => Self {
                allowed_in_picker: true,
                supports_grid: false,
                filter: FilterAvailability::Never,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::pages::workspace) struct ContentsCapabilities {
    pub supports_details: bool,
    pub configurable_columns: bool,
    pub supports_recursive_search: bool,
}

impl ContentsCapabilities {
    pub(in crate::pages::workspace) const fn for_contents(
        contents: &Contents,
        pure_tag_catalogue: bool,
        has_local_path: bool,
    ) -> Self {
        match contents {
            Contents::Directory => Self {
                supports_details: true,
                configurable_columns: true,
                supports_recursive_search: has_local_path,
            },
            Contents::Places(_) | Contents::Recent(_) | Contents::Archive { .. } => Self {
                supports_details: true,
                configurable_columns: false,
                supports_recursive_search: false,
            },
            Contents::Tags { .. } => Self {
                supports_details: !pure_tag_catalogue,
                configurable_columns: !pure_tag_catalogue,
                supports_recursive_search: false,
            },
            Contents::EmptyRemote
            | Contents::EmptyArchive
            | Contents::Unavailable(_)
            | Contents::Network { .. }
            | Contents::Trash(_)
            | Contents::Remote { .. }
            | Contents::Volumes => Self {
                supports_details: false,
                configurable_columns: false,
                supports_recursive_search: false,
            },
        }
    }
}

pub(in crate::pages::workspace) fn sortable_columns_for_contents(
    contents: &Contents,
) -> Vec<Column> {
    match contents {
        Contents::Directory => Column::ALL.to_vec(),
        Contents::Tags { entries, .. } if !entries.is_empty() => {
            vec![Column::Name, Column::Modified, Column::Type, Column::Size]
        }
        Contents::Remote { .. } | Contents::Archive { .. } => {
            vec![Column::Name, Column::Modified, Column::Type, Column::Size]
        }
        Contents::Trash(_)
        | Contents::Recent(_)
        | Contents::Places(_)
        | Contents::Network { .. }
        | Contents::Tags { .. }
        | Contents::Volumes
        | Contents::EmptyRemote
        | Contents::EmptyArchive
        | Contents::Unavailable(_) => Vec::new(),
    }
}

#[cfg(test)]
mod tests;
