use super::calendar_pickers::{decade_grid_years, month_grid_cells};

#[test]
fn month_and_decade_grids_emit_twelve_ordered_entries() {
    let months = month_grid_cells(2026);
    assert_eq!(months.len(), 12);
    assert_eq!(months[0], (2026, 1));
    assert_eq!(months[11], (2026, 12));

    let years = decade_grid_years(2021);
    assert_eq!(years.len(), 12);
    assert_eq!(years[0], 2021);
    assert_eq!(years[11], 2032);
}
