//! Exact, source-order i16 XYZ blocks, independent of fixture geometry.
const BLOCK: usize = 128;
const HEADER: usize = 4;

pub(crate) fn pack(source: &[i16]) -> Vec<u32> {
    assert!(!source.is_empty() && source.len() % 3 == 0);
    let blocks = source.len().div_ceil(3 * BLOCK);
    let mut out = vec![0; HEADER * blocks];
    for (block, source) in source.chunks(3 * BLOCK).enumerate() {
        let count = source.len() / 3;
        let mut lo = [i16::MAX; 3];
        let mut hi = [i16::MIN; 3];
        for xyz in source.chunks_exact(3) {
            for a in 0..3 {
                lo[a] = lo[a].min(xyz[a]);
                hi[a] = hi[a].max(xyz[a]);
            }
        }
        let width = std::array::from_fn::<_, 3, _>(|a| {
            32 - ((i32::from(hi[a]) - i32::from(lo[a])) as u32).leading_zeros()
        });
        let stride = width.iter().sum::<u32>();
        let raw = stride == 48;
        let start = out.len();
        let header = HEADER * block;
        out[header] = start as u32;
        out[header + 1] = u32::from(lo[0] as u16) | (u32::from(lo[1] as u16) << 16);
        out[header + 2] = u32::from(lo[2] as u16) | ((count as u32) << 16);
        out[header + 3] = width[0] | (width[1] << 5) | (width[2] << 10) | (u32::from(raw) << 15);
        out.resize(start + (count * stride as usize).div_ceil(32), 0);
        let mut bit = 0usize;
        for xyz in source.chunks_exact(3) {
            for a in 0..3 {
                if width[a] == 0 {
                    continue;
                }
                let v = if raw {
                    u32::from(xyz[a] as u16)
                } else {
                    (i32::from(xyz[a]) - i32::from(lo[a])) as u32
                };
                out[start + bit / 32] |= v << (bit % 32);
                if bit % 32 + width[a] as usize > 32 {
                    out[start + bit / 32 + 1] |= v >> (32 - bit % 32);
                }
                bit += width[a] as usize;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wgsl_validates_with_the_wgpu_naga_version() {
        let source = include_str!("full_grid_raster.wgsl");
        let module = naga::front::wgsl::parse_str(source)
            .unwrap_or_else(|error| panic!("{}", error.emit_to_string(source)));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)
        .unwrap_or_else(|error| panic!("{}", error.emit_to_string(source)));
    }
    #[test]
    fn mixed_words_preserve_signed_components_and_odd_tail() {
        let mut input = Vec::new();
        for i in 0..128 {
            input.extend([i * 2 - 2048, (i % 3) - 17, (i * 7 % 29) - 13]);
        }
        for i in 0..128 {
            input.extend([i16::MIN + i, i16::MAX - i, i - 100]);
        }
        input[3 * 128 + 6..3 * 128 + 9].copy_from_slice(&[i16::MAX, i16::MIN, i16::MAX]);
        input[3 * 128 + 9..3 * 128 + 12].copy_from_slice(&[i16::MIN, i16::MAX, i16::MIN]);
        input.extend([-77, 58, -990]);
        let packed = pack(&input);
        assert_eq!(packed[3] & 31, 8);
        assert_ne!(packed[7] & 32768, 0);
        assert_eq!(packed[10] >> 16, 1);
        for (idx, xyz) in input.chunks_exact(3).enumerate() {
            let h = idx / BLOCK * HEADER;
            let start = packed[h] as usize;
            let widths = [0, 5, 10].map(|shift| ((packed[h + 3] >> shift) & 31) as usize);
            let mut bit = idx % BLOCK * widths.iter().sum::<usize>();
            let base = [packed[h + 1], packed[h + 1] >> 16, packed[h + 2]].map(|v| v as i16);
            for axis in 0..3 {
                let w = widths[axis];
                let mut v = 0;
                if w != 0 {
                    v = packed[start + bit / 32] >> (bit % 32);
                    if bit % 32 + w > 32 {
                        v |= packed[start + bit / 32 + 1] << (32 - bit % 32);
                    }
                    v &= (1 << w) - 1;
                }
                let decoded = if packed[h + 3] & 32768 != 0 {
                    v as i16
                } else {
                    (i32::from(base[axis]) + v as i32) as i16
                };
                assert_eq!(decoded, xyz[axis], "record {idx} axis {axis}");
                bit += w;
            }
        }
    }
}
