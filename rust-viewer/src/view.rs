use crate::structure::Structure;
use glam::{DVec3, Mat4, Quat, Vec2, Vec3};

pub const ATOM_RADIUS: f32 = 0.042;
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

pub struct DisplayModel {
    pub points: Vec<Vec3>,
    pub cell_lines: Vec<Vec3>,
}

impl DisplayModel {
    pub fn new(s: &Structure) -> Self {
        let corners = s
            .cell
            .map(|[a, b, c]| [DVec3::ZERO, a, b, a + b, c, a + c, b + c, a + b + c]);
        let mut all = s
            .positions()
            .iter()
            .copied()
            .chain(corners.iter().flatten().copied());
        let Some(first) = all.next() else {
            return Self {
                points: Vec::new(),
                cell_lines: Vec::new(),
            };
        };
        let (min, max) = all.fold((first, first), |(lo, hi), p| (lo.min(p), hi.max(p)));
        let center = (min + max) * 0.5;
        let inv_radius = 0.90 / ((max - min).length() * 0.5).max(0.5);
        let normalize = |p: DVec3| ((p - center) * inv_radius).as_vec3();
        let points = s.positions().iter().copied().map(normalize).collect();
        let cell_lines = corners
            .map(|c| {
                EDGES
                    .iter()
                    .flat_map(|&(i, j)| [normalize(c[i]), normalize(c[j])])
                    .collect()
            })
            .unwrap_or_default();
        Self { points, cell_lines }
    }
}

#[derive(Debug)]
pub struct View {
    pub yaw: f32,
    pub pitch: f32,
    pub half_height: f32,
}

impl Default for View {
    fn default() -> Self {
        Self {
            yaw: -0.42,
            pitch: 0.32,
            half_height: 1.1,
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

    pub fn matrices(&self, aspect: f32) -> (Mat4, Mat4) {
        let aspect = aspect.max(0.001);
        let height = self.half_height / aspect.min(1.0);
        let width = height * aspect;
        let view = Mat4::from_translation(Vec3::new(0.0, 0.0, -4.0))
            * Mat4::from_quat(Quat::from_rotation_x(self.pitch) * Quat::from_rotation_y(self.yaw));
        (
            view,
            Mat4::orthographic_rh(-width, width, -height, height, 0.01, 10.0),
        )
    }

    pub fn pick(&self, points: &[Vec3], aspect: f32, ndc: Vec2) -> Option<usize> {
        let (view, proj) = self.matrices(aspect);
        let target = Vec2::new(ndc.x / proj.x_axis.x, ndc.y / proj.y_axis.y);
        let mut front = f32::NEG_INFINITY;
        let mut selected = None;
        for (idx, &point) in points.iter().enumerate() {
            let mid = view.transform_point3(point);
            let d2 = (target - mid.truncate()).length_squared();
            if d2 <= ATOM_RADIUS * ATOM_RADIUS {
                let depth = mid.z + (ATOM_RADIUS * ATOM_RADIUS - d2).sqrt();
                if depth > front {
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
        };
        let points = [Vec3::new(0.0, 0.0, -0.3), Vec3::new(0.0, 0.0, 0.2)];
        assert_eq!(view.pick(&points, 2.0, Vec2::ZERO), Some(1));
        assert_eq!(view.pick(&points, 2.0, Vec2::ONE), None);
    }
}
