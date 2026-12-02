//! Pure-Rust hybrid interaction FSM, text draft transactions, and non-destructive property summary.

mod fsm;
mod mode;
mod preview;
mod style;

pub use mode::{
    ActiveInteraction, CancelOutcome, FinishOutcome, PointerDownInput, PointerDownOutcome,
    PointerModifiers, PointerMoveOutcome, PropertyValue, StyleApplyOutcome, StyleTarget,
    TextEditTarget, ToolFsm, ToolMode, ToolSettings,
};
