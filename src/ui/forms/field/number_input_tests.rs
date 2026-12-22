use super::number_input::{
    StepAction, clamp_and_round, format_numeric, parse_numeric_draft, step_numeric_value,
};

#[test]
fn step_numeric_clamps_and_respects_precision() {
    assert_eq!(
        step_numeric_value(1.0, StepAction::Decrement, 1.0, Some(1.0), Some(31.0), 0),
        1.0
    );
    assert_eq!(
        step_numeric_value(30.0, StepAction::Increment, 5.0, Some(1.0), Some(31.0), 0),
        31.0
    );
    assert_eq!(
        step_numeric_value(0.1, StepAction::Increment, 0.2, Some(0.0), Some(1.0), 2),
        0.3
    );
    assert_eq!(format_numeric(-0.0, 0), "0");
    assert_eq!(format_numeric(12.5, 2), "12.50");
}

#[test]
fn parse_numeric_draft_clamps_out_of_range_and_rejects_garbage() {
    assert_eq!(
        parse_numeric_draft(" 45 ", Some(1.0), Some(31.0), 0),
        Some(31.0)
    );
    assert_eq!(
        parse_numeric_draft("-5", Some(0.0), Some(100.0), 0),
        Some(0.0)
    );
    assert_eq!(parse_numeric_draft("abc", Some(0.0), Some(100.0), 0), None);
    assert_eq!(clamp_and_round(12.345, None, None, 2), 12.35);
}
