use crate::structure::Structure;
use glam::{DVec3, Mat4, Quat, Vec2, Vec3};

pub const ATOM_RADIUS: f32 = 0.042;
pub(crate) const NEAR: f32 = 0.01;
pub(crate) const FAR: f32 = 10.0;
const EDGES: [(usize, usize); 12] = [
    (0, 1),
    (0, 2),
    (0, 4),
    (1, 3),
    (1, 5),
    (2, 3),
    (2, 6),
    (3, 7),
    (4, 5),
    (4, 6),
    (5, 7),
    (6, 7),
];

#[derive(Clone)]
pub struct DisplayModel {
    pub points: Vec<Vec3>,
    pub cell_lines: Vec<Vec3>,
    pub units_per_angstrom: f64,
}

pub(crate) fn cell_corners([a, b, c]: [DVec3; 3]) -> [DVec3; 8] {
    [DVec3::ZERO, a, b, a + b, c, a + c, b + c, a + b + c]
}

pub(crate) fn cell_lines(corners: [DVec3; 8], normalize: impl Fn(DVec3) -> Vec3) -> Vec<Vec3> {
    EDGES
        .iter()
        .flat_map(|&(i, j)| [normalize(corners[i]), normalize(corners[j])])
        .collect()
}

impl DisplayModel {
    pub fn new(s: &Structure) -> Self {
        let corners = s.cell.map(cell_corners);
        let mut all = s
            .positions()
            .iter()
            .copied()
            .chain(corners.iter().flatten().copied());
        let Some(first) = all.next() else {
            return Self {
                points: Vec::new(),
                cell_lines: Vec::new(),
                units_per_angstrom: 1.,
            };
        };
        let (min, max) = all.fold((first, first), |(lo, hi), p| (lo.min(p), hi.max(p)));
        let center = (min + max) * 0.5;
        let inv_radius = 0.90 / ((max - min).length() * 0.5).max(0.5);
        let normalize = |p: DVec3| ((p - center) * inv_radius).as_vec3();
        let points = s.positions().iter().copied().map(normalize).collect();
        let cell_lines = corners
            .map(|c| cell_lines(c, normalize))
            .unwrap_or_default();
        Self {
            points,
            cell_lines,
            units_per_angstrom: inv_radius,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct View {
    pub yaw: f32,
    pub pitch: f32,
    pub half_height: f32,
    pan: Vec2,
}

impl Default for View {
    fn default() -> Self {
        Self {
            yaw: -0.42,
            pitch: 0.32,
            half_height: 1.1,
            pan: Vec2::ZERO,
        }
    }
}

impl View {
    pub fn rotate(&mut self, dx: f32, dy: f32) {
        self.yaw = (self.yaw + dx * 0.008).rem_euclid(std::f32::consts::TAU);
        self.pitch = (self.pitch + dy * 0.008).clamp(-1.55, 1.55);
    }

    pub fn zoom(&mut self, pixels: f32) {
        self.half_height =
            (self.half_height * (pixels.clamp(-300.0, 300.0) * 0.002).exp()).clamp(0.12, 4.0);
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn pan_pixels(&mut self, dx: f32, dy: f32, width: f32, height: f32) {
        if width > 0.0 && height > 0.0 {
            let (w, h) = self.extents(width / height);
            self.pan += Vec2::new(dx * 2.0 * w / width, -dy * 2.0 * h / height);
            self.pan = self.pan.clamp(Vec2::splat(-128.0), Vec2::splat(128.0));
        }
    }

    // Convert the view-space pan to a model-space camera target for Worker culling.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn target_offset(&self) -> DVec3 {
        (self.rotation().conjugate() * (-self.pan).extend(0.0)).as_dvec3()
    }

    pub(crate) fn rotation(&self) -> Quat {
        Quat::from_rotation_x(self.pitch) * Quat::from_rotation_y(self.yaw)
    }

    pub(crate) fn extents(&self, aspect: f32) -> (f32, f32) {
        let aspect = aspect.max(0.001);
        let height = self.half_height / aspect.min(1.0);
        let width = height * aspect;
        (width, height)
    }

    pub fn matrices(&self, aspect: f32) -> (Mat4, Mat4) {
        let (width, height) = self.extents(aspect);
        let view = Mat4::from_translation(Vec3::new(self.pan.x, self.pan.y, -4.0))
            * Mat4::from_quat(self.rotation());
        (
            view,
            Mat4::orthographic_rh(-width, width, -height, height, NEAR, FAR),
        )
    }

    pub fn pick(&self, points: &[Vec3], aspect: f32, ndc: Vec2) -> Option<usize> {
        self.pick_with_radius(points, aspect, ndc, ATOM_RADIUS)
    }

    pub fn pick_with_radius(
        &self,
        points: &[Vec3],
        aspect: f32,
        ndc: Vec2,
        radius: f32,
    ) -> Option<usize> {
        self.pick_with_radii(points, aspect, ndc, |_| radius)
    }

    pub(crate) fn pick_with_radii(
        &self,
        points: &[Vec3],
        aspect: f32,
        ndc: Vec2,
        radius_at: impl Fn(usize) -> f32,
    ) -> Option<usize> {
        let (view, proj) = self.matrices(aspect);
        let target = Vec2::new(ndc.x / proj.x_axis.x, ndc.y / proj.y_axis.y);
        let mut front = f32::NEG_INFINITY;
        let mut selected = None;
        for (idx, &point) in points.iter().enumerate() {
            let mid = view.transform_point3(point);
            if !(-10.0..=-0.01).contains(&mid.z) {
                continue;
            }
            let d2 = (target - mid.truncate()).length_squared();
            let radius = radius_at(idx);
            if d2 <= radius * radius {
                let depth = mid.z + (radius * radius - d2).sqrt();
                if depth >= front {
                    front = depth;
                    selected = Some(idx);
                }
            }
        }
        selected
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::structure::parse_xyz;

    #[test]
    fn preserves_model_coordinates_when_framing() {
        let s = parse_xyz("2\nfixture\nC 100 0 0\nO 102 0 0\n").unwrap();
        let display = DisplayModel::new(&s);
        assert!(display.points[0].x < 0.0 && display.points[1].x > 0.0);
        assert_eq!(s.positions()[0].x, 100.0);
    }

    #[test]
    fn picks_front_atom_and_rejects_background() {
        let view = View {
            yaw: 0.0,
            pitch: 0.0,
            half_height: 1.0,
            pan: Vec2::ZERO,
        };
        let points = [Vec3::new(0.0, 0.0, -0.3), Vec3::new(0.0, 0.0, 0.2)];
        assert_eq!(view.pick(&points, 2.0, Vec2::ZERO), Some(1));
        assert_eq!(view.pick(&points, 2.0, Vec2::ONE), None);
    }
    #[test]
    fn picks_the_front_sphere_surface_not_the_nearest_center() {
        let mut view = View {
            yaw: 0.0,
            pitch: 0.0,
            half_height: 1.0,
            pan: Vec2::ZERO,
        };
        let points = [Vec3::new(0.195, 0.0, 0.1), Vec3::new(0.0, 0.0, 0.08)];
        assert_eq!(
            view.pick_with_radius(&points, 2.0, Vec2::ZERO, 0.2),
            Some(1)
        );
        view.yaw = std::f32::consts::PI;
        assert_eq!(
            view.pick_with_radius(&points, 2.0, Vec2::ZERO, 0.2),
            Some(1)
        );
        assert_eq!(
            view.pick_with_radius(&points, 2.0, Vec2::ZERO, 0.05),
            Some(1)
        );
        assert_eq!(view.pick_with_radius(&points, 2.0, Vec2::Y, 0.2), None);
    }

    #[test]
    fn panning_moves_the_drawn_point_and_its_exact_pick_together() {
        let mut view = View {
            yaw: 0.0,
            pitch: 0.0,
            half_height: 1.0,
            pan: Vec2::ZERO,
        };
        view.pan_pixels(20.0, 10.0, 100.0, 100.0);
        assert_eq!(view.pick(&[Vec3::ZERO], 1.0, Vec2::new(0.4, -0.2)), Some(0));
        assert_eq!(view.pick(&[Vec3::ZERO], 1.0, Vec2::ZERO), None);
    }
}
