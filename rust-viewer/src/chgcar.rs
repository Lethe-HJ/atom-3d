//! VASP5 CHGCAR total electron number density. Subsequent PAW augmentation
//! and spin/magnetization blocks are intentionally ignored.
use crate::structure::Element;
use glam::DVec3;

pub const MAX_CHGCAR_BYTES: usize = 256 * 1024 * 1024;
pub const MAX_CHGCAR_POINTS: usize = 16_777_216;

#[derive(Debug)]
pub struct ChargeGrid {
    pub cell: [DVec3; 3],
    pub positions: Vec<DVec3>,
    pub elements: Vec<Element>,
    pub dims: [usize; 3],
    /// Electrons per cubic Å. Index = x + nx * (y + ny * z).
    pub values: Vec<f32>,
    pub min: f32,
    pub max: f32,
}

fn real(token: &str) -> Result<f64, String> {
    let parsed = if token.contains(['d', 'D']) {
        token.replace(['d', 'D'], "E").parse::<f64>()
    } else {
        token.parse::<f64>()
    };
    parsed
        .ok()
        .filter(|x| x.is_finite())
        .ok_or_else(|| format!("Invalid CHGCAR numeric field: {:.64}", token))
}

fn triple(line: &str) -> Result<DVec3, String> {
    let mut fields = line.split_ascii_whitespace();
    let mut xyz = [0.; 3];
    for x in &mut xyz {
        *x = real(fields.next().ok_or("Missing CHGCAR coordinate")?)?;
    }
    Ok(DVec3::from_array(xyz))
}

pub fn parse_chgcar(data: &[u8]) -> Result<ChargeGrid, String> {
    if data.len() > MAX_CHGCAR_BYTES {
        return Err("CHGCAR exceeds 256 MiB".into());
    }
    let mut lines = std::str::from_utf8(data)
        .map_err(|_| "CHGCAR must be UTF-8 text")?
        .lines();
    lines.next().ok_or("Missing CHGCAR title")?;
    let scale_line = lines.next().ok_or("Missing CHGCAR scale")?;
    let mut scale_words = scale_line.split_ascii_whitespace();
    let mut scales = [0.; 3];
    let mut n = 0;
    for word in &mut scale_words {
        if n == 3 {
            return Err("Invalid CHGCAR scale length".into());
        }
        scales[n] = real(word)?;
        n += 1;
    }
    let mut cell = [DVec3::ZERO; 3];
    for axis in &mut cell {
        *axis = triple(lines.next().ok_or("Incomplete CHGCAR lattice")?)?;
    }
    let raw_volume = cell[0].dot(cell[1].cross(cell[2])).abs();
    if !raw_volume.is_finite() || raw_volume <= 0. {
        return Err("Invalid or singular CHGCAR lattice".into());
    }
    let scale = match n {
        1 if scales[0] > 0. => DVec3::splat(scales[0]),
        1 if scales[0] < 0. => DVec3::splat((-scales[0] / raw_volume).cbrt()),
        3 if scales.iter().all(|&s| s > 0.) => DVec3::from_array(scales),
        _ => return Err("Invalid CHGCAR scaling factor(s)".into()),
    };
    cell.iter_mut().for_each(|axis| *axis *= scale);
    let volume = cell[0].dot(cell[1].cross(cell[2])).abs();
    if !volume.is_finite() || volume <= 0. {
        return Err("Invalid scaled CHGCAR cell volume".into());
    }
    let symbols = lines
        .next()
        .ok_or("Missing VASP5 element names")?
        .split_ascii_whitespace();
    let counts = lines
        .next()
        .ok_or("Missing CHGCAR atom counts")?
        .split_ascii_whitespace();
    let mut elements = Vec::new();
    let mut counts = counts.peekable();
    for symbol in symbols {
        let element = Element::parse(symbol).ok_or("Expected VASP5 element names")?;
        let n: usize = counts
            .next()
            .ok_or("Missing CHGCAR species count")?
            .parse()
            .map_err(|_| "Invalid CHGCAR species count")?;
        if n > 100_000 - elements.len() {
            return Err("CHGCAR exceeds 100000 atoms".into());
        }
        elements.resize(elements.len() + n, element);
    }
    if counts.peek().is_some() || elements.is_empty() {
        return Err("CHGCAR element/count row mismatch or no atoms".into());
    }
    let mut mode = lines.next().ok_or("Missing CHGCAR coordinate mode")?.trim();
    if mode.starts_with(['s', 'S']) {
        mode = lines
            .next()
            .ok_or("Missing coordinate mode after Selective Dynamics")?
            .trim();
    }
    let direct = match mode.as_bytes().first() {
        Some(b'd' | b'D') => true,
        Some(b'c' | b'C' | b'k' | b'K') => false,
        _ => return Err("Expected CHGCAR Direct or Cartesian coordinates".into()),
    };
    let mut positions = Vec::with_capacity(elements.len());
    for _ in 0..elements.len() {
        let v = triple(lines.next().ok_or("Incomplete CHGCAR atom positions")?)?;
        let p = if direct {
            cell[0] * v.x + cell[1] * v.y + cell[2] * v.z
        } else {
            v * scale
        };
        if !p.is_finite() {
            return Err("Non-finite Cartesian CHGCAR position".into());
        }
        positions.push(p);
    }
    let dims_line = lines
        .find(|line| !line.trim().is_empty())
        .ok_or("Missing CHGCAR grid")?;
    let mut dims_words = dims_line.split_ascii_whitespace();
    let mut dims = [0usize; 3];
    for x in &mut dims {
        *x = dims_words
            .next()
            .and_then(|s| s.parse().ok())
            .filter(|&n| n > 0)
            .ok_or("Invalid CHGCAR grid dimension")?;
    }
    if dims_words.next().is_some() {
        return Err("Expected exactly three CHGCAR grid dimensions".into());
    }
    let n = dims
        .into_iter()
        .try_fold(1usize, usize::checked_mul)
        .filter(|&n| n <= MAX_CHGCAR_POINTS)
        .ok_or("CHGCAR grid exceeds 16777216 points")?;
    let mut values = Vec::new();
    // Reject clearly truncated declarations before even reserving the grid.
    let mut words = lines.flat_map(str::split_ascii_whitespace);
    let mut min = f32::INFINITY;
    let mut max = f32::NEG_INFINITY;
    for i in 0..n {
        let raw = real(
            words
                .next()
                .ok_or_else(|| format!("Truncated CHGCAR density: got {i}/{n} points"))?,
        )?;
        // VASP equation n(r)=data(r)/Vcell; integral = mean(raw).
        // https://vasp.at/wiki/index.php/CHGCAR#Format
        let rho = (raw / volume) as f32;
        if !rho.is_finite() {
            return Err("CHGCAR density outside float range".into());
        }
        min = min.min(rho);
        max = max.max(rho);
        values.push(rho);
    }
    Ok(ChargeGrid {
        cell,
        positions,
        elements,
        dims,
        values,
        min,
        max,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const HEADER: &str = "fixture\n-8\n1 0 0\n0 1 0\n0 0 1\nLi O\n1 1\nSelective Dynamics\nDirect\n0.5 0 0 T T T\n0 0.5 0 F F F\n\n";
    #[test]
    fn density_x_fastest_and_integrates_to_mean_raw() {
        let s = format!("{HEADER}2 2 1\n8 16\n24 32\naugmentation occupancies\n2 2 1\n1 1 1 1\n");
        let g = parse_chgcar(s.as_bytes()).unwrap();
        assert_eq!(g.dims, [2, 2, 1]);
        assert_eq!(g.positions, [DVec3::X, DVec3::Y]);
        assert_eq!(g.values, [1., 2., 3., 4.]);
        assert_eq!((g.min, g.max), (1., 4.));
        assert_eq!(g.values.iter().sum::<f32>() * 8. / 4., 20.);
    }

    #[test]
    fn cartesian_scales_with_three_factors() {
        let g = parse_chgcar(
            b"test\n2 3 4\n1 0 0\n0.5 1 0\n0 0 1\nH\n1\nCartesian\n1 1 1\n\n1 1 1\n2.4D1",
        )
        .unwrap();
        assert_eq!(g.cell[1], DVec3::new(1., 3., 0.));
        assert_eq!(g.positions, [DVec3::new(2., 3., 4.)]);
        assert_eq!(g.values, [1.]);
    }

    #[test]
    fn invalid_or_truncated_grid_fails() {
        for body in [
            "2 2 1\n1 2 3",
            "2 2 1\n1 NaN 3 4",
            "0 2 1\n",
            "1000000 1000000 10\n",
        ] {
            assert!(parse_chgcar(format!("{HEADER}{body}").as_bytes()).is_err());
        }
    }
}
