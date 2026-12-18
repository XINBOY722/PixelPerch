//! Icons growing under the pointer, the nearest most.

/// How much larger the icon right under the pointer gets.
pub const GROWTH: f32 = 0.35;
/// How far the effect reaches, in buttons.
const REACH: f32 = 2.0;
/// One frame, and how much the effect comes or goes in it.
pub const FRAME_MS: u32 = 15;
/// Per frame at normal speed: about 13 frames (200 ms) for the effect to
/// come fully in, more for a calm dock and fewer for a quick one.
const STEP: f32 = 0.08;
/// Share of the remaining distance the effect's centre covers per frame:
/// the icons glide after a moving pointer instead of hopping to it.
const FOLLOW: f32 = 0.35;
/// How much thicker the dock gets with the effect fully in (DIP), so the
/// largest icon keeps its room.
const SWELL: f32 = 10.0;

/// The effect on one dock: where the pointer is along it and where the
/// effect has eased to (DIP), and how far the effect has come in (0 to 1).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Lens {
    /// Where the pointer is (DIP along the dock): where the effect heads.
    pub at: f32,
    /// Where the effect is now, easing after `at` (DIP) so a pointer that
    /// moves along the dock is followed with a glide, not a jump.
    pub shown: f32,
    pub strength: f32,
    pub on: bool,
}

impl Lens {
    /// How large the icon centred at `centre` is, buttons being `cell` long.
    pub fn scale(&self, centre: f32, cell: f32) -> f32 {
        let d = ((centre - self.shown) / cell).abs() / REACH;
        if d >= 1.0 || self.strength <= 0.0 {
            return 1.0;
        }
        let near = (d * std::f32::consts::FRAC_PI_2).cos();
        1.0 + GROWTH * self.eased() * near * near
    }

    /// Starts and ends gently.
    fn eased(&self) -> f32 {
        self.strength * self.strength * (3.0 - 2.0 * self.strength)
    }

    /// How much thicker the dock is now (DIP).
    pub fn swell(&self) -> f32 {
        SWELL * self.eased()
    }

    /// The effect fully in, right at `centre`.
    pub fn full(centre: f32) -> Lens {
        Lens { at: centre, shown: centre, strength: 1.0, on: true }
    }

    /// Neither in nor coming.
    pub fn at_rest(&self) -> bool {
        !self.on && self.strength <= 0.0
    }

    /// The next frame; `None` when the effect is fully in or out and its
    /// centre has settled. A `pace` over 1 takes longer (see `BarSpeed`).
    pub fn step(self, pace: f32) -> Option<Lens> {
        let by = STEP / pace.max(0.1);
        let strength = if self.on { (self.strength + by).min(1.0) } else { (self.strength - by).max(0.0) };
        if !self.on && strength <= 0.0 {
            // Gone: the centre no longer matters. Report the one last value
            // that brings it to rest, never again.
            return (self.strength > 0.0).then_some(Lens { strength: 0.0, shown: self.at, ..self });
        }
        // A share of what is left each frame: a glide, not a hop.
        let k = (FOLLOW / pace.max(0.1)).min(1.0);
        let mut shown = self.shown + (self.at - self.shown) * k;
        if (self.at - shown).abs() < 0.05 {
            shown = self.at;
        }
        (strength != self.strength || shown != self.shown).then_some(Lens { strength, shown, ..self })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_under_the_pointer_grows_most_and_far_ones_not_at_all() {
        let l = Lens { at: 100.0, shown: 100.0, strength: 1.0, on: true };
        assert!((l.scale(100.0, 36.0) - (1.0 + GROWTH)).abs() < 1e-5);
        let (near, next) = (l.scale(136.0, 36.0), l.scale(160.0, 36.0));
        assert!(near > next && next > 1.0);
        assert_eq!(l.scale(200.0, 36.0), 1.0);
        assert_eq!(Lens { strength: 0.0, ..l }.scale(100.0, 36.0), 1.0);
    }

    #[test]
    fn the_dock_swells_with_its_icons() {
        assert_eq!(Lens::default().swell(), 0.0);
        assert_eq!(Lens::full(0.0).swell(), SWELL);
        let half = Lens { strength: 0.5, ..Lens::full(0.0) };
        assert!((half.swell() - SWELL / 2.0).abs() < 1e-4);
        assert!(Lens::default().at_rest() && !half.at_rest());
    }

    fn run(mut l: Lens, pace: f32) -> (f32, i32) {
        let mut n = 0;
        while let Some(next) = l.step(pace) {
            (l, n) = (next, n + 1);
        }
        (l.strength, n)
    }

    #[test]
    fn it_comes_and_goes_in_steps_and_then_rests() {
        assert_eq!(run(Lens { at: 0.0, strength: 0.0, on: true, ..Lens::default() }, 1.0), (1.0, 13));
        assert_eq!(run(Lens { at: 0.0, strength: 1.0, on: false, ..Lens::default() }, 1.0), (0.0, 13));
    }

    #[test]
    fn a_calm_dock_zooms_in_more_steps_and_a_quick_one_in_fewer() {
        let steps = |pace| run(Lens { at: 0.0, strength: 0.0, on: true, ..Lens::default() }, pace);
        assert_eq!(steps(1.5).0, 1.0);
        assert!(steps(1.5).1 > 13 && steps(0.6).1 < 13, "{:?} {:?}", steps(1.5), steps(0.6));
    }

    #[test]
    fn the_effect_glides_after_a_moved_pointer() {
        let l = Lens { at: 100.0, shown: 0.0, strength: 1.0, on: true };
        // The first frame covers a share of the way, not the whole distance.
        let next = l.step(1.0).unwrap();
        assert!(next.shown > 0.0 && next.shown < 100.0);
        assert!((next.shown - 100.0 * FOLLOW).abs() < 1e-3);
        // It catches up and lands exactly on the pointer.
        let mut l = next;
        let mut n = 0;
        while let Some(nx) = l.step(1.0) {
            l = nx;
            n += 1;
        }
        assert_eq!(l.shown, 100.0);
        assert!(n < 20);
        // Settled on the pointer there is nothing left to do.
        assert_eq!(l.step(1.0), None);
    }
}
