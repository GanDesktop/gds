/// Visual presentation variant for [`super::SplitDivider`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SplitVariant {
    /// Continuous full-width `1px` structural hairline (default for full-pane splits).
    #[default]
    Hairline,
    /// Borderless at rest; reveals a centered capsule grip on hover, focus, or drag.
    Subtle,
}

/// Dynamic `[min, max]` CSS pixel bounds for a [`super::SplitDivider`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SplitRange {
    pub min: f32,
    pub max: f32,
}

impl SplitRange {
    #[must_use]
    pub fn new(min: f32, max: f32) -> Self {
        let lo = if min.is_finite() { min.max(0.0) } else { 0.0 };
        let hi = if max.is_finite() { max.max(lo) } else { lo };
        Self { min: lo, max: hi }
    }

    #[must_use]
    pub fn clamp(self, value: f32) -> f32 {
        if value.is_finite() {
            value.clamp(self.min, self.max)
        } else {
            self.min
        }
    }
}
