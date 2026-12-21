//! Primitive integer plane coordinates for a bulk-to-slab transform.
//! This module does not change the source crystal or generate slab sites.
use glam::DVec3;

/// Reduce a nonzero Miller tuple to its signed primitive direction.
/// This is a cut-orientation convention, not a diffraction-order convention.
pub const MAX_MILLER_COMPONENT: u32 = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PlaneBasis {
    pub miller: [i64; 3],
    pub u: [i64; 3],
    pub v: [i64; 3],
    pub step: [i64; 3],
}

fn bezout(a: i64, b: i64) -> (i64, i64, i64) {
    let (mut x, mut y) = (a.abs(), b.abs());
    let (mut s, mut t, mut next_s, mut next_t) = (1, 0, 0, 1);
    while y != 0 {
        let q = x / y;
        (x, y) = (y, x % y);
        (s, next_s) = (next_s, s - q * next_s);
        (t, next_t) = (next_t, t - q * next_t);
    }
    (x, s * a.signum(), t * b.signum())
}

impl PlaneBasis {
    pub(crate) fn new(input: [i32; 3]) -> Result<Self, &'static str> {
        if input
            .iter()
            .any(|x| x.unsigned_abs() > MAX_MILLER_COMPONENT)
        {
            return Err("Miller component is out of bounds.");
        }
        let [h, k, l] = input.map(i64::from);
        let (gcd_hk, _, _) = bezout(h, k);
        let (divisor, _, _) = bezout(gcd_hk, l);
        if divisor == 0 {
            return Err("Miller indices cannot all be zero.");
        }
        let miller @ [h, k, l] = [h / divisor, k / divisor, l / divisor];
        let (g, s, t) = bezout(h, k);
        let (u, v, step) = if g == 0 {
            ([1, 0, 0], [0, l, 0], [0, 0, l])
        } else {
            let (_, r, z) = bezout(g, l);
            // u × v = (h,k,l). A vector with Miller dot product 1
            // completes a unimodular basis, not an index-N sublattice.
            ([k / g, -h / g, 0], [l * s, l * t, -g], [r * s, r * t, z])
        };
        Ok(Self { miller, u, v, step })
    }

    pub(crate) fn geometry(self, basis: [DVec3; 3]) -> Result<PlaneGeometry, &'static str> {
        let [a, b, c] = basis;
        let triple = a.cross(b).dot(c);
        let scale = a.length() * b.length() * c.length();
        if !triple.is_finite() || !scale.is_finite() || triple <= 1e-12 * scale {
            return Err("Slab requires a finite, right-handed, nondegenerate bulk cell.");
        }
        let cart = |[i, j, k]: [i64; 3]| a * i as f64 + b * j as f64 + c * k as f64;
        let (u, v, step) = (cart(self.u), cart(self.v), cart(self.step));
        let cross = u.cross(v);
        let area = cross.length();
        let spacing = triple / area;
        if !area.is_finite() || !spacing.is_finite() || spacing <= 0.0 {
            return Err("Slab plane has invalid metric.");
        }
        let normal = cross / area;
        // Highly skew bases can incur cancellation in the integer transform.
        // Reject inconsistent output rather than generating a wrong plane.
        if (normal.dot(step) - spacing).abs() > 1e-8 * spacing {
            return Err("Slab plane is numerically ill-conditioned.");
        }
        Ok(PlaneGeometry {
            u,
            v,
            normal,
            area,
            spacing,
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct PlaneGeometry {
    pub u: DVec3,
    pub v: DVec3,
    pub normal: DVec3,
    pub area: f64,
    pub spacing: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cross([x, y, z]: [i64; 3], [a, b, c]: [i64; 3]) -> [i64; 3] {
        [y * c - z * b, z * a - x * c, x * b - y * a]
    }
    fn dot(a: [i64; 3], b: [i64; 3]) -> i64 {
        a.into_iter().zip(b).map(|(x, y)| x * y).sum()
    }
    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-10, "{a} != {b}");
    }
    fn skew() -> [DVec3; 3] {
        [
            DVec3::new(4., 0., 0.),
            DVec3::new(2., 4., 0.),
            DVec3::new(0., 0., 6.),
        ]
    }

    #[test]
    fn orbit_plane_basis_is_unimodular_for_all_signed_directions() {
        for h in -12..=12 {
            for k in -12..=12 {
                for l in -12..=12 {
                    if [h, k, l] == [0; 3] {
                        assert!(PlaneBasis::new([h, k, l]).is_err());
                        continue;
                    }
                    let p = PlaneBasis::new([h, k, l]).unwrap();
                    assert_eq!(cross(p.u, p.v), p.miller);
                    assert_eq!(dot(p.miller, p.step), 1);
                    assert_eq!(dot(p.u, p.miller), 0);
                    assert_eq!(dot(p.v, p.miller), 0);
                    let i = [h as i64, k as i64, l as i64];
                    assert_eq!(cross(i, p.miller), [0; 3]);
                    assert!(dot(i, p.miller) > 0);
                }
            }
        }
        assert!(PlaneBasis::new([i32::MIN, 1, 2]).is_err());
        let edge = PlaneBasis::new([512, -511, 512]).unwrap();
        assert_eq!(cross(edge.u, edge.v), edge.miller);
        assert_eq!(dot(edge.miller, edge.step), 1);
    }

    #[test]
    fn skew_235_has_primitive_area_not_merely_correct_normal() {
        let p = PlaneBasis::new([2, 3, 5]).unwrap();
        assert_eq!(p, PlaneBasis::new([4, 6, 10]).unwrap());
        let g = p.geometry(skew()).unwrap();
        near(g.area, 104.919016388832);
        near(g.spacing, 0.914991421995628);
        near((g.normal - DVec3::new(3., 3., 5.).normalize()).length(), 0.);
        near(g.normal.dot(g.u), 0.);
        near(g.normal.dot(g.v), 0.);
        // Deliberate index-2 control: same normal but twice the primitive area.
        near(g.u.cross(g.u + 2. * g.v).length(), 2. * g.area);
        let n = PlaneBasis::new([-2, -3, -5])
            .unwrap()
            .geometry(skew())
            .unwrap();
        near((g.normal + n.normal).length(), 0.);
        near(n.spacing, g.spacing);
    }

    #[test]
    fn skew_100_and_bad_lattices() {
        let p = PlaneBasis::new([1, 0, 0]).unwrap();
        let g = p.geometry(skew()).unwrap();
        near(
            (g.normal - DVec3::new(2., -1., 0.).normalize()).length(),
            0.,
        );
        near(g.spacing, 8. / 5.0_f64.sqrt());
        near(g.area, 12. * 5.0_f64.sqrt());
        assert!(p.geometry([DVec3::X, DVec3::X, DVec3::Z]).is_err());
        assert!(p.geometry([DVec3::X, DVec3::Y, -DVec3::Z]).is_err());
        assert!(p.geometry([DVec3::NAN, DVec3::Y, DVec3::Z]).is_err());
    }
}
