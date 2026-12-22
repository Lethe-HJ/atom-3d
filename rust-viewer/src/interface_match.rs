//! Bounded two-dimensional coherent interface matching.
//!
//! All matrices are column-major. Enumerate every HNF sublattice through
//! determinant 16, Gauss-reduce its basis, then compare small proper
//! unimodular correspondences. This is a bounded search, not a proof of the
//! global optimum across arbitrary supercells, twists or strains.
//! The substrate stays rigid; the in-plane deformation acts on the film only.
use glam::{DMat2, DVec2, DVec3};

pub(crate) const MAX_DETERMINANT: u32 = 16;
pub(crate) const MAX_CANDIDATES: usize = 16;
const MAX_COEFFICIENT: i64 = 1_000_000;
const MAX_EVALUATIONS: usize = 1_000_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct IntegerBasis(pub [[i64; 2]; 2]);

impl IntegerBasis {
    pub(crate) fn determinant(self) -> i64 {
        let [[a, c], [b, d]] = self.0;
        a * d - b * c
    }
    fn matrix(self) -> DMat2 {
        DMat2::from_cols(
            DVec2::from_array(self.0[0].map(|x| x as f64)),
            DVec2::from_array(self.0[1].map(|x| x as f64)),
        )
    }
    fn multiply(self, right: Self) -> Result<Self, &'static str> {
        let mut columns = [[0; 2]; 2];
        for (j, col) in columns.iter_mut().enumerate() {
            for (i, out) in col.iter_mut().enumerate() {
                let v = self.0[0][i] as i128 * right.0[j][0] as i128
                    + self.0[1][i] as i128 * right.0[j][1] as i128;
                if v.abs() > MAX_COEFFICIENT as i128 {
                    return Err("Interface integer transform is too large.");
                }
                *out = v as i64;
            }
        }
        Ok(Self(columns))
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct SurfaceFrame {
    pub x: DVec3,
    pub y: DVec3,
    pub normal: DVec3,
    pub lattice: DMat2,
}

impl SurfaceFrame {
    pub(crate) fn new(u: DVec3, v: DVec3) -> Result<Self, &'static str> {
        let normal = u
            .cross(v)
            .try_normalize()
            .ok_or("Invalid surface normal.")?;
        let x = u.try_normalize().ok_or("Invalid surface vector.")?;
        let y = normal.cross(x);
        let lattice = DMat2::from_cols(DVec2::new(u.length(), 0.0), DVec2::new(v.dot(x), v.dot(y)));
        validate(lattice)?;
        Ok(Self {
            x,
            y,
            normal,
            lattice,
        })
    }
}

fn validate(basis: DMat2) -> Result<f64, &'static str> {
    let a = basis.determinant();
    let lengths = basis.x_axis.length() * basis.y_axis.length();
    if !basis.is_finite()
        || !a.is_finite()
        || !lengths.is_finite()
        || a <= 1e-10 * lengths
        || basis.x_axis.length() < 1e-8
        || basis.y_axis.length() < 1e-8
        || basis.x_axis.length() > 1e9
        || basis.y_axis.length() > 1e9
    {
        return Err("Interface requires a finite, right-handed, nondegenerate surface lattice.");
    }
    Ok(a)
}

#[derive(Clone, Copy, Debug)]
struct Cell {
    transform: IntegerBasis,
    basis: DMat2,
    area: f64,
}

/// Two-dimensional integer Gauss reduction with a proper (unimodular)
/// change of basis; the physical lattice and source translation cosets remain.
fn reduce(original: DMat2, mut transform: IntegerBasis) -> Result<Cell, &'static str> {
    for _ in 0..128 {
        let basis = original * transform.matrix();
        let a = basis.x_axis;
        let b = basis.y_axis;
        let aa = a.length_squared();
        if b.length_squared() < aa * (1. - 1e-13) {
            transform = transform.multiply(IntegerBasis([[0, 1], [-1, 0]]))?;
            continue;
        }
        let ab = a.dot(b);
        if ab.abs() <= aa * (0.5 + 1e-13) {
            return Ok(Cell {
                transform,
                basis,
                area: validate(basis)?,
            });
        }
        let q = (ab / aa).round();
        if !q.is_finite() || q.abs() > MAX_COEFFICIENT as f64 {
            return Err("Interface reduction exceeds its integer budget.");
        }
        transform = transform.multiply(IntegerBasis([[1, 0], [-q as i64, 1]]))?;
    }
    Err("Interface basis reduction did not converge within budget.")
}

fn sublattices(original: DMat2, max_det: u32) -> Result<Vec<Cell>, &'static str> {
    validate(original)?;
    let mut cells = Vec::new();
    for a in 1..=max_det {
        for c in 1..=max_det / a {
            for b in 0..a {
                let hnf = IntegerBasis([[a as i64, 0], [b as i64, c as i64]]);
                let cell = reduce(original, hnf)?;
                debug_assert_eq!(cell.transform.determinant(), (a * c) as i64);
                cells.push(cell);
            }
        }
    }
    Ok(cells)
}

// All 20 orientation-preserving unimodular matrices with coefficients in
// {-1,0,1}. Since the substrate basis is fixed, these enumerate relative
// proper correspondences (axis swaps/rotations and neighboring shears).
fn correspondences() -> Vec<IntegerBasis> {
    let mut result = Vec::new();
    for a in -1..=1 {
        for b in -1..=1 {
            for c in -1..=1 {
                for d in -1..=1 {
                    let t = IntegerBasis([[a, c], [b, d]]);
                    if t.determinant() == 1 {
                        result.push(t);
                    }
                }
            }
        }
    }
    result
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Deformation {
    /// Maps film Cartesian surface coordinates into substrate coordinates.
    pub matrix: DMat2,
    /// Proper polar rotation, radians, relative to the two surface frames.
    pub rotation: f64,
    /// Sorted engineering principal strain (singular stretches minus one).
    pub strain: [f64; 2],
}

fn deformation(substrate: DMat2, film: DMat2) -> Result<Deformation, &'static str> {
    validate(substrate)?;
    validate(film)?;
    deformation_inverse(substrate, film.inverse())
}

fn deformation_inverse(substrate: DMat2, film_inverse: DMat2) -> Result<Deformation, &'static str> {
    let matrix = substrate * film_inverse;
    let strain = principal_strain(matrix)?;
    Ok(Deformation {
        matrix,
        rotation: polar_angle(matrix),
        strain,
    })
}

fn polar_angle(matrix: DMat2) -> f64 {
    (matrix.x_axis.y - matrix.y_axis.x).atan2(matrix.x_axis.x + matrix.y_axis.y)
}

fn principal_strain(matrix: DMat2) -> Result<[f64; 2], &'static str> {
    let [[a, c], [b, d]] = [matrix.x_axis.to_array(), matrix.y_axis.to_array()];
    let det = matrix.determinant();
    // Lattice validation already bounds the metric; make the squared norm
    // range explicit so sqrt of the sum of squares is safe. This avoids two
    // general-purpose libm hypot calls per candidate on the pinned Rust/WASM
    // toolchain without using fast-math or changing the principal strains.
    if !matrix.is_finite()
        || det <= 0.
        || matrix
            .x_axis
            .abs()
            .max_element()
            .max(matrix.y_axis.abs().max_element())
            > 1e100
    {
        return Err("Interface deformation is singular, reflected or outside its numeric range.");
    }
    let norm = |x: f64, y: f64| (x * x + y * y).sqrt();
    let p = norm(a + d, c - b);
    let q = norm(a - d, c + b);
    let hi = (p + q) * 0.5;
    let lo = det / hi;
    if !hi.is_finite() || !lo.is_finite() || lo <= 0. {
        return Err("Interface deformation is singular or reflected.");
    }
    Ok([lo - 1., hi - 1.])
}

fn strain_score(strain: [f64; 2]) -> f64 {
    strain[0].abs().max(strain[1].abs())
}
fn strain_bucket(score: f64) -> u64 {
    (score * 1e10).round() as u64
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Match {
    pub substrate_transform: IntegerBasis,
    pub film_transform: IntegerBasis,
    pub substrate_area: f64,
    pub film_area: f64,
    pub deformation: Deformation,
}

impl Match {
    fn score(self) -> f64 {
        strain_score(self.deformation.strain)
    }
    // Differences below 1e-10 in strain are not a meaningful ranking signal;
    // break such ties by the smaller coherent area, then smaller rotation.
    fn compare(self, other: Self) -> std::cmp::Ordering {
        strain_bucket(self.score())
            .cmp(&strain_bucket(other.score()))
            .then_with(|| self.substrate_area.total_cmp(&other.substrate_area))
            .then_with(|| self.film_area.total_cmp(&other.film_area))
            .then_with(|| {
                self.deformation
                    .rotation
                    .abs()
                    .total_cmp(&other.deformation.rotation.abs())
            })
            .then_with(|| self.substrate_transform.0.cmp(&other.substrate_transform.0))
            .then_with(|| self.film_transform.0.cmp(&other.film_transform.0))
    }
}

#[derive(Debug)]
pub(crate) struct Matches {
    pub candidates: Vec<Match>,
    pub evaluated: usize,
}

pub(crate) fn find(
    substrate: DMat2,
    film: DMat2,
    max_determinant: u32,
    max_strain: f64,
) -> Result<Matches, &'static str> {
    find_bounded(substrate, film, max_determinant, max_strain, [0; 2])
}

pub(crate) fn find_bounded(
    substrate: DMat2,
    film: DMat2,
    max_determinant: u32,
    max_strain: f64,
    source_sites: [usize; 2],
) -> Result<Matches, &'static str> {
    if !(1..=MAX_DETERMINANT).contains(&max_determinant)
        || !max_strain.is_finite()
        || !(0.0..=0.25).contains(&max_strain)
    {
        return Err("Interface search determinant or strain is outside its budget.");
    }
    if source_sites[0]
        .checked_add(source_sites[1])
        .is_none_or(|n| n > 100_000)
    {
        return Err("Interface inputs already exceed the 100,000-site limit.");
    }
    let substrate_cells = sublattices(substrate, max_determinant)?;
    let film_cells = sublattices(film, max_determinant)?;
    let relative = correspondences();
    // One fixed strict budget; no silent early-exit partial search.
    let limit = substrate_cells
        .len()
        .checked_mul(film_cells.len())
        .and_then(|x| x.checked_mul(relative.len()))
        .filter(|&x| x <= MAX_EVALUATIONS)
        .ok_or("Interface search exceeds its evaluation budget.")?;
    let mut variants = Vec::with_capacity(film_cells.len() * relative.len());
    for cell in &film_cells {
        for &t in &relative {
            let transform = cell.transform.multiply(t)?;
            let basis = film * transform.matrix();
            validate(basis)?;
            variants.push((transform, basis.inverse(), cell.area));
        }
    }
    let mut candidates: Vec<Match> = Vec::with_capacity(MAX_CANDIDATES);
    let mut evaluated = 0;
    let epsilon = max_strain + 1e-12;
    let lower = (1. - epsilon).powi(2);
    let upper = (1. + epsilon).powi(2);
    for s in &substrate_cells {
        for &(film_transform, film_inverse, film_area) in &variants {
            let sites = source_sites[0] * s.transform.determinant() as usize
                + source_sites[1] * film_transform.determinant() as usize;
            if sites > 100_000 {
                continue;
            }
            let ratio = s.area / film_area;
            if ratio < lower || ratio > upper {
                continue;
            }
            evaluated += 1;
            debug_assert!(evaluated <= limit);
            let matrix = s.basis * film_inverse;
            let strain = principal_strain(matrix)?;
            let score = strain_score(strain);
            if score > epsilon {
                continue;
            }
            // Rotation is only a later ranking tie-breaker. Do not calculate
            // atan2 for candidates that cannot enter the retained top list.
            if candidates.len() == MAX_CANDIDATES {
                let worst = candidates[MAX_CANDIDATES - 1];
                let prefix = strain_bucket(score)
                    .cmp(&strain_bucket(worst.score()))
                    .then_with(|| s.area.total_cmp(&worst.substrate_area))
                    .then_with(|| film_area.total_cmp(&worst.film_area));
                if prefix.is_gt() {
                    continue;
                }
            }
            let candidate = Match {
                substrate_transform: s.transform,
                film_transform,
                substrate_area: s.area,
                film_area,
                deformation: Deformation {
                    matrix,
                    rotation: polar_angle(matrix),
                    strain,
                },
            };
            let i = candidates.partition_point(|m| m.compare(candidate).is_le());
            if i < MAX_CANDIDATES {
                if candidates.len() == MAX_CANDIDATES {
                    candidates.pop();
                }
                candidates.insert(i, candidate);
            }
        }
    }
    Ok(Matches {
        candidates,
        evaluated,
    })
}

/// Only explicitly nonperiodic-normal slabs may be combined. This geometry
/// stage neither relaxes atoms nor infers whether a chosen contact is stable.
#[derive(Clone, Copy)]
pub(crate) struct InterfaceInput<'a> {
    pub basis: [DVec3; 3],
    pub pbc: [bool; 3],
    pub positions: &'a [DVec3],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Side {
    Substrate,
    Film,
}

#[derive(Debug)]
pub(crate) struct InterfaceSite {
    pub side: Side,
    pub source_row: usize,
    /// Integer translations in the respective input slab's in-plane lattice.
    pub source_translation: [i64; 2],
    pub position: DVec3,
}

#[derive(Debug)]
pub(crate) struct InterfaceGeometry {
    pub basis: [DVec3; 3],
    pub pbc: [bool; 3],
    pub sites: Vec<InterfaceSite>,
}

fn cosets(t: IntegerBasis) -> Result<Vec<[i64; 2]>, &'static str> {
    if t.0
        .iter()
        .flatten()
        .any(|&v| v.unsigned_abs() > MAX_COEFFICIENT as u64)
    {
        return Err("Interface supercell coefficient exceeds the budget.");
    }
    let det = t.determinant();
    if !(1..=MAX_DETERMINANT as i64).contains(&det) {
        return Err("Interface supercell determinant is invalid.");
    }
    let [[a, c], [b, d]] = t.0;
    // Z²/TZ²: adj(T)*v mod det is a complete coset invariant.
    // det <=16; enumerate at most 256 pairs with no floating comparisons.
    let mut out = Vec::with_capacity(det as usize);
    let mut residues = std::collections::HashSet::new();
    for y in 0..det {
        for x in 0..det {
            if residues.insert([
                (d * x - b * y).rem_euclid(det),
                (-c * x + a * y).rem_euclid(det),
            ]) {
                out.push([x, y]);
            }
        }
    }
    if out.len() != det as usize {
        return Err("Interface supercell cosets are incomplete.");
    }
    Ok(out)
}

pub(crate) fn slab_extents(
    input: InterfaceInput<'_>,
    frame: SurfaceFrame,
) -> Result<(f64, f64), &'static str> {
    if input.pbc != [true, true, false] || input.positions.is_empty() {
        return Err("Interface requires nonempty slabs with PBC T T F.");
    }
    let height = input.basis[2].dot(frame.normal);
    if !height.is_finite() || height <= 0.0 {
        return Err("Interface input slab has invalid normal cell height.");
    }
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for &p in input.positions {
        if !p.is_finite() || p.abs().max_element() > 1e12 {
            return Err("Interface input has invalid Cartesian coordinates.");
        }
        let z = p.dot(frame.normal);
        if z < -1e-8 * height || z > height * (1. + 1e-8) {
            return Err("Interface slab sites lie outside the declared normal cell.");
        }
        lo = lo.min(z);
        hi = hi.max(z);
    }
    Ok((lo, hi))
}

fn append_sites(
    sites: &mut Vec<InterfaceSite>,
    input: InterfaceInput<'_>,
    frame: SurfaceFrame,
    t: IntegerBasis,
    cosets: &[[i64; 2]],
    common: DMat2,
    side: Side,
    shift: f64,
) -> Result<(), &'static str> {
    let plane_inverse = frame.lattice.inverse();
    let super_inverse = t.matrix().inverse();
    for (source_row, &p) in input.positions.iter().enumerate() {
        let f = plane_inverse * DVec2::new(p.dot(frame.x), p.dot(frame.y));
        let z = p.dot(frame.normal) + shift;
        for &r in cosets {
            let q = super_inverse * (f + DVec2::from_array(r.map(|v| v as f64)));
            if !q.is_finite() || q.abs().max_element() > 1e9 {
                return Err("Interface site cannot be represented in its supercell.");
            }
            let wrap = q.floor();
            let w = [wrap.x as i64, wrap.y as i64];
            // Both integer factors are bounded before multiplication.
            // Keep the exact source translation, not a floating cast.
            let translation =
                std::array::from_fn(|axis| r[axis] - t.0[0][axis] * w[0] - t.0[1][axis] * w[1]);
            let fraction = (q - wrap)
                .to_array()
                .map(|x| if x == 1.0 { 0.0 } else { x });
            // If floating-point rounding made a boundary ambiguous, never
            // silently invent a source-image translation.
            if fraction != (q - wrap).to_array()
                || fraction.iter().any(|&x| !(0.0..1.0).contains(&x))
            {
                return Err("Interface in-plane boundary cannot be wrapped accurately.");
            }
            let xy = common * DVec2::from_array(fraction);
            let position = DVec3::new(xy.x, xy.y, z);
            if !position.is_finite() || position.abs().max_element() > 1e12 {
                return Err("Interface output coordinate exceeds its range.");
            }
            sites.push(InterfaceSite {
                side,
                source_row,
                source_translation: translation,
                position,
            });
        }
    }
    Ok(())
}

/// Build an explicit, bounded interface in the substrate's surface frame.
/// Only the film is strained; normal separations in each source are unchanged.
/// gap is the nuclear-plane-to-nuclear-plane distance, not added cell padding.
/// Both original slabs remain immutable. No normal PBC is invented.
pub(crate) fn assemble(
    substrate: InterfaceInput<'_>,
    film: InterfaceInput<'_>,
    chosen: Match,
    gap: f64,
    exterior_padding: f64,
) -> Result<InterfaceGeometry, &'static str> {
    if !gap.is_finite()
        || !(0.1..=1000.).contains(&gap)
        || !exterior_padding.is_finite()
        || !(0.0..=10000.).contains(&exterior_padding)
    {
        return Err("Interface nuclear gap or exterior padding is outside its range.");
    }
    let sf = SurfaceFrame::new(substrate.basis[0], substrate.basis[1])?;
    let ff = SurfaceFrame::new(film.basis[0], film.basis[1])?;
    let sc = cosets(chosen.substrate_transform)?;
    let fc = cosets(chosen.film_transform)?;
    let total = substrate
        .positions
        .len()
        .checked_mul(sc.len())
        .and_then(|n| {
            film.positions
                .len()
                .checked_mul(fc.len())
                .and_then(|m| n.checked_add(m))
        })
        .filter(|&n| n > 0 && n <= 100_000)
        .ok_or("Interface exceeds the 100,000-site limit.")?;
    let common = sf.lattice * chosen.substrate_transform.matrix();
    let source_film = ff.lattice * chosen.film_transform.matrix();
    let actual = deformation(common, source_film)?;
    let same = |a: f64, b: f64| {
        a.is_finite() && b.is_finite() && (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1.)
    };
    if !same(common.determinant(), chosen.substrate_area)
        || !same(source_film.determinant(), chosen.film_area)
        || actual
            .matrix
            .to_cols_array()
            .into_iter()
            .zip(chosen.deformation.matrix.to_cols_array())
            .any(|(a, b)| !same(a, b))
        || actual
            .strain
            .into_iter()
            .zip(chosen.deformation.strain)
            .any(|(a, b)| !same(a, b))
        || !same(actual.rotation, chosen.deformation.rotation)
    {
        return Err("Interface candidate no longer matches its source lattices.");
    }
    let (slo, shi) = slab_extents(substrate, sf)?;
    let (flo, fhi) = slab_extents(film, ff)?;
    let sspan = shi - slo;
    let fspan = fhi - flo;
    let height = sspan + fspan + gap + exterior_padding;
    let bottom = exterior_padding * 0.5;
    let mut sites = Vec::with_capacity(total);
    append_sites(
        &mut sites,
        substrate,
        sf,
        chosen.substrate_transform,
        &sc,
        common,
        Side::Substrate,
        bottom - slo,
    )?;
    append_sites(
        &mut sites,
        film,
        ff,
        chosen.film_transform,
        &fc,
        common,
        Side::Film,
        bottom + sspan + gap - flo,
    )?;
    Ok(InterfaceGeometry {
        basis: [
            common.x_axis.extend(0.),
            common.y_axis.extend(0.),
            DVec3::Z * height,
        ],
        pbc: [true, true, false],
        sites,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} != {b}");
    }
    fn skew() -> DMat2 {
        DMat2::from_cols(DVec2::X, DVec2::new(1. / 3., 1.))
    }
    fn same(a: DMat2, b: DMat2) {
        for (a, b) in a.to_cols_array().into_iter().zip(b.to_cols_array()) {
            near(a, b)
        }
    }

    #[test]
    fn bounded_norm_matches_independent_hypot_reference() {
        for i in 1..=512 {
            let x = i as f64 / 127.;
            let a = (x * 1.7).sin() * 20.;
            let b = (x * 0.9).cos() * 3.;
            let m = DMat2::from_angle(x)
                * DMat2::from_cols(DVec2::new(0.1 + x, 0.), DVec2::new(a, 0.2 + b.abs()));
            let [[a, c], [b, d]] = [m.x_axis.to_array(), m.y_axis.to_array()];
            let hi = ((a + d).hypot(c - b) + (a - d).hypot(c + b)) * 0.5;
            let expected = [m.determinant() / hi - 1., hi - 1.];
            let actual = principal_strain(m).unwrap();
            for (a, b) in actual.into_iter().zip(expected) {
                assert!((a - b).abs() <= 1e-12 * a.abs().max(b.abs()).max(1.));
            }
        }
    }

    #[test]
    fn equal_area_is_not_zero_strain_and_polar_rotation_is_proper() {
        let f = skew();
        let d = deformation(DMat2::IDENTITY, f).unwrap();
        near(f.determinant(), 1.);
        near(d.strain[0], -0.1528729116169635);
        near(d.strain[1], 0.1804604217164070);
        near(d.matrix.determinant(), 1.);
        same(d.matrix * f, DMat2::IDENTITY);
        let pure = DMat2::from_angle(0.37);
        let x = deformation(pure, DMat2::IDENTITY).unwrap();
        near(x.rotation, 0.37);
        near(x.strain[0], 0.);
        near(x.strain[1], 0.);
        let stretch = deformation(
            DMat2::from_diagonal(DVec2::new(2.2, 2.7)),
            DMat2::from_diagonal(DVec2::new(2., 3.)),
        )
        .unwrap();
        near(stretch.strain[0], -0.1);
        near(stretch.strain[1], 0.1);
        assert!(deformation(DMat2::IDENTITY, DMat2::from_diagonal(DVec2::new(1., -1.))).is_err());
    }

    #[test]
    fn exact_skew_match_requires_determinant_three_and_is_rebase_invariant() {
        let s = DMat2::IDENTITY;
        let f = skew();
        assert!(find(s, f, 2, 0.).unwrap().candidates.is_empty());
        let m = find(s, f, 3, 0.).unwrap().candidates[0];
        near(m.substrate_area, 3.);
        near(m.film_area, 3.);
        near(m.score(), 0.);
        assert_eq!(m.substrate_transform.determinant(), 3);
        assert_eq!(m.film_transform.determinant(), 3);
        same(
            m.deformation.matrix * f * m.film_transform.matrix(),
            s * m.substrate_transform.matrix(),
        );
        let u = IntegerBasis([[1, 1], [0, 1]]);
        let rebased = f * u.matrix();
        let n = find(s, rebased, 3, 0.).unwrap().candidates[0];
        near(n.substrate_area, m.substrate_area);
        near(n.film_area, m.film_area);
        near(n.score(), 0.);
        same(
            n.deformation.matrix * rebased * n.film_transform.matrix(),
            s * n.substrate_transform.matrix(),
        );
        let physical = u.multiply(n.film_transform).unwrap();
        same(f * physical.matrix(), rebased * n.film_transform.matrix());
        // Independent exact integer fixture: [[1,-1],[0,3]] in row form.
        same(
            f * IntegerBasis([[1, 0], [-1, 3]]).matrix(),
            DMat2::from_diagonal(DVec2::new(1., 3.)),
        );
        same(
            rebased * IntegerBasis([[1, -1], [-1, 4]]).matrix(),
            DMat2::from_diagonal(DVec2::new(1., 3.)),
        );
    }

    #[test]
    fn bounded_hnf_enumeration_and_exact_integer_mapping() {
        let f = skew();
        let cells = sublattices(f, 16).unwrap();
        assert_eq!(cells.len(), 220);
        assert_eq!(correspondences().len(), 20);
        for c in cells {
            assert!((1..=16).contains(&c.transform.determinant()));
            near(c.area, c.transform.determinant() as f64);
            same(c.basis, f * c.transform.matrix());
            assert!(c.basis.x_axis.length_squared() <= c.basis.y_axis.length_squared() + 1e-10);
            assert!(
                c.basis.x_axis.dot(c.basis.y_axis).abs()
                    <= c.basis.x_axis.length_squared() * 0.5 + 1e-10
            );
        }
        let result = find(DMat2::IDENTITY, DMat2::IDENTITY, 16, 0.).unwrap();
        assert!(result.evaluated <= 968000);
        assert_eq!(result.candidates.len(), 16);
        let first = result.candidates[0];
        near(first.substrate_area, 1.);
        near(first.film_area, 1.);
        near(first.deformation.rotation, 0.);
        near(first.score(), 0.);
        assert!(result
            .candidates
            .windows(2)
            .all(|w| w[0].compare(w[1]).is_le()));
        assert!(find(DMat2::IDENTITY, DMat2::IDENTITY, 17, 0.).is_err());
        let limited =
            find_bounded(DMat2::IDENTITY, DMat2::IDENTITY, 16, 0., [40_000, 40_000]).unwrap();
        assert!(!limited.candidates.is_empty());
        assert!(limited.candidates.iter().all(
            |m| m.substrate_transform.determinant() == 1 && m.film_transform.determinant() == 1
        ));
        assert!(find_bounded(DMat2::IDENTITY, DMat2::IDENTITY, 1, 0., [50_001, 50_000]).is_err());
        assert!(find(DMat2::IDENTITY, DMat2::IDENTITY, 1, f64::NAN).is_err());
        assert!(find(DMat2::ZERO, DMat2::IDENTITY, 1, 0.).is_err());
        assert!(find(
            DMat2::IDENTITY,
            DMat2::from_diagonal(DVec2::splat(2.)),
            1,
            0.1
        )
        .unwrap()
        .candidates
        .is_empty());
    }

    #[test]
    fn surface_frames_preserve_tilted_metric_and_handedness() {
        let u = DVec3::new(2., 4., 0.);
        let v = DVec3::new(0., 0., 6.);
        let f = SurfaceFrame::new(u, v).unwrap();
        near(f.lattice.determinant(), u.cross(v).length());
        near(f.lattice.x_axis.dot(f.lattice.y_axis), u.dot(v));
        near((f.x.cross(f.y) - f.normal).length(), 0.);
        let signed = SurfaceFrame::new(v, u).unwrap();
        near((signed.normal + f.normal).length(), 0.);
        assert!(SurfaceFrame::new(u, 2. * u).is_err());
    }
}

#[cfg(test)]
mod assembly_tests {
    use super::*;
    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} != {b}");
    }
    fn input<'a>(u: DVec3, v: DVec3, positions: &'a [DVec3]) -> InterfaceInput<'a> {
        InterfaceInput {
            basis: [u, v, DVec3::new(0.4, 0.3, 8.)],
            pbc: [true, true, false],
            positions,
        }
    }
    fn explicit(
        s: InterfaceInput<'_>,
        f: InterfaceInput<'_>,
        st: IntegerBasis,
        ft: IntegerBasis,
    ) -> Match {
        let s = SurfaceFrame::new(s.basis[0], s.basis[1]).unwrap().lattice * st.matrix();
        let f = SurfaceFrame::new(f.basis[0], f.basis[1]).unwrap().lattice * ft.matrix();
        Match {
            substrate_transform: st,
            film_transform: ft,
            substrate_area: s.determinant(),
            film_area: f.determinant(),
            deformation: deformation(s, f).unwrap(),
        }
    }
    #[test]
    fn actual_asymmetric_sites_keep_cosets_gap_and_source_provenance() {
        let sp = [DVec3::new(0.125, 0.375, 1.), DVec3::new(0.5, 0.25, 2.)];
        let fp = [DVec3::new(0.21, 0.375, 2.), DVec3::new(0.7, 0.125, 4.)];
        let s = input(DVec3::X, DVec3::Y, &sp);
        let f = input(DVec3::X, DVec3::new(1. / 3., 1., 0.), &fp);
        let st = IntegerBasis([[1, 0], [0, 3]]);
        let ft = IntegerBasis([[1, 0], [-1, 3]]);
        let m = explicit(s, f, st, ft);
        let g = assemble(s, f, m, 2.5, 10.).unwrap();
        assert_eq!(g.pbc, [true, true, false]);
        assert_eq!(g.sites.len(), 12);
        near(g.basis[0].cross(g.basis[1]).length(), 3.);
        near(g.basis[2].z, 15.5);
        let substrate = g
            .sites
            .iter()
            .filter(|p| p.side == Side::Substrate)
            .collect::<Vec<_>>();
        let film = g
            .sites
            .iter()
            .filter(|p| p.side == Side::Film)
            .collect::<Vec<_>>();
        near(
            substrate
                .iter()
                .map(|x| x.position.z)
                .fold(f64::NEG_INFINITY, f64::max),
            6.,
        );
        near(
            film.iter()
                .map(|x| x.position.z)
                .fold(f64::INFINITY, f64::min),
            8.5,
        );
        near(
            film.iter()
                .map(|x| x.position.z)
                .fold(f64::NEG_INFINITY, f64::max),
            10.5,
        );
        for (rows, source) in [(&substrate, s), (&film, f)] {
            let mut ids = std::collections::HashSet::new();
            for row in rows {
                assert!(ids.insert((row.source_row, row.source_translation)));
                let [a, b] = row.source_translation;
                let original = source.positions[row.source_row]
                    + source.basis[0] * a as f64
                    + source.basis[1] * b as f64;
                // Exact match, equal orientation. Only rigid normal placement.
                near(original.x, row.position.x);
                near(original.y, row.position.y);
                assert!((0.0..1.0).contains(&row.position.x));
                assert!((0.0..3.0).contains(&row.position.y));
            }
            assert_eq!(ids.len(), 6);
        }
        // Same physical film, integer rebase by U, with its original motif
        // Cartesian positions. A non-symmetric labelled motif must not move.
        let rebased = input(f.basis[0] + f.basis[1], f.basis[1], &fp);
        let rebased_m = explicit(s, rebased, st, IntegerBasis([[1, -1], [-1, 4]]));
        let r = assemble(s, rebased, rebased_m, 2.5, 10.).unwrap();
        for row in &g.sites {
            assert!(r.sites.iter().any(|p| p.side == row.side
                && p.source_row == row.source_row
                && (p.position - row.position).length() < 1e-9));
        }
        assert_eq!(sp[0], DVec3::new(0.125, 0.375, 1.));
        assert_eq!(fp[0], DVec3::new(0.21, 0.375, 2.));
    }

    #[test]
    fn strain_only_film_and_reject_wrong_scope_or_periodicity() {
        let sp = [DVec3::new(0.3, 0.2, 1.)];
        let fp = [DVec3::new(0.55, 0.45, 2.)];
        let s = input(DVec3::X, DVec3::Y, &sp);
        let f = input(DVec3::X * 1.1, DVec3::Y * 0.9, &fp);
        let t = IntegerBasis([[1, 0], [0, 1]]);
        let mut m = explicit(s, f, t, t);
        let result = assemble(s, f, m, 2., 4.).unwrap();
        near(result.sites[0].position.x, 0.3);
        near(result.sites[0].position.y, 0.2);
        near(result.sites[1].position.x, 0.5);
        near(result.sites[1].position.y, 0.5);
        near(result.sites[1].position.z - result.sites[0].position.z, 2.0);
        assert!(assemble(
            s,
            InterfaceInput {
                pbc: [true; 3],
                ..f
            },
            m,
            2.,
            4.
        )
        .is_err());
        assert!(assemble(s, f, m, 0., 4.).is_err());
        m.film_area += 1.;
        assert!(assemble(s, f, m, 2., 4.).is_err());
    }
}
