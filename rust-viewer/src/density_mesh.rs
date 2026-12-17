//! Bounded Surface Nets for x-fastest scalar grids.
pub struct DensityMesh {
    pub positions: Vec<[f32; 3]>,
    pub indices: Vec<u32>,
    /// Area-weighted outward unit normals in fractional space (zero if degenerate).
    pub normals: Vec<[f32; 3]>,
}

const MAX_SAMPLES: usize = 16_777_216;
const MAX_SLAB_CELLS: usize = 1_048_576;
const MAX_VERTICES: usize = 500_000;
const MAX_INDICES: usize = 3_000_000;
const NONE: u32 = u32::MAX;

/// Extract an isosurface in normalized fractional coordinates, with high values
/// inside. Nonperiodic samples include both endpoints; periodic samples occupy
/// [0,1). A periodic ghost ring completes the dual faces before clipping
/// them exactly to the central unit cell, with no caps or box-spanning faces.
pub fn surface_nets(
    values: &[f32],
    dims: [usize; 3],
    iso: f32,
    periodic: bool,
) -> Result<DensityMesh, &'static str> {
    if dims.iter().any(|&d| d < 2) || !iso.is_finite() {
        return Err("invalid density grid dimensions or isovalue");
    }
    let count = dims
        .into_iter()
        .try_fold(1usize, usize::checked_mul)
        .ok_or("density grid size overflow")?;
    if count != values.len() || count > MAX_SAMPLES {
        return Err("density grid size is unsupported");
    }
    if values.iter().any(|v| !v.is_finite()) {
        return Err("nonfinite density sample");
    }
    let scale = if periodic { dims } else { dims.map(|d| d - 1) };
    let cells = if periodic { dims.map(|d| d + 2) } else { scale };
    let offset = usize::from(periodic);
    let [nx, ny, nz] = cells;
    let plane = nx * ny;
    if plane > MAX_SLAB_CELLS {
        return Err("density mesh slab exceeds memory limit");
    }
    let mut slots = vec![NONE; 2 * plane];
    let slot = |[x, y, z]: [usize; 3]| (z & 1) * plane + y * nx + x;
    let mut mesh = DensityMesh {
        positions: vec![],
        indices: vec![],
        normals: vec![],
    };
    for z in 0..nz {
        slots[(z & 1) * plane..((z & 1) + 1) * plane].fill(NONE);
        for y in 0..ny {
            for x in 0..nx {
                let p = [x, y, z];
                let sample: [f32; 8] = std::array::from_fn(|v| {
                    let [i, j, k] = std::array::from_fn(|a| {
                        let q = p[a] + ((v >> a) & 1);
                        if !periodic {
                            q
                        } else if q == 0 {
                            dims[a] - 1
                        } else if q > dims[a] {
                            q - 1 - dims[a]
                        } else {
                            q - 1
                        }
                    });
                    values[(k * dims[1] + j) * dims[0] + i]
                });
                let mask = sample
                    .iter()
                    .enumerate()
                    .fold(0u8, |m, (i, &v)| m | ((u8::from(v >= iso)) << i));
                if mask == 0 || mask == 255 {
                    continue;
                }
                if mesh.positions.len() == MAX_VERTICES {
                    return Err("density mesh vertex limit exceeded");
                }
                let mut mean = [0.0f64; 3];
                let mut n = 0u32;
                for a in 0..8 {
                    for axis in 0..3 {
                        let b = a | (1 << axis);
                        if a == b || (mask >> a) & 1 == (mask >> b) & 1 {
                            continue;
                        }
                        let lo = f64::from(sample[a]);
                        let t = (f64::from(iso) - lo) / (f64::from(sample[b]) - lo);
                        for k in 0..3 {
                            mean[k] += if k == axis { t } else { ((a >> k) & 1) as f64 };
                        }
                        n += 1;
                    }
                }
                slots[slot(p)] = mesh.positions.len() as u32;
                mesh.positions.push(std::array::from_fn(|a| {
                    ((p[a] as f64 - offset as f64 + mean[a] / f64::from(n)) / scale[a] as f64)
                        as f32
                }));
                for axis in 0..3 {
                    if (mask & 1) == ((mask >> (1 << axis)) & 1) {
                        continue;
                    }
                    let u = (axis + 1) % 3;
                    let v = (axis + 2) % 3;
                    if p[u] == 0 || p[v] == 0 {
                        continue;
                    }
                    let mut a = p;
                    a[u] -= 1;
                    let mut b = a;
                    b[v] -= 1;
                    let mut c = p;
                    c[v] -= 1;
                    let [q, r, s, t] = [p, a, b, c].map(|pos| slots[slot(pos)]);
                    debug_assert!(![q, r, s, t].contains(&NONE));
                    if [q, r, s, t].contains(&NONE) {
                        return Err("inconsistent density mesh connectivity");
                    }
                    if mesh.indices.len() + 6 > MAX_INDICES {
                        return Err("density mesh triangle limit exceeded");
                    }
                    if mask & 1 != 0 {
                        mesh.indices.extend([q, r, s, q, s, t]);
                    } else {
                        mesh.indices.extend([q, s, r, q, t, s]);
                    }
                }
            }
        }
    }
    mesh.normals.resize(mesh.positions.len(), [0.; 3]);
    for tri in mesh.indices.chunks_exact(3) {
        let [a, b, c] = [tri[0], tri[1], tri[2]].map(|i| mesh.positions[i as usize]);
        let [u, v]: [[f32; 3]; 2] = [b, c].map(|p| std::array::from_fn(|i| p[i] - a[i]));
        let normal = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        for &i in tri {
            for (v, n) in mesh.normals[i as usize].iter_mut().zip(normal) {
                *v += n;
            }
        }
    }
    for n in &mut mesh.normals {
        let length = n.iter().map(|x| x * x).sum::<f32>().sqrt();
        if length > 0.0 {
            *n = n.map(|x| x / length);
        }
    }
    if periodic {
        clip_unit_cell(mesh)
    } else {
        Ok(mesh)
    }
}

#[derive(Clone, Copy, Default)]
struct Corner {
    pos: [f32; 3],
    normal: [f32; 3],
}

fn clip_unit_cell(mesh: DensityMesh) -> Result<DensityMesh, &'static str> {
    let inside = |p: [f32; 3]| p.iter().all(|v| (0.0..=1.0).contains(v));
    let mut remap = vec![NONE; mesh.positions.len()];
    let mut clipped = DensityMesh {
        positions: Vec::with_capacity(mesh.positions.len()),
        normals: Vec::with_capacity(mesh.normals.len()),
        indices: Vec::with_capacity(mesh.indices.len()),
    };
    for tri in mesh.indices.chunks_exact(3) {
        let positions = [tri[0], tri[1], tri[2]].map(|i| mesh.positions[i as usize]);
        if positions.iter().copied().all(inside) {
            if clipped.indices.len() + 3 > MAX_INDICES {
                return Err("density mesh triangle limit exceeded");
            }
            for &i in tri {
                let i = i as usize;
                let index = &mut remap[i];
                if *index == NONE {
                    if clipped.positions.len() == MAX_VERTICES {
                        return Err("density mesh vertex limit exceeded");
                    }
                    *index = clipped.positions.len() as u32;
                    clipped.positions.push(mesh.positions[i]);
                    clipped.normals.push(mesh.normals[i]);
                }
                clipped.indices.push(*index);
            }
            continue;
        }
        if (0..3).any(|axis| {
            positions.iter().all(|p| p[axis] < 0.0) || positions.iter().all(|p| p[axis] > 1.0)
        }) {
            continue;
        }

        // Sutherland–Hodgman: clipping a convex triangle by six planes
        // has at most nine corners. Identical shared edges cut identically.
        let mut a = [Corner::default(); 9];
        let mut b = a;
        let mut len = 3;
        for (k, &i) in tri.iter().enumerate() {
            a[k] = Corner {
                pos: positions[k],
                normal: mesh.normals[i as usize],
            };
        }
        for axis in 0..3 {
            for boundary in [0.0, 1.0] {
                if len == 0 {
                    break;
                }
                let contains = |q: Corner| {
                    if boundary == 0.0 {
                        q.pos[axis] >= boundary
                    } else {
                        q.pos[axis] <= boundary
                    }
                };
                let mut prev = a[len - 1];
                let mut out = 0;
                for &next in &a[..len] {
                    if contains(prev) != contains(next)
                        && prev.pos[axis] != boundary
                        && next.pos[axis] != boundary
                    {
                        // Interpolate in canonical axis order to avoid rounding cracks
                        // when adjacent triangles traverse a shared edge in reverse.
                        let (lo, hi) = if prev.pos[axis] < next.pos[axis] {
                            (prev, next)
                        } else {
                            (next, prev)
                        };
                        let t = (boundary - lo.pos[axis]) / (hi.pos[axis] - lo.pos[axis]);
                        let mix = |u: [f32; 3], v: [f32; 3]| {
                            std::array::from_fn(|k| u[k] + (v[k] - u[k]) * t)
                        };
                        let mut pos = mix(lo.pos, hi.pos);
                        pos[axis] = boundary;
                        b[out] = Corner {
                            pos,
                            normal: mix(lo.normal, hi.normal),
                        };
                        out += 1;
                    }
                    if contains(next) {
                        b[out] = next;
                        out += 1;
                    }
                    prev = next;
                }
                len = out;
                std::mem::swap(&mut a, &mut b);
            }
        }
        if len < 3 {
            continue;
        }
        if clipped.positions.len() + len > MAX_VERTICES {
            return Err("density mesh vertex limit exceeded");
        }
        if clipped.indices.len() + 3 * (len - 2) > MAX_INDICES {
            return Err("density mesh triangle limit exceeded");
        }
        let first = clipped.positions.len() as u32;
        for c in &a[..len] {
            clipped.positions.push(c.pos.map(|x| x.clamp(0.0, 1.0)));
            clipped.normals.push(c.normal);
        }
        for i in 1..(len - 1) as u32 {
            clipped.indices.extend([first, first + i, first + i + 1]);
        }
    }
    Ok(clipped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planar_crossings_have_outward_winding_on_all_axes() {
        let dims = [3; 3];
        for axis in 0..3 {
            for sign in [-1.0, 1.0] {
                let values: Vec<_> = (0..27)
                    .map(|i| sign * ((i / 3usize.pow(axis as u32)) % 3) as f32)
                    .collect();
                let mesh = surface_nets(&values, dims, 0.5 * sign, false).unwrap();
                assert_eq!(mesh.positions.len(), 4);
                assert_eq!(mesh.indices.len(), 6);
                assert!(mesh.positions.iter().all(|p| p[axis] == 0.25));
                assert!(mesh.normals.iter().all(|n| n[axis] == -sign));
            }
        }
    }

    #[test]
    fn periodic_boundary_samples_wrap_without_box_spanning_faces() {
        let values: Vec<_> = (0..27)
            .map(|i| if i % 3 == 0 { 1.0 } else { 0.0 })
            .collect();
        let mesh = surface_nets(&values, [3; 3], 0.5, true).unwrap();
        assert!(mesh.positions.iter().any(|p| p[0] > 0.8));
        assert!(mesh.positions.iter().any(|p| p[0] < 0.2));
        assert!(mesh.indices.chunks_exact(3).all(|tri| {
            let a = mesh.positions[tri[0] as usize];
            tri.iter()
                .all(|&i| (0..3).all(|k| (mesh.positions[i as usize][k] - a[k]).abs() <= 0.34))
        }));
    }

    #[test]
    fn periodic_planes_cover_the_entire_cell_where_they_cross_the_box() {
        for axis in 0..3 {
            let dims = [7, 6, 5];
            let values: Vec<_> = (0..210)
                .map(|i| {
                    let p = [i % 7, (i / 7) % 6, i / 42];
                    if p[axis] == 0 {
                        1.0
                    } else {
                        0.0
                    }
                })
                .collect();
            let mesh = surface_nets(&values, dims, 0.45, true).unwrap();
            let [u, v] = [(axis + 1) % 3, (axis + 2) % 3];
            assert!(mesh
                .positions
                .iter()
                .flatten()
                .all(|c| (0.0..=1.0).contains(c)));
            let mut area = [0.0; 2];
            for tri in mesh.indices.chunks_exact(3) {
                let [a, b, c] = [tri[0], tri[1], tri[2]].map(|i| mesh.positions[i as usize]);
                let cross = (b[u] - a[u]) * (c[v] - a[v]) - (b[v] - a[v]) * (c[u] - a[u]);
                let image = usize::from(a[axis] > 0.5);
                assert!(tri
                    .iter()
                    .all(|&i| (mesh.positions[i as usize][axis] - a[axis]).abs() < 1e-6));
                area[image] += cross * 0.5;
            }
            assert!((area[0] - 1.0).abs() < 1e-5, "{area:?}");
            assert!((area[1] + 1.0).abs() < 1e-5, "{area:?}");
        }
    }

    #[test]
    fn rejects_invalid_inputs_and_handles_uniform_large_finite_values() {
        assert!(surface_nets(&[0.0; 8], [2, 2, usize::MAX], 0., false).is_err());
        assert!(surface_nets(&[f32::NAN; 8], [2; 3], 0., false).is_err());
        assert!(surface_nets(&[0.0; 8], [2; 3], f32::INFINITY, false).is_err());
        assert!(surface_nets(&[f32::MAX; 8], [2; 3], 0., false)
            .unwrap()
            .indices
            .is_empty());
        let data = [
            -f32::MAX,
            f32::MAX,
            -f32::MAX,
            f32::MAX,
            -f32::MAX,
            f32::MAX,
            -f32::MAX,
            f32::MAX,
        ];
        assert_eq!(
            surface_nets(&data, [2; 3], 0., false).unwrap().positions,
            vec![[0.5; 3]]
        );
    }
}
