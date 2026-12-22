//! Bounded layout shared by the detached GPU copy and the PNG encoder.
const ROW_ALIGN: u64 = 256;
pub(crate) const MAX_EXTRA_BYTES: u64 = 224 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Layout {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub row: usize,
    pub padded: usize,
    pub required: usize,
    pub rgba: usize,
    pub estimated_extra: u64,
}

impl Layout {
    pub fn new(
        width: u32,
        height: u32,
        samples: u32,
        max_dimension: u32,
        max_mapped_bytes: u64,
    ) -> Result<Self, &'static str> {
        if width == 0 || height == 0 || width > max_dimension || height > max_dimension {
            return Err("Export dimensions exceed the device limit.");
        }
        if !matches!(samples, 1 | 4) {
            return Err("Unsupported export sample count.");
        }
        let row = u64::from(width) * 4;
        let stride = row.div_ceil(ROW_ALIGN) * ROW_ALIGN;
        let h = u64::from(height);
        let padded = stride.checked_mul(h).ok_or("Export size overflow.")?;
        let rgba = row.checked_mul(h).ok_or("Export size overflow.")?;
        let required = padded - (stride - row);
        if padded > max_mapped_bytes || stride > u64::from(u32::MAX) {
            return Err("Export readback exceeds the device buffer limit.");
        }
        // Additional simultaneous allocations, not a claim about device VRAM:
        // resolve + depth + optional MSAA color, full mapped buffer, and room
        // for tight CPU RGBA, PNG encoding and encoded output. Excludes existing
        // scene/viewport memory; callers must leave normal rendering intact.
        let target_planes =
            1 + u64::from(samples) + if samples > 1 { u64::from(samples) } else { 0 };
        let estimated_extra = rgba
            .checked_mul(target_planes + 3)
            .and_then(|x| x.checked_add(padded))
            .ok_or("Export size overflow.")?;
        if estimated_extra > MAX_EXTRA_BYTES {
            return Err("Export exceeds its allocation budget at this sample count.");
        }
        Ok(Self {
            width,
            height,
            stride: stride as u32,
            row: row as usize,
            padded: padded as usize,
            required: required as usize,
            rgba: rgba as usize,
            estimated_extra,
        })
    }
}

impl Layout {
    /// Largest integer-pixel output at exactly the drawable's aspect ratio,
    /// no more than twice its dimensions. The submitted live sample count is
    /// carried through unchanged, including when the target is smaller.
    ///
    /// This is only a size option, not an allocation reservation. A caller
    /// must present any non-1x/non-2x size explicitly and recheck at submit.
    pub fn largest_exact_aspect(
        width: u32,
        height: u32,
        samples: u32,
        max_dimension: u32,
        max_mapped_bytes: u64,
    ) -> Option<Self> {
        if width == 0 || height == 0 || !matches!(samples, 1 | 4) {
            return None;
        }
        let (mut a, mut b) = (width, height);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        let unit_w = width / a;
        let unit_h = height / a;
        let mut lo = 1_u64;
        let mut hi = (2 * u64::from(a))
            .min(u64::from(max_dimension / unit_w))
            .min(u64::from(max_dimension / unit_h));
        let mut best = None;
        // Every positive integer multiple preserves exact aspect. Both
        // padded readback and estimated bytes are monotonic, so binary search
        // needs at most 32 checks, unlike enumerating all output dimensions.
        while lo <= hi {
            let mid = lo + (hi - lo) / 2;
            let w = (u64::from(unit_w) * mid) as u32;
            let h = (u64::from(unit_h) * mid) as u32;
            match Self::new(w, h, samples, max_dimension, max_mapped_bytes) {
                Ok(layout) => {
                    best = Some(layout);
                    lo = mid + 1;
                }
                Err(_) => hi = mid - 1,
            }
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const DIM: u32 = 8192;
    const MAPPED: u64 = 256 * 1024 * 1024;

    fn largest(w: u32, h: u32, samples: u32) -> (u32, u32) {
        let l = Layout::largest_exact_aspect(w, h, samples, DIM, MAPPED).unwrap();
        (l.width, l.height)
    }

    #[test]
    fn exact_aspect_preserves_sample_count_and_row_padding() {
        assert_eq!(largest(1920, 1080, 1), (3840, 2160));
        assert_eq!(largest(1920, 1080, 4), (2816, 1584));
        assert_eq!(
            Layout::new(2816, 1584, 4, DIM, MAPPED)
                .unwrap()
                .estimated_extra,
            231_948_288
        );
        assert!(Layout::new(2832, 1593, 4, DIM, MAPPED).is_err());
        // Coprime dimensions have no intermediate exact-aspect integer size.
        assert_eq!(largest(1537, 865, 4), (1537, 865));
        assert!(Layout::new(3074, 1730, 4, DIM, MAPPED).is_err());
        // Caller supplies the actual live draw sample mode; never recompute
        // the mode from the proposed dimensions.
        assert!(Layout::new(4096, 2048, 4, DIM, MAPPED).is_err());
        assert!(Layout::new(4096, 2049, 1, DIM, MAPPED).is_ok());
    }

    #[test]
    fn device_limits_and_no_fitting_size() {
        let l = Layout::largest_exact_aspect(1920, 1080, 1, 2048, MAPPED).unwrap();
        assert_eq!((l.width, l.height), (2048, 1152));
        let l = Layout::largest_exact_aspect(10, 5, 1, DIM, 256 * 3).unwrap();
        assert_eq!((l.width, l.height), (6, 3));
        // Invalid mode, zero size, and a coprime aspect with even the
        // smallest positive multiple over the device limit.
        assert!(Layout::largest_exact_aspect(10, 0, 1, DIM, MAPPED).is_none());
        assert!(Layout::largest_exact_aspect(10, 5, 2, DIM, MAPPED).is_none());
        assert!(Layout::largest_exact_aspect(1537, 865, 4, 1024, MAPPED).is_none());
        assert!(Layout::largest_exact_aspect(10, 5, 1, DIM, 255).is_none());
        assert_eq!(largest(u32::MAX, u32::MAX, 1), (3127, 3127));
    }

    #[test]
    fn search_matches_exhaustive_small_oracle() {
        for w in 1..=31_u32 {
            for h in 1..=23_u32 {
                for samples in [1, 4] {
                    let best = (1..=2 * w)
                        .filter_map(|x| {
                            let numerator = x * h;
                            if numerator % w != 0 {
                                return None;
                            }
                            Layout::new(x, numerator / w, samples, 40, 4096).ok()
                        })
                        .last();
                    assert_eq!(Layout::largest_exact_aspect(w, h, samples, 40, 4096), best);
                }
            }
        }
    }
}
