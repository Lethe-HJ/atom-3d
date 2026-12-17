//! Conservative visual orders for inferred, nonperiodic molecular graphs.
//! The narrow distance windows are heuristic (Å), not a valence solver.
//! NIST CCCBDB reference geometries: formaldehyde (CAS 50-00-0), ethene
//! (CAS 74-85-1). A ring-containing or explicitly charged component is left
//! entirely single rather than choosing a resonance form. Explicit orders
//! from structured formats must never be passed through this function.

use crate::bonds::BondAtom;
use glam::DVec3;
use std::collections::HashSet;

/// Order 1 or 2 in exactly the input edge order. Malformed topology causes
/// conservative all-single output. Missing charges are not inferred.
pub fn infer_clear_double_bonds(
    atoms: &[BondAtom],
    pairs: &[[u32; 2]],
    formal_charges: Option<&[i8]>,
) -> Vec<u8> {
    let mut out = vec![1; pairs.len()];
    if formal_charges.is_some_and(|c| c.len() != atoms.len()) {
        return out;
    }
    let mut graph = vec![Vec::new(); atoms.len()];
    let mut seen = HashSet::with_capacity(pairs.len());
    for &[a, b] in pairs {
        let (a, b) = (a as usize, b as usize);
        if a >= atoms.len() || b >= atoms.len() || a == b || !seen.insert((a.min(b), a.max(b))) {
            return out;
        }
        graph[a].push(b);
        graph[b].push(a);
    }
    let mut usable = vec![true; atoms.len()];
    let mut visited = vec![false; atoms.len()];
    let mut component = Vec::new();
    for start in 0..atoms.len() {
        if visited[start] || graph[start].is_empty() {
            continue;
        }
        visited[start] = true;
        component.push(start);
        let mut degree_sum = 0usize;
        let mut bad = false;
        let mut i = 0;
        while i < component.len() {
            let atom = component[i];
            i += 1;
            degree_sum += graph[atom].len();
            bad |= !atoms[atom].point.is_finite() || formal_charges.is_some_and(|c| c[atom] != 0);
            for &neighbor in &graph[atom] {
                if !visited[neighbor] {
                    visited[neighbor] = true;
                    component.push(neighbor);
                }
            }
        }
        if bad || degree_sum / 2 >= component.len() {
            for &atom in &component {
                usable[atom] = false;
            }
        }
        component.clear();
    }
    let planar = |at: usize| {
        if graph[at].len() != 3 {
            return None;
        }
        let dirs: Option<Vec<_>> = graph[at]
            .iter()
            .map(|&n| (atoms[n].point - atoms[at].point).try_normalize())
            .collect();
        let [a, b, c]: [DVec3; 3] = dirs?.try_into().ok()?;
        if [a.dot(b), a.dot(c), b.dot(c)]
            .iter()
            .any(|d| !(-0.82..=-0.10).contains(d))
            || a.dot(b.cross(c)).abs() > 0.13
        {
            return None;
        }
        a.cross(b).try_normalize()
    };
    let mut candidates = Vec::new();
    let mut competing = vec![0usize; atoms.len()];
    for (index, &[a, b]) in pairs.iter().enumerate() {
        let (a, b) = (a as usize, b as usize);
        if !usable[a] || !usable[b] {
            continue;
        }
        let distance = atoms[a].point.distance(atoms[b].point);
        let symbol = |i: usize| atoms[i].element.symbol();
        let has_h = |i: usize| graph[i].iter().any(|&n| symbol(n) == "H");
        let candidate = match (symbol(a), symbol(b)) {
            ("C", "O") => {
                (1.16..=1.28).contains(&distance) && graph[b].len() == 1 && planar(a).is_some()
            }
            ("O", "C") => {
                (1.16..=1.28).contains(&distance) && graph[a].len() == 1 && planar(b).is_some()
            }
            ("C", "C") => {
                (1.28..=1.38).contains(&distance)
                    && has_h(a)
                    && has_h(b)
                    && planar(a)
                        .zip(planar(b))
                        .is_some_and(|(u, v)| u.dot(v).abs() >= 0.94)
            }
            _ => false,
        };
        if candidate {
            competing[a] += 1;
            competing[b] += 1;
            candidates.push((index, a, b));
        }
    }
    for (index, a, b) in candidates {
        if competing[a] == 1 && competing[b] == 1 {
            out[index] = 2;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::structure::Element;

    fn atom(s: &str, x: f64, y: f64) -> BondAtom {
        BondAtom {
            point: DVec3::new(x, y, 0.),
            element: Element::parse(s).unwrap(),
        }
    }

    #[test]
    fn ethene_needs_planar_explicit_neighborhoods() {
        let mut a = [
            atom("C", 0., 0.),
            atom("C", 1.34, 0.),
            atom("H", -0.55, 0.94),
            atom("H", -0.55, -0.94),
            atom("H", 1.89, 0.94),
            atom("H", 1.89, -0.94),
        ];
        let p = [[0, 1], [0, 2], [0, 3], [1, 4], [1, 5]];
        assert_eq!(infer_clear_double_bonds(&a, &p, None), [2, 1, 1, 1, 1]);
        assert_eq!(infer_clear_double_bonds(&a, &p[..4], None), [1; 4]);
        a[5].point.z = 0.5;
        assert_eq!(infer_clear_double_bonds(&a, &p, None), [1; 5]);
    }

    #[test]
    fn carbonyl_but_not_alcohol_or_charge_or_competing_oxygen() {
        let mut a = [
            atom("C", 0., 0.),
            atom("O", 1.205, 0.),
            atom("H", -0.60, 0.94),
            atom("H", -0.60, -0.94),
            atom("H", 2.15, 0.),
        ];
        let p = [[1, 0], [0, 2], [0, 3], [1, 4]];
        assert_eq!(infer_clear_double_bonds(&a, &p[..3], None), [2, 1, 1]);
        assert_eq!(
            infer_clear_double_bonds(&a, &p[..3], Some(&[0, -1, 0, 0, 0])),
            [1; 3]
        );
        a[1].point.x = 1.43;
        assert_eq!(infer_clear_double_bonds(&a, &p, None), [1; 4]);
        a[1].point.x = 1.205;
        a[2] = atom("O", -0.6025, 1.044);
        assert_eq!(infer_clear_double_bonds(&a, &p[..3], None), [1; 3]);
    }

    #[test]
    fn benzene_and_even_shortened_cycles_stay_single() {
        for radius in [1.39, 1.34] {
            let mut a = Vec::new();
            let mut p = Vec::new();
            for i in 0..6 {
                let t = std::f64::consts::PI * f64::from(i) / 3.;
                a.push(atom("C", radius * t.cos(), radius * t.sin()));
                a.push(atom(
                    "H",
                    (radius + 1.08) * t.cos(),
                    (radius + 1.08) * t.sin(),
                ));
                p.push([2 * i, 2 * i + 1]);
                p.push([2 * i, 2 * ((i + 1) % 6)]);
            }
            assert_eq!(infer_clear_double_bonds(&a, &p, None), [1; 12]);
        }
    }
}
