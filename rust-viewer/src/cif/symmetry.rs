//! Bounded, exact closure for common CIF affine symmetry expressions.
use glam::DVec3;
use std::collections::HashSet;

// Supports common crystallographic fractions and any denominator dividing
// lcm(1..=16). Unrepresentable settings are rejected rather than rounded.
const SCALE: i32 = 720_720;
pub(super) const MAX_OPERATIONS: usize = 192;
type Matrix = [[i32; 3]; 3];
const ID: Matrix = [[1, 0, 0], [0, 1, 0], [0, 0, 1]];

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Operation {
    pub matrix: Matrix,
    shift: [i32; 3],
}
impl Operation {
    pub(super) const IDENTITY: Self = Self {
        matrix: ID,
        shift: [0; 3],
    };

    pub fn translation(self) -> DVec3 {
        DVec3::from_array(self.shift.map(|a| f64::from(a) / f64::from(SCALE)))
    }

    pub(super) fn apply(self, p: DVec3) -> DVec3 {
        DVec3::from_array(
            self.matrix
                .map(|r| DVec3::from_array(r.map(f64::from)).dot(p)),
        ) + self.translation()
    }

    fn compose(self, rhs: Self) -> Self {
        let matrix = std::array::from_fn(|i| {
            std::array::from_fn(|j| (0..3).map(|k| self.matrix[i][k] * rhs.matrix[k][j]).sum())
        });
        let shift = std::array::from_fn(|i| {
            (self.shift[i]
                + (0..3)
                    .map(|k| self.matrix[i][k] * rhs.shift[k])
                    .sum::<i32>())
            .rem_euclid(SCALE)
        });
        Self { matrix, shift }
    }

    pub(super) fn parse(raw: &str) -> Result<Self, &'static str> {
        let s: String = raw.chars().filter(|c| !c.is_ascii_whitespace()).collect();
        let mut axes = s.split(',');
        let mut result = Self {
            matrix: [[0; 3]; 3],
            shift: [0; 3],
        };
        for row in 0..3 {
            let expr = axes.next().ok_or("expected three symmetry axes")?;
            let mut rest = expr;
            let mut terms = 0;
            while !rest.is_empty() {
                terms += 1;
                if terms > 4 {
                    return Err("too many symmetry terms");
                }
                let sign = match rest.as_bytes()[0] {
                    b'+' => {
                        rest = &rest[1..];
                        1
                    }
                    b'-' => {
                        rest = &rest[1..];
                        -1
                    }
                    _ if terms == 1 => 1,
                    _ => return Err("missing symmetry sign"),
                };
                let end = rest.find(['+', '-']).unwrap_or(rest.len());
                let term = &rest[..end];
                rest = &rest[end..];
                match term {
                    "x" | "y" | "z" => {
                        let col = usize::from(term.as_bytes()[0] - b'x');
                        if result.matrix[row][col] != 0 {
                            return Err("repeated symmetry variable");
                        }
                        result.matrix[row][col] = sign;
                    }
                    _ => {
                        let (a, b) = term.split_once('/').unwrap_or((term, "1"));
                        let n = a.parse::<i32>().map_err(|_| "unsupported symmetry term")?;
                        let d = b
                            .parse::<i32>()
                            .map_err(|_| "unsupported symmetry denominator")?;
                        if !(1..=SCALE).contains(&d) || SCALE % d != 0 || n < 0 {
                            return Err("unsupported symmetry translation");
                        }
                        result.shift[row] =
                            (result.shift[row] + sign * (n % d) * (SCALE / d)).rem_euclid(SCALE);
                    }
                }
            }
            if terms == 0 {
                return Err("empty symmetry axis");
            }
        }
        if axes.next().is_some() {
            return Err("expected exactly three symmetry axes");
        }
        let [a, b, c] = result.matrix;
        let det = a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
            + a[2] * (b[0] * c[1] - b[1] * c[0]);
        if det.abs() != 1 {
            return Err("non-invertible crystallographic symmetry");
        }
        Ok(result)
    }
}

pub(super) fn validate(
    operators: &[Operation],
    axes: [DVec3; 3],
    hm: Option<&str>,
    number: Option<u16>,
) -> Result<(), &'static str> {
    let set: HashSet<_> = operators.iter().copied().collect();
    if set.len() != operators.len() {
        return Err("duplicate symmetry operation");
    }
    if !set.contains(&Operation::IDENTITY) {
        return Err("missing identity symmetry operation");
    }
    if (number == Some(1)
        || hm.is_some_and(|s| {
            s.split_ascii_whitespace()
                .collect::<String>()
                .eq_ignore_ascii_case("p1")
        }))
        && set.len() != 1
    {
        return Err("explicit symmetry operations contradict P 1");
    }
    for &op in operators {
        let turned: [DVec3; 3] =
            std::array::from_fn(|i| (0..3).map(|j| axes[j] * f64::from(op.matrix[j][i])).sum());
        for i in 0..3 {
            for j in i..3 {
                let observed = turned[i].dot(turned[j]);
                let expected = axes[i].dot(axes[j]);
                // Scale by the two axes; do not mask a short axis using the longest one.
                if (observed - expected).abs() > 1e-4 * axes[i].length() * axes[j].length() {
                    return Err("symmetry operation contradicts the crystal metric");
                }
            }
        }
        if operators.iter().any(|&rhs| !set.contains(&op.compose(rhs))) {
            return Err("symmetry operations are not closed");
        }
    }
    let h = SCALE / 2;
    let t = [0, 0, 0];
    let i = [h, h, h];
    let a = [0, h, h];
    let b = [h, 0, h];
    let c = [h, h, 0];
    let expected: &[[i32; 3]] = match hm
        .and_then(|s| s.trim().bytes().next())
        .map(|b| b.to_ascii_uppercase())
    {
        Some(b'P') => &[t],
        Some(b'I') => &[t, i],
        Some(b'A') => &[t, a],
        Some(b'B') => &[t, b],
        Some(b'C') => &[t, c],
        Some(b'F') => &[t, a, b, c],
        _ => return Ok(()), // e.g. rhombohedral setting: declaration unchecked.
    };
    let translations = operators.iter().filter(|op| op.matrix == ID).count();
    if translations != expected.len()
        || expected
            .iter()
            .any(|&shift| !set.contains(&Operation { matrix: ID, shift }))
    {
        return Err("explicit operation loop contradicts the declared centering");
    }
    Ok(())
}
