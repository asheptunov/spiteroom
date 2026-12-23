//! V8 recovery in stops. All slider positions sample the same three corners
//! at a pixel. Recomputing the guide strength at each position can reverse
//! a drag, especially along a backlit edge.
use super::super::JOINT_EASING;
use super::{Curve, DecodedRaw, DevelopSettings, Guide, BRIGHT_WEIGHT, LOCAL_STRENGTH};

#[derive(Clone, Copy)]
pub(super) struct Ordered {
    full: Curve,
    strength: f32,
    budget: f32,
    curvature: f32,
    reach: f32,
}

impl Ordered {
    pub(super) fn new(curve: Curve, raw: &DecodedRaw, settings: &DevelopSettings) -> Self {
        let full = curve.anchors.curve(-100., 100.).combined(raw, settings);
        let easing = JOINT_EASING * full.joint;
        Self {
            full,
            strength: Guide::strength(full),
            budget: JOINT_EASING * full.anchors.shadow_stops() * full.joint,
            curvature: easing / (1. - easing),
            // With five or more stops between the two transitions there
            // is room to move the dark ramp up by at most one stop. Keep
            // its slope, the deep toe and the full combined response.
            reach: if settings.adaptive_tone_version.backlit_shadows() {
                let a = full.anchors;
                a.contrast * super::smoothstep(5., 6., a.high - a.low)
            } else {
                0.
            },
        }
    }

    #[inline]
    fn shadows(&self, ev: f32, delta: f32, reach: f32) -> f32 {
        let v = ev + LOCAL_STRENGTH * delta;
        // At the brighter transition a given EV change produces more
        // visible overshoot. Keep full local texture for small differences
        // but cap the guide's influence at strong edges on the moved ramp.
        let excess = delta - delta.clamp(-0.11, 0.11);
        let shifted = v - reach * (1. + LOCAL_STRENGTH * excess);
        self.full.dark(shifted) * self.full.anchors.shadow_stops() + self.full.toe(v)
    }

    #[inline]
    fn highlights(&self, ev: f32, delta: f32) -> f32 {
        let v = ev + LOCAL_STRENGTH * BRIGHT_WEIGHT * delta;
        -self.full.bright(v) * self.full.anchors.highlight_stops()
    }

    #[inline]
    fn joint(&self, ev: f32, delta: f32) -> f32 {
        let v = ev + self.strength * delta;
        self.full.log_gain(v, v)
    }

    // The joint corner must fall between the two single controls. Move it
    // toward that interval by at most the lift already traded for headroom.
    // At zero headroom preserve the full V3 lift even on a textured edge.
    #[inline]
    fn project(&self, joint: f32, cut: f32, lift: f32) -> f32 {
        joint + (joint.clamp(cut, lift) - joint).clamp(-self.budget, self.budget)
    }

    // If the budget runs out, the offending single control must meet the
    // joint corner. Apply only that excess, also when continuing across
    // zero into edits where the two controls move in the same direction.
    #[inline]
    fn single(&self, curve: Curve, ev: f32, delta: f32, [dark, bright]: [f32; 2]) -> f32 {
        if self.reach > 0. && curve.toe_lift > 0. {
            // The expanded corner still has to meet the projected joint
            // corner at zero Highlights, including on high-contrast edges.
            let mut lift = self.shadows(ev, delta, self.reach);
            if self.full.joint < 0.38 {
                lift = lift.max(self.joint(ev, delta) - self.budget);
            }
            return curve.toe_lift * lift + curve.recover * curve.bright(ev + bright * delta);
        }
        let original = curve.log_gain(ev + dark * delta, ev + bright * delta);
        // |delta| <= 0.26 EV. The largest dark ramp slope is 1.5/4.6
        // times full lift, so a budget of 0.076 times lift covers even
        // the full 0.85 guide shift. The bright ramp is weaker. At low
        // contrast the isolated toe is steeper but the guide changes by
        // less than 0.30. No correction can reach a single control here.
        if self.full.joint >= 0.38 {
            return original;
        }
        let joint = self.joint(ev, delta);
        if curve.toe_lift > 0. && joint > self.budget {
            let excess = joint - self.budget - self.shadows(ev, delta, 0.);
            return original + curve.toe_lift * excess.max(0.);
        }
        if curve.highlight_cut > 0. && joint < -self.budget {
            let excess = self.highlights(ev, delta) - (joint + self.budget);
            return original - curve.highlight_cut * excess.max(0.);
        }
        original
    }

    #[inline]
    pub(super) fn log_gain(&self, curve: Curve, ev: f32, delta: f32, strengths: [f32; 2]) -> f32 {
        let x = curve.highlight_cut;
        let y = curve.toe_lift;
        if x == 0. || y == 0. {
            return self.single(curve, ev, delta, strengths);
        }
        let joint = self.joint(ev, delta);
        if x == 1. && y == 1. {
            // The opposite endpoint is on the other side of zero.
            return if self.budget == 0. {
                joint
            } else if joint > 0. {
                self.project(joint, 0., self.shadows(ev, delta, 0.))
            } else {
                self.project(joint, self.highlights(ev, delta), 0.)
            };
        }
        let lift = self.shadows(ev, delta, 0.);
        let cut = self.highlights(ev, delta);
        // Project against the original endpoints, then widen just the
        // positive Shadows corner. This leaves the joint endpoint exact.
        let joint = self.project(joint, cut, lift);
        let lift = if self.reach > 0. {
            self.shadows(ev, delta, self.reach)
        } else {
            lift
        };
        self.interpolate(x, y, cut.min(joint), lift.max(joint), joint)
    }

    #[inline]
    fn interpolate(&self, x: f32, y: f32, cut: f32, lift: f32, joint: f32) -> f32 {
        // Interpolate each triangle on either side of the equal-slider
        // diagonal. Its slopes have the right sign since cut <= joint <= lift.
        let common = x.min(y);
        let amount = x.max(y);
        let linear = (y - common) * lift + (x - common) * cut + common * joint;
        if amount == 1. {
            return linear;
        }
        // Restore the smooth bilinear shoulder where possible. Bound the
        // correction by both the diagonal and this particular slider ratio
        // so neither can reverse as mask opacity scales the two amounts.
        // Along a ray the derivative is linear + (1 - 2*amount)*bend,
        // with |bend| <= |linear|/4 even at maximum headroom.
        let limit = self.curvature * joint.abs();
        let bend = (lift + cut - joint).clamp(-limit, limit) * common;
        let radial = self.curvature * linear.abs();
        linear + (1. - amount) * bend.clamp(-radial, radial)
    }
}
