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
