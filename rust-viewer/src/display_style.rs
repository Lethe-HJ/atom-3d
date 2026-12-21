//! Visual radii only. Neither this preset nor its fallback enters chemistry.
use crate::structure::Element;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum AtomStyle {
    #[default]
    BallAndStick,
    SpaceFill,
}

// Hundredths of an Å, stored in the previously opaque alpha byte. The
// element RGB stays intact; the sphere fragment still writes opaque alpha.
const FALLBACK: u8 = 180;
pub(crate) const MAX_RADIUS_ANGSTROM: f32 = 1.98;

pub(crate) fn display_radius_byte(element: Element) -> u8 {
    match element.symbol() {
        "H" => 120,
        "C" => 170,
        "N" => 155,
        "O" => 152,
        "F" => 147,
        "P" | "S" => 180,
        "Cl" => 175,
        "Br" => 185,
        "I" => 198,
        _ => FALLBACK,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SphereRadii {
    pub(crate) ball: f32,
    // Normalized display units per Å, with the display slider applied.
    // Zero means all spheres use the original ball radius.
    pub(crate) per_angstrom: f32,
}

impl From<f32> for SphereRadii {
    fn from(ball: f32) -> Self {
        Self {
            ball,
            per_angstrom: 0.,
        }
    }
}

impl SphereRadii {
    pub(crate) fn get(self, element: Option<Element>) -> f32 {
        if self.per_angstrom > 0. {
            f32::from(element.map_or(FALLBACK, display_radius_byte)) * 0.01 * self.per_angstrom
        } else {
            self.ball
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn named_visual_bytes_match_physical_scale_without_palette_dependence() {
        let c = Element::parse("C");
        let o = Element::parse("O");
        let r = SphereRadii {
            ball: 0.04,
            per_angstrom: 0.25,
        };
        assert!((r.get(c) - 1.70 * 0.25).abs() < 1e-7);
        assert!((r.get(o) - 1.52 * 0.25).abs() < 1e-7);
        assert_eq!(SphereRadii::from(0.04).get(o), 0.04);
        assert!(r.get(Element::parse("Au")) <= MAX_RADIUS_ANGSTROM * 0.25);
    }
}
