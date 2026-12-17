use atom3d_viewer::surface_bvh::{
    Ray, SurfaceBvh, MAX_SURFACE_PICK_TRIANGLES, MAX_SURFACE_PICK_VERTICES,
};
use glam::{DMat3, DVec3};

fn points(mesh: &[f32], indices: &[u32]) -> [DVec3; 3] {
    std::array::from_fn(|i| {
        let p = indices[i] as usize * 3;
        DVec3::new(mesh[p] as f64, mesh[p + 1] as f64, mesh[p + 2] as f64)
    })
}

// Independent double-precision Möller–Trumbore oracle for interior/miss probes.
fn reference(mesh: &[f32], ix: &[u32], o: DVec3, d: DVec3, near: f64, far: f64) -> Option<f64> {
    let mut best: Option<f64> = None;
    for corners in ix.chunks_exact(3) {
        let [a, b, c] = points(mesh, corners);
        let e = b - a;
        let f = c - a;
        let h = d.cross(f);
        let det = e.dot(h);
        if det.abs() < 1e-13 {
            continue;
        }
        let s = o - a;
        let q = s.cross(e);
        let u = s.dot(h) / det;
        let v = d.dot(q) / det;
        let t = f.dot(q) / det;
        if u >= 0. && v >= 0. && u + v <= 1. && t >= near && t <= best.unwrap_or(far) {
            best = Some(t);
        }
    }
    best
}

fn layered_tiles(side: usize, basis: DMat3) -> (Vec<f32>, Vec<u32>) {
    let mut mesh = Vec::new();
    let mut indices = Vec::new();
    for layer in [0., 0.2, 0.55] {
        for y in 0..side {
            for x in 0..side {
                let low = DVec3::new(x as f64 / side as f64, y as f64 / side as f64, layer);
                let step = 0.77 / side as f64;
                let first = (mesh.len() / 3) as u32;
                for p in [
                    low,
                    low + DVec3::X * step,
                    low + (DVec3::X + DVec3::Y) * step,
                    low + DVec3::Y * step,
                ] {
                    mesh.extend((basis * p).as_vec3().to_array());
                }
                indices.extend([first, first + 1, first + 2, first, first + 3, first + 2]);
            }
        }
    }
    (mesh, indices)
}

#[test]
fn independent_oracle_matches_layers_and_misses_in_orthogonal_and_skew_frames() {
    let skew = DMat3::from_cols(
        DVec3::new(2., 0., 0.),
        DVec3::new(0.8, 1.5, 0.),
        DVec3::new(-0.45, 0.6, 1.4),
    );
    for basis in [DMat3::IDENTITY, skew] {
        let (mesh, ix) = layered_tiles(11, basis);
        let tree = SurfaceBvh::build(mesh.clone(), ix.clone()).unwrap();
        let mut hits = 0;
        let mut misses = 0;
        for i in 0..192 {
            let x = (i * 37 % 193) as f64 / 181. + 0.002;
            let y = (i * 71 % 193) as f64 / 189. + 0.003;
            let o = basis * DVec3::new(x, y, if i % 2 == 0 { -1. } else { 2. });
            let d = (basis
                * DVec3::new(
                    (i % 3) as f64 * 0.02,
                    -0.012,
                    if i % 2 == 0 { 1. } else { -1. },
                ))
            .normalize();
            let far = if i % 7 == 0 { 0.7 } else { 7. };
            let result = tree.nearest(Ray::new(o, d, 0., far).unwrap());
            match (result, reference(&mesh, &ix, o, d, 0., far)) {
                (Some(hit), Some(t)) => {
                    hits += 1;
                    assert!((hit.distance - t).abs() < 1e-10);
                    assert!((hit.point - (o + d * t)).length() < 1e-10);
                }
                (None, None) => {
                    misses += 1;
                }
                other => panic!("oracle disagreement: {other:?}"),
            }
        }
        assert!(hits > 30 && misses > 30);
    }
}

#[test]
fn boundaries_two_sides_parallel_clips_grazing_and_ties() {
    let p = vec![0., 0., 0., 1., 0., 0., 1., 1., 0., 0., 1., 0.];
    let tree = SurfaceBvh::build(p, vec![0, 1, 2, 0, 3, 2, 2, 2, 2, 0, 1, 2]).unwrap();
    for point in [
        DVec3::new(0.5, 0.5, 1.),
        DVec3::new(0., 0., 1.),
        DVec3::new(1., 1., 1.),
    ] {
        let hit = tree
            .nearest(Ray::new(point, -DVec3::Z, 1., 1.).unwrap())
            .unwrap();
        assert_eq!(hit.triangle, 0);
        assert_eq!(hit.point, point - DVec3::Z);
        assert_eq!(
            tree.nearest(Ray::new(point - DVec3::Z * 2., DVec3::Z, 0., 1.).unwrap())
                .unwrap()
                .triangle,
            0
        );
        assert!(tree
            .nearest(Ray::new(point, -DVec3::Z, 0., 0.999).unwrap())
            .is_none());
    }
    let grazes = tree
        .nearest(
            Ray::new(
                DVec3::new(-0.5, 0.25, 1e-12),
                DVec3::new(1., 0., -1e-12),
                0.,
                2.,
            )
            .unwrap(),
        )
        .unwrap();
    assert!(grazes.point.distance(DVec3::new(0.5, 0.25, 0.)) < 1e-10);
    assert!(tree
        .nearest(Ray::new(DVec3::new(0.5, 0.5, 0.), DVec3::X, 0., 2.).unwrap())
        .is_none());
    assert!(tree
        .nearest(Ray::new(DVec3::new(-1e-9, 0., 1.), -DVec3::Z, 0., 2.).unwrap())
        .is_none());
}

#[test]
fn rejects_invalid_ranges_and_meshes_and_caps_degenerate_input() {
    let p = vec![0., 0., 0., 1., 0., 0., 1., 1., 0.];
    assert!(SurfaceBvh::build(p.clone(), vec![0, 1, 3]).is_err());
    assert!(SurfaceBvh::build(vec![f32::NAN, 0., 0.], vec![0, 0, 0]).is_err());
    assert!(SurfaceBvh::build(p.clone(), vec![0, 1]).is_err());
    assert!(SurfaceBvh::build(vec![0.; (MAX_SURFACE_PICK_VERTICES + 1) * 3], vec![]).is_err());
    assert!(SurfaceBvh::build(p.clone(), vec![0; (MAX_SURFACE_PICK_TRIANGLES + 1) * 3]).is_err());
    assert!(Ray::new(DVec3::ZERO, DVec3::ZERO, 0., 1.).is_none());
    assert!(Ray::new(DVec3::ZERO, DVec3::Z, 1., 0.).is_none());
    assert!(Ray::new(DVec3::ZERO, DVec3::Z, 0., f64::INFINITY).is_none());
    let ray = Ray::new(DVec3::Z, -DVec3::Z, 0., 2.).unwrap();
    assert!(SurfaceBvh::build(vec![], vec![])
        .unwrap()
        .nearest(ray)
        .is_none());
    // Same centroid everywhere, zero-area: remains balanced and terminates.
    let deg = SurfaceBvh::build(p, vec![0; MAX_SURFACE_PICK_TRIANGLES * 3]).unwrap();
    assert!(deg.nearest(ray).is_none());
    assert!(deg.resident_bytes() < 13 * 1024 * 1024);
}

#[test]
#[ignore = "release-only native comparison; use --release --ignored --nocapture"]
fn measured_ray_index_against_scalar_reference() {
    use std::{hint::black_box, time::Instant};
    let (mesh, ix) = layered_tiles(100, DMat3::IDENTITY);
    let start = Instant::now();
    let accel = SurfaceBvh::build(mesh.clone(), ix.clone()).unwrap();
    let build = start.elapsed();
    let rays: Vec<_> = (0..600)
        .map(|i| {
            DVec3::new(
                (i * 37 % 601) as f64 / 597. + 0.001,
                (i * 71 % 601) as f64 / 596. + 0.002,
                2.,
            )
        })
        .collect();
    let start = Instant::now();
    let fast: Vec<_> = rays
        .iter()
        .map(|&o| {
            black_box(&accel)
                .nearest(Ray::new(o, -DVec3::Z, 0., 4.).unwrap())
                .map(|h| h.distance)
        })
        .collect();
    let query = start.elapsed();
    let start = Instant::now();
    let slow: Vec<_> = rays
        .iter()
        .map(|&o| reference(black_box(&mesh), &ix, o, -DVec3::Z, 0., 4.))
        .collect();
    let linear = start.elapsed();
    for (a, b) in fast.into_iter().zip(slow) {
        assert_eq!(a.is_some(), b.is_some());
        if let (Some(a), Some(b)) = (a, b) {
            assert!((a - b).abs() < 1e-10);
        }
    }
    println!("triangles={} rays={} resident_bytes={} build_ms={:.3} bvh_total_ms={:.3} scalar_total_ms={:.3}",
        ix.len()/3,rays.len(),accel.resident_bytes(),build.as_secs_f64()*1000.,query.as_secs_f64()*1000.,linear.as_secs_f64()*1000.);
}
