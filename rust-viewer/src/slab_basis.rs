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

// Geometry-only slab generation. The caller keeps the original chemistry
// and topology in its source model; source_image indexes the expanded cell,
// not the asymmetric unit, so every generated site has stable provenance.
const MAX_SLAB_SITES: usize = 100_000;

#[derive(Clone, Copy, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SlabRequest {
    pub miller: [i32; 3],
    pub repeats: [u32; 3],
    /// Lower, inclusive plane coordinate, in adjacent-plane spacings.
    /// The upper face is termination + repeats[2] and is exclusive.
    pub termination: f64,
    /// Added projected cell height, not the nuclear-plane to nuclear-plane gap.
    pub padding: f64,
    pub normal_periodic: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct SlabSite {
    pub source_image: usize,
    pub bulk_translation: [i64; 3],
    pub cartesian: DVec3,
}

#[derive(Debug)]
pub(crate) struct Slab {
    pub basis: [DVec3; 3],
    pub normal: DVec3,
    pub pbc: [bool; 3],
    pub projected_height: f64,
    pub nuclear_span: f64,
    pub plane_gap: f64,
    pub sites: Vec<SlabSite>,
}

fn integer_cross([a, b, c]: [i64; 3], [x, y, z]: [i64; 3]) -> [i64; 3] {
    [b * z - c * y, c * x - a * z, a * y - b * x]
}

impl SlabRequest {
    pub(crate) fn generate(
        self,
        basis: [DVec3; 3],
        fractions: &[DVec3],
    ) -> Result<Slab, &'static str> {
        use glam::DMat3;

        let [nu, nv, nw] = self.repeats;
        let n = self
            .repeats
            .iter()
            .try_fold(fractions.len(), |n, &r| n.checked_mul(r as usize))
            .filter(|&n| n > 0 && n <= MAX_SLAB_SITES)
            .ok_or("Slab site count exceeds the 100,000-site limit or is empty.")?;
        if !self.termination.is_finite()
            || !(-1.0..=1.0).contains(&self.termination)
            || !self.padding.is_finite()
            || !(0.0..=10_000.0).contains(&self.padding)
        {
            return Err("Slab termination or padding is outside the supported range.");
        }
        let p = PlaneBasis::new(self.miller)?;
        let g = p.geometry(basis)?;
        let bulk = DMat3::from_cols(basis[0], basis[1], basis[2]);
        let cart = |t: [i64; 3]| bulk * DVec3::from_array(t.map(|x| x as f64));
        let step = cart(p.step);
        // Keep the full third lattice translation, including in-plane registry.
        // Padding is added along the signed normal, never by stretching step.
        let vectors = [
            g.u * nu as f64,
            g.v * nv as f64,
            step * nw as f64 + g.normal * self.padding,
        ];
        let height = g.spacing * nw as f64 + self.padding;
        let output = DMat3::from_cols(vectors[0], vectors[1], vectors[2]);
        let output_inverse = output.inverse();
        if !output_inverse.is_finite()
            || (output_inverse * output - DMat3::IDENTITY)
                .to_cols_array()
                .iter()
                .any(|v| !v.is_finite() || v.abs() > 1e-8)
        {
            return Err("Slab output cell is numerically ill-conditioned.");
        }
        let origin = step * self.termination - g.normal * (self.padding * 0.5);
        let inverse_rows = [
            integer_cross(p.v, p.step),
            integer_cross(p.step, p.u),
            p.miller,
        ];
        let mut sites = Vec::with_capacity(n);
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        for (source_image, &f) in fractions.iter().enumerate() {
            if !f.is_finite() || f.min_element() < 0.0 || f.max_element() >= 1.0 {
                return Err("Slab requires finite wrapped base-cell fractional sites.");
            }
            // The integer transform is unimodular. Its inverse has these
            // exact integer cofactor rows; no rounded Cartesian inversion.
            let q = inverse_rows.map(|r| DVec3::from_array(r.map(|x| x as f64)).dot(f));
            let shifts = [
                -q[0].floor() as i64,
                -q[1].floor() as i64,
                (self.termination - q[2]).ceil() as i64,
            ];
            let relative = [
                q[0] + shifts[0] as f64,
                q[1] + shifts[1] as f64,
                q[2] + shifts[2] as f64 - self.termination,
            ];
            if relative.iter().any(|&x| !(0.0..1.0).contains(&x)) {
                return Err("Slab boundary is numerically ambiguous at this precision.");
            }
            for k in 0..nw {
                let z = relative[2] + k as f64;
                if z >= nw as f64 {
                    return Err("Slab upper-face membership is numerically ambiguous.");
                }
                let h = z * g.spacing + self.padding * 0.5;
                lo = lo.min(h);
                hi = hi.max(h);
                for j in 0..nv {
                    for i in 0..nu {
                        let [s, t, w] = [
                            shifts[0] + i as i64,
                            shifts[1] + j as i64,
                            shifts[2] + k as i64,
                        ];
                        let mut translation: [i64; 3] = std::array::from_fn(|axis| {
                            s * p.u[axis] + t * p.v[axis] + w * p.step[axis]
                        });
                        let mut cartesian = bulk * f + cart(translation) - origin;
                        let out_fraction = output_inverse * cartesian;
                        if !out_fraction.is_finite() || out_fraction.abs().max_element() > 1e9 {
                            return Err("Slab Cartesian position is not representable.");
                        }
                        // Adding normal padding changes the tilted box's
                        // lateral fractional coordinates. Wrap only in-plane,
                        // recording the corresponding original bulk translation.
                        let wrap_u = -out_fraction.x.floor() as i64;
                        let wrap_v = -out_fraction.y.floor() as i64;
                        cartesian += vectors[0] * wrap_u as f64 + vectors[1] * wrap_v as f64;
                        for axis in 0..3 {
                            translation[axis] +=
                                wrap_u * nu as i64 * p.u[axis] + wrap_v * nv as i64 * p.v[axis];
                        }
                        sites.push(SlabSite {
                            source_image,
                            bulk_translation: translation,
                            cartesian,
                        });
                    }
                }
            }
        }
        if !height.is_finite() || !vectors.iter().all(|v| v.is_finite()) {
            return Err("Slab lattice is not finite.");
        }
        let nuclear_span = hi - lo;
        Ok(Slab {
            basis: vectors,
            normal: g.normal,
            pbc: [true, true, self.normal_periodic],
            projected_height: height,
            nuclear_span,
            plane_gap: height - nuclear_span,
            sites,
        })
    }
}

#[cfg(test)]
mod slab_tests {
    use super::*;

    fn bulk() -> [DVec3; 3] {
        [
            DVec3::new(4., 0., 0.),
            DVec3::new(2., 4., 0.),
            DVec3::new(0., 0., 6.),
        ]
    }
    fn request(miller: [i32; 3]) -> SlabRequest {
        SlabRequest {
            miller,
            repeats: [1; 3],
            termination: 0.0,
            padding: 0.0,
            normal_periodic: true,
        }
    }
    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} != {b}");
    }
    fn neighbors(basis: [DVec3; 3], pbc: [bool; 3], cutoff: f64) -> usize {
        let mut count = 0;
        for i in -3..=3 {
            for j in -3..=3 {
                for k in -3..=3 {
                    if [i, j, k] == [0; 3] || [i, j, k].iter().zip(pbc).any(|(v, p)| *v != 0 && !p)
                    {
                        continue;
                    }
                    let d = basis[0] * i as f64 + basis[1] * j as f64 + basis[2] * k as f64;
                    count += usize::from(d.length() < cutoff);
                }
            }
        }
        count
    }

    #[test]
    fn skew_repeat_keeps_periodic_registry() {
        let r = request([1, 0, 0]);
        let slab = r.generate(bulk(), &[DVec3::ZERO]).unwrap();
        near(slab.projected_height, 8. / 5.0_f64.sqrt());
        assert_eq!(slab.basis[2], bulk()[0]);
        assert_eq!(neighbors(slab.basis, slab.pbc, 3.8), 0);
        let mut invented = slab.basis;
        invented[2] = slab.normal * slab.projected_height;
        assert_eq!(neighbors(invented, slab.pbc, 3.8), 2);
        assert_eq!(neighbors(invented, [true, true, false], 3.8), 0);
        near((slab.basis[2] - invented[2] - bulk()[1] * 0.4).length(), 0.);
        near(slab.basis[0].cross(slab.basis[1]).dot(slab.basis[2]), 96.);
    }

    #[test]
    fn normal_padding_is_not_the_nuclear_plane_gap() {
        let r = SlabRequest {
            padding: 10.,
            normal_periodic: false,
            ..request([1, 0, 0])
        };
        let slab = r
            .generate(
                bulk(),
                &[DVec3::new(0.25, 0., 0.), DVec3::new(0.75, 0., 0.)],
            )
            .unwrap();
        let d = 8. / 5.0_f64.sqrt();
        near(slab.projected_height, d + 10.);
        near((slab.basis[2] - bulk()[0] - 10. * slab.normal).length(), 0.);
        near(slab.nuclear_span, d / 2.);
        near(slab.plane_gap, 10. + d / 2.);
        assert_eq!(slab.pbc, [true, true, false]);
        near(slab.sites[0].cartesian.dot(slab.normal), 5. + d / 4.);
        near(slab.sites[1].cartesian.dot(slab.normal), 5. + 3. * d / 4.);
    }

    #[test]
    fn high_index_half_open_and_repeated_cosets() {
        let p = DVec3::new(0.125, 0.25, 0.5); // (235)·p = 3.5 exactly.
        let r = SlabRequest {
            termination: -0.5,
            ..request([2, 3, 5])
        };
        let s = r.generate(bulk(), &[p]).unwrap();
        assert_eq!(s.sites.len(), 1);
        near(s.sites[0].cartesian.dot(s.normal), 0.);
        let area = s.basis[0].cross(s.basis[1]).length();
        near(area, 104.919016388832);
        let doubled = SlabRequest {
            repeats: [2, 1, 1],
            ..r
        }
        .generate(bulk(), &[p])
        .unwrap();
        assert_eq!(doubled.sites.len(), 2);
        near(doubled.basis[0].cross(doubled.basis[1]).length(), 2. * area);
        near(
            (doubled.sites[1].cartesian - doubled.sites[0].cartesian - s.basis[0]).length(),
            0.,
        );
        assert_ne!(
            doubled.sites[0].bulk_translation,
            doubled.sites[1].bulk_translation
        );
        let opposite = SlabRequest {
            miller: [-2, -3, -5],
            ..r
        }
        .generate(bulk(), &[p])
        .unwrap();
        near((opposite.normal + s.normal).length(), 0.);
        near(opposite.sites[0].cartesian.dot(opposite.normal), 0.);
    }

    #[test]
    fn bounded_generation_and_provenance() {
        let r = SlabRequest {
            repeats: [2, 3, 4],
            termination: 0.25,
            padding: 2.,
            ..request([2, -3, 5])
        };
        let f = [DVec3::new(0.13, 0.27, 0.46), DVec3::new(0.11, 0.2, 0.36)];
        let s = r.generate(bulk(), &f).unwrap();
        assert_eq!(s.sites.len(), 48);
        let plane = PlaneBasis::new(r.miller).unwrap();
        let a = glam::DMat3::from_cols(bulk()[0], bulk()[1], bulk()[2]);
        let origin = a * DVec3::from_array(plane.step.map(|x| x as f64)) * r.termination - s.normal;
        let mut seen = std::collections::HashSet::new();
        let out = glam::DMat3::from_cols(s.basis[0], s.basis[1], s.basis[2]).inverse();
        for site in &s.sites {
            let fractional = out * site.cartesian;
            assert!(fractional.min_element() >= -1e-9 && fractional.max_element() <= 1. + 1e-9);
            assert!(seen.insert((site.source_image, site.bulk_translation)));
            let source =
                f[site.source_image] + DVec3::from_array(site.bulk_translation.map(|v| v as f64));
            near((site.cartesian + origin - a * source).length(), 0.);
            let h = site.cartesian.dot(s.normal);
            assert!(h >= 1. - 1e-9 && h < s.projected_height - 1.);
        }
        assert!(SlabRequest {
            repeats: [u32::MAX; 3],
            ..r
        }
        .generate(bulk(), &f)
        .is_err());
        assert!(r.generate(bulk(), &[DVec3::NAN]).is_err());
        assert!(r.generate(bulk(), &[DVec3::ONE]).is_err());
        assert!(r.generate(bulk(), &[]).is_err());
    }
}
