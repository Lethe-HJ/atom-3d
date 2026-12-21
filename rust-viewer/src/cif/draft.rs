//! Small input form. Validate before launching a document replacement, then
//! let the normal Worker import the explicitly authored P1 structure.
use super::{basis_from_parameters, type_element};
use std::fmt::Write;

const MAX_DRAFT_SITES: usize = 256;
const MAX_DRAFT_BYTES: usize = 16_384;

/// Accept one species and three fractional coordinates per line, plus an
/// optional occupancy. Never wrap user input or infer a space group.
pub fn p1_draft(cell: [f64; 6], input: &str) -> Result<String, String> {
    if input.len() > MAX_DRAFT_BYTES {
        return Err("位点输入过长，最多 16 KiB。".into());
    }
    let [a, b, c, alpha, beta, gamma] = cell;
    basis_from_parameters([a, b, c], [alpha, beta, gamma])
        .map_err(|_| "无效的晶胞参数：请检查边长和三个角度。".to_string())?;
    let mut text = format!("data_atom3d_new\n_cell_length_a {a:e}\n_cell_length_b {b:e}\n_cell_length_c {c:e}\n_cell_angle_alpha {alpha:e}\n_cell_angle_beta {beta:e}\n_cell_angle_gamma {gamma:e}\n_space_group_name_H-M_alt 'P 1'\n_space_group_IT_number 1\nloop_\n_atom_site_label\n_atom_site_type_symbol\n_atom_site_fract_x\n_atom_site_fract_y\n_atom_site_fract_z\n_atom_site_occupancy\n");
    let (mut count, mut occupied) = (0, false);
    for (line, row) in input.lines().enumerate() {
        let mut words = row.split_ascii_whitespace();
        let Some(symbol) = words.next() else {
            continue;
        };
        let err = |reason| format!("第 {} 行：{reason}", line + 1);
        let element = type_element(symbol).ok_or_else(|| err("元素或离子符号无效。"))?;
        let mut coordinate = || {
            words
                .next()
                .and_then(|w| w.parse::<f64>().ok())
                .filter(|v| (0.0..1.0).contains(v))
                .ok_or_else(|| err("请输入三个 [0, 1) 范围内的分数坐标。"))
        };
        let [x, y, z] = [coordinate()?, coordinate()?, coordinate()?];
        let occupancy = match words.next() {
            None => 1.0,
            Some(w) => w
                .parse::<f64>()
                .ok()
                .filter(|v| (0.0..=1.0).contains(v))
                .ok_or_else(|| err("占位率必须在 0 到 1 之间。"))?,
        };
        if words.next().is_some() {
            return Err(err("每行只接受元素、三个坐标和可选占位率。"));
        }
        count += 1;
        if count > MAX_DRAFT_SITES {
            return Err("最多可输入 256 个位点。".into());
        }
        occupied |= occupancy > 0.0;
        writeln!(
            text,
            "{}{count} {symbol} {x:e} {y:e} {z:e} {occupancy:e}",
            element.symbol()
        )
        .expect("String writes are infallible");
    }
    if !occupied {
        return Err("至少需要一个占位率大于 0 的位点。".into());
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cif::Parser;
    const CELL: [f64; 6] = [4., 5., 6., 90., 90., 120.];

    #[test]
    fn authored_draft_roundtrips_charge_and_coincidence_without_inference() {
        let text = p1_draft(
            CELL,
            "Si4+ .125 .25 .5\nSn .5 .5 .5 .8\nIn .5 .5 .5 .2\nO 0 0 .75 0",
        )
        .unwrap();
        let mut p = Parser::default();
        p.push(text.as_bytes()).unwrap();
        let c = p.finish().unwrap();
        assert_eq!(c.declared_number, Some(1));
        assert_eq!(c.sites[0].type_symbol, "Si4+");
        assert_eq!(c.images.len(), 4);
        assert_eq!(c.sites[1].fractional, c.sites[2].fractional);
        assert_eq!(c.sites[3].occupancy, 0.);
    }

    #[test]
    fn invalid_metrics_records_and_unwrappable_coordinates_are_rejected() {
        assert!(p1_draft([4., 5., 6., 20., 20., 120.], "C 0 0 0").is_err());
        for row in [
            "C 1 0 0",
            "C -.1 0 0",
            "C NaN 0 0",
            "C 0 0 0 0",
            "C 0 0 0 1.1",
            "C; 0 0 0",
            "C 0 0 0 1 extra",
            "C 0 0",
            "",
        ] {
            assert!(p1_draft(CELL, row).is_err(), "{row}");
        }
        assert!(p1_draft(CELL, &"C 0 0 0\n".repeat(MAX_DRAFT_SITES + 1)).is_err());
    }
}
