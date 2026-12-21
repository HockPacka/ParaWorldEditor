//! How a shape made by a brush, a stamp or a pasted copy joins the ground that
//! is already there.

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Combine {
    /// On top of the ground.
    #[default]
    Add,
    /// Only where the shape is higher.
    Raise,
    /// Only where the shape is lower.
    Carve,
    /// Like `Raise`, with a rounded join.
    MergeUp,
    /// Like `Carve`, with a rounded join.
    MergeDown,
    /// The shape takes the place of the ground.
    Replace,
}

impl Combine {
    pub const ALL: [(Combine, &str, &str); 6] = [
        (Combine::Add, "Add", "The shape is put on top of what is there."),
        (Combine::Raise, "Raise only", "Only raises where the shape is higher: hills join without stacking."),
        (Combine::Carve, "Carve only", "Only lowers where the shape is lower."),
        (Combine::MergeUp, "Soft merge", "Like Raise only, with a rounded join."),
        (Combine::MergeDown, "Soft carve", "Like Carve only, with a rounded join."),
        (Combine::Replace, "Replace", "The ground becomes the shape."),
    ];

    /// Which way brushes without a shape may move the ground: 1 up only, -1
    /// down only, 0 both.
    pub fn direction(self) -> i8 {
        match self {
            Combine::Raise | Combine::MergeUp => 1,
            Combine::Carve | Combine::MergeDown => -1,
            Combine::Add | Combine::Replace => 0,
        }
    }

    /// What the same choice means when digging with Ctrl.
    pub fn flipped(self) -> Self {
        match self {
            Combine::Raise => Combine::Carve,
            Combine::Carve => Combine::Raise,
            Combine::MergeUp => Combine::MergeDown,
            Combine::MergeDown => Combine::MergeUp,
            other => other,
        }
    }

    /// The height where the ground `old` meets the shape `target`. `softness`
    /// is the height difference over which a soft join rounds off.
    pub fn join(self, old: f32, target: f32, softness: f32) -> f32 {
        let round = || {
            let k = softness.max(0.01);
            let h = (k - (old - target).abs()).max(0.0) / k;
            h * h * k * 0.25
        };
        match self {
            // Callers add the shape themselves.
            Combine::Add | Combine::Replace => target,
            Combine::Raise => old.max(target),
            Combine::Carve => old.min(target),
            Combine::MergeUp => old.max(target) + round(),
            Combine::MergeDown => old.min(target) - round(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Shaping {
    pub mode: Combine,
    /// Add only: every dab piles up. Off, a stroke acts once on each point.
    pub build_up: bool,
    /// Height of the shape the height brush draws, in metres.
    pub height: f32,
    pub softness: f32,
    /// The height shapes start from; `None` is where the stroke began.
    pub level: Option<f32>,
    /// How much of the small bumps of the old ground stays on top, 0..1.
    pub keep_detail: f32,
    /// No stroke makes the ground steeper than this many degrees.
    pub max_slope: Option<f32>,
    /// A stroke never lowers ground below this height (Min).
    pub floor: Option<f32>,
    /// A stroke never raises ground above this height (Max).
    pub ceiling: Option<f32>,
}

impl Default for Shaping {
    fn default() -> Self {
        Self { mode: Combine::Add, build_up: true, height: 10.0, softness: 6.0, level: None,
            keep_detail: 0.0, max_slope: Some(60.0), floor: None, ceiling: None }
    }
}

impl Shaping {
    /// Whether the Min / Max limits are set.
    pub fn limits(&self) -> bool {
        self.floor.is_some() || self.ceiling.is_some()
    }

    /// Keeps a new height inside the limits. Ground that already lies outside
    /// stays where it is: a limit stops a stroke, it never moves old ground.
    pub fn clamp(&self, before: f32, after: f32) -> f32 {
        let mut h = after;
        if let Some(top) = self.ceiling { h = h.min(top.max(before)); }
        if let Some(bottom) = self.floor { h = h.max(bottom.min(before)); }
        h
    }

    /// The height brush works as before, without a shape.
    pub fn plain(&self) -> bool {
        self.mode == Combine::Add && self.build_up
    }

    /// The new height of one point. `base` is the ground before the stroke,
    /// `reference` the level shapes start from, `rise` the shape above it,
    /// `weight` fades the effect out at the rim.
    pub fn height_at(&self, mode: Combine, base: f32, reference: f32, rise: f32, weight: f32, detail: f32) -> f32 {
        if mode == Combine::Add { return base + rise; }
        let target = self.level.unwrap_or(reference) + rise + detail * self.keep_detail;
        base + (mode.join(base, target, self.softness) - base) * weight.clamp(0.0, 1.0)
    }
}

/// Cut back what a stroke pushed out steeper than `degrees` over its
/// neighbours, never past the ground from before the stroke. So needles and
/// deep holes cannot form, and cliffs that were there stay.
pub fn limit_slope(heights: &mut [f32], base: &[f32], side: usize, spacing: f32, degrees: f32,
    (x0, z0, x1, z1): (usize, usize, usize, usize)) {
    let step = degrees.clamp(5.0, 89.0).to_radians().tan() * spacing;
    for pass in 0..256 {
        let mut changed = false;
        for n in 0..(z1 - z0 + 1) * (x1 - x0 + 1) {
            // Alternate the direction, so the result does not lean.
            let n = if pass % 2 == 0 { n } else { (z1 - z0 + 1) * (x1 - x0 + 1) - 1 - n };
            let (x, z) = (x0 + n % (x1 - x0 + 1), z0 + n / (x1 - x0 + 1));
            let i = z * side + x;
            let (height, old) = (heights[i], base[i]);
            if height == old || height.is_nan() { continue; }
            let near = [(x > 0).then(|| i - 1), (x + 1 < side).then(|| i + 1),
                (z > 0).then(|| i - side), (z + 1 < side).then(|| i + side)];
            let values = near.into_iter().flatten().map(|j| heights[j]);
            let limited = if height > old {
                height.min((values.fold(f32::MAX, f32::min) + step).max(old))
            } else {
                height.max((values.fold(f32::MIN, f32::max) - step).min(old))
            };
            if (limited - height).abs() > 0.01 {
                heights[i] = limited;
                changed = true;
            }
        }
        if !changed { break; }
    }
}

/// What a height grid has on top of its own smoothed shape.
pub fn detail(heights: &[f32], side: usize) -> Vec<f32> {
    const REACH: usize = 4;
    let blur = |source: &[f32], step: usize, along: &dyn Fn(usize) -> usize| -> Vec<f32> {
        (0..source.len()).map(|i| {
            let at = along(i);
            let (low, high) = (at.saturating_sub(REACH), (at + REACH).min(side - 1));
            // Even on both sides, so a slope is not counted as detail at the edge.
            let reach = (at - low).min(high - at);
            (0..=2 * reach).map(|k| source[i + k * step - reach * step]).sum::<f32>() / (2 * reach + 1) as f32
        }).collect()
    };
    let across = blur(heights, 1, &|i| i % side);
    let smooth = blur(&across, side, &|i| i / side);
    heights.iter().zip(smooth).map(|(h, s)| h - s).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn height_limits_stop_a_stroke_but_never_move_old_ground() {
        let s = Shaping { floor: Some(10.0), ceiling: Some(50.0), ..Default::default() };
        assert_eq!(s.clamp(40.0, 70.0), 50.0);
        assert_eq!(s.clamp(40.0, 0.0), 10.0);
        assert_eq!(s.clamp(40.0, 45.0), 45.0);
        // Ground that already lies above the ceiling is not pulled down by it.
        assert_eq!(s.clamp(60.0, 65.0), 60.0);
        assert_eq!(s.clamp(60.0, 55.0), 55.0);
        assert_eq!(s.clamp(5.0, 2.0), 5.0);
        assert!(!Shaping::default().limits());
    }

    use super::*;

    #[test]
    fn shapes_join_the_ground_as_named() {
        let s = Shaping::default();
        let at = |mode, base, rise| s.height_at(mode, base, 10.0, rise, 1.0, 0.0);
        assert_eq!(at(Combine::Add, 14.0, 5.0), 19.0);
        assert_eq!(at(Combine::Raise, 14.0, 5.0), 15.0);
        assert_eq!(at(Combine::Raise, 18.0, 5.0), 18.0);
        assert_eq!(at(Combine::Carve, 8.0, -5.0), 5.0);
        assert_eq!(at(Combine::Replace, 40.0, 5.0), 15.0);
        // A soft join is rounded where both are alike, and exact far apart.
        assert!((at(Combine::MergeUp, 15.0, 5.0) - 16.5).abs() < 0.001);
        assert_eq!(at(Combine::MergeUp, 30.0, 5.0), 30.0);
        assert_eq!(s.height_at(Combine::Raise, 14.0, 10.0, 8.0, 0.0, 0.0), 14.0);
    }

    #[test]
    fn a_needle_is_cut_back_and_an_old_cliff_stays() {
        let side = 17;
        let mut base = vec![0.0_f32; side * side];
        for i in 0..side * side { if i % side > 12 { base[i] = 40.0; } }
        let mut heights = base.clone();
        heights[8 * side + 4] = 30.0;
        limit_slope(&mut heights, &base, side, 2.0, 45.0, (0, 0, 16, 16));
        assert!((heights[8 * side + 4] - 2.0).abs() < 0.02);
        assert_eq!(heights[8 * side + 14], 40.0);
    }

    #[test]
    fn detail_is_the_bumps_and_not_the_slope() {
        let side = 17;
        let mut ramp: Vec<f32> = (0..side * side).map(|i| (i % side) as f32 * 3.0).collect();
        assert!(detail(&ramp, side).iter().all(|d| d.abs() < 0.001));
        ramp[8 * side + 8] += 9.0;
        assert!(detail(&ramp, side)[8 * side + 8] > 7.0);
    }
}
