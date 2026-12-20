//! Motion in display coordinates for the Skyhand arrow only. Never sample or
//! move the system cursor. The target is always the original, verified tip.
use super::Mark;

type Point = (f64, f64);

pub(super) struct Motion {
    from: Point,
    control: Point,
    to: Point,
    pub(super) duration: f64,
}

impl Mark {
    pub(super) fn motion(&self, width: i32, height: i32, scale: f64) -> Motion {
        let (w, h) = (f64::from(width - 1), f64::from(height - 1));
        let (x, y) = (f64::from(self.x), f64::from(self.y));
        let from = match self.previous {
            Some((a, b)) if (0..width).contains(&a) && (0..height).contains(&b) => {
                (f64::from(a), f64::from(b))
            }
            _ => {
                // Approach from the direction of the bar. Start nearby so an
                // unrelated window never gets a full-screen flyover.
                let (mut dx, mut dy) = (w * 0.5 - x, (72. * scale).min(h * 0.15) - y);
                if dx.hypot(dy) < 64. * scale {
                    (dx, dy) = (w * 0.30 - x, h * 0.75 - y);
                }
                // A short approach keeps direct input responsive. Guides
                // still travel farther so the eye can follow a new target.
                let reach = if self.click { 108. } else { 196. };
                let portion = (reach * scale / dx.hypot(dy)).min(1.);
                (x + dx * portion, y + dy * portion)
            }
        };
        let (dx, dy) = (x - from.0, y - from.1);
        let distance = dx.hypot(dy);
        let mid = ((from.0 + x) * 0.5, (from.1 + y) * 0.5);
        // Bend toward the display interior. A quadratic's midpoint has half
        // the control point offset, so the visible bow is at most 32 points.
        let side = if (w * 0.5 - mid.0) * -dy + (h * 0.5 - mid.1) * dx < 0. {
            -1.
        } else {
            1.
        };
        let bend = side * (64. * scale / distance.max(1.)).min(0.12);
        let control = (
            (mid.0 - bend * dy).clamp(0., w),
            (mid.1 + bend * dx).clamp(0., h),
        );
        let travel = (distance / scale).sqrt();
        let seconds = if self.click {
            0.055 + (0.0065 * travel).min(0.30)
        } else {
            0.24 + (0.008 * travel).min(0.34)
        };
        Motion {
            from,
            control,
            to: (x, y),
            duration: (seconds / f64::from(self.speed.clamp(0.25, 4.))).clamp(0.11, 1.6),
        }
    }
}

impl Motion {
    pub(super) fn point(&self, elapsed: f64) -> Point {
        if elapsed >= self.duration {
            return self.to;
        }
        let t = (elapsed / self.duration).max(0.);
        // Minimum-jerk timing gives zero velocity and acceleration at both ends.
        let u = t * t * t * (10. + t * (-15. + 6. * t));
        let v = 1. - u;
        let axis = |a, b, c| v * v * a + 2. * v * u * b + u * u * c;
        (
            axis(self.from.0, self.control.0, self.to.0),
            axis(self.from.1, self.control.1, self.to.1),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_actions_land_quickly_and_guides_remain_easy_to_follow() {
        for scale in [1., 2.] {
            let click = Mark::new(700, 400, None, 1.).motion(1280, 900, scale);
            let guide = Mark::new(700, 400, Some("Here"), 1.).motion(1280, 900, scale);
            assert!((0.11..0.15).contains(&click.duration));
            assert!(guide.duration > 0.30);
            assert_eq!(click.point(click.duration), guide.point(guide.duration));
        }
    }

    #[test]
    fn curved_approach_eases_to_an_exact_stop_without_overshoot() {
        let mut mark = Mark::new(900, 400, None, 1.);
        mark.previous = Some((100, 400));
        let motion = mark.motion(1280, 900, 1.);
        let at = |t: f64| motion.point(motion.duration * t);
        assert_eq!(at(0.), (100., 400.));
        assert_eq!(at(1.), (900., 400.));
        assert_eq!(at(2.), at(1.));
        assert!(at(0.5).1 > 400. && at(0.5).1 <= 432.);
        assert!(at(0.1).0 - at(0.).0 < at(0.5).0 - at(0.4).0);
        assert!(at(1.).0 - at(0.9).0 < at(0.6).0 - at(0.5).0);
        assert!((0..100).all(|i| at(i as f64 / 100.).0 <= at((i + 1) as f64 / 100.).0));
        mark.previous = Some((850, 400));
        assert!(mark.motion(1280, 900, 1.).duration < motion.duration);
    }

    #[test]
    fn screen_edges_and_repeated_targets_are_stable_at_both_scales() {
        for scale in [1., 2.] {
            for (x, y) in [(0, 0), (1919, 0), (1919, 1079), (0, 1079), (960, 72)] {
                let mut mark = Mark::new(x, y, Some("Here"), 1.);
                for previous in [None, Some((-1, -1)), Some((1919, 0)), Some((x, y))] {
                    mark.previous = previous;
                    let motion = mark.motion(1920, 1080, scale);
                    for step in 0..=100 {
                        let p = motion.point(f64::from(step) / 100. * motion.duration);
                        assert!((0.0..1920.).contains(&p.0) && (0.0..1080.).contains(&p.1));
                        if previous == Some((x, y)) {
                            assert!((p.0 - f64::from(x)).hypot(p.1 - f64::from(y)) < 1e-6);
                        }
                    }
                }
            }
        }
    }
}
