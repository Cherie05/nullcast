use crate::dsl::{BiomeConfig, BiomeKind, CsgOp, SceneSpec, Shape};
use crate::math::{Aabb, Vec3};
use crate::sdf::{
    apply_csg, apply_csg_color, color_hit_for_biome, eval_biome, AnimTime, ColorSdfHit,
    CompiledPrim, SdfHit,
};

/// Contiguous pre-order BVH node:
/// - Internal node (`count == 0`): left child is `node_idx + 1`, right child is `second`.
/// - Leaf node (`count > 0`): primitives `prims[second .. second + count]`.
#[derive(Debug, Clone, Copy)]
pub struct BvhNode {
    pub aabb: Aabb,
    pub second: u32,
    pub count: u32,
}

#[derive(Debug, Clone, Copy)]
struct BvhItem {
    prim: CompiledPrim,
    aabb: Aabb,
    centroid: Vec3,
    orig_idx: u32,
}

/// Flat contiguous pre-order BVH over bounded `Union` primitives.
#[derive(Debug, Clone, Default)]
pub struct FlatBvh {
    pub nodes: Vec<BvhNode>,
    prims: Vec<(CompiledPrim, u32)>,
}

impl FlatBvh {
    pub fn build(input: &[CompiledPrim]) -> Self {
        let mut items: Vec<BvhItem> = input
            .iter()
            .enumerate()
            .filter_map(|(i, prim)| {
                let aabb = prim.world_aabb()?;
                Some(BvhItem {
                    prim: *prim,
                    aabb,
                    centroid: aabb.centroid(),
                    orig_idx: i as u32,
                })
            })
            .collect();

        if items.is_empty() {
            return Self::default();
        }

        let mut nodes = Vec::with_capacity(items.len() * 2);
        Self::build_recursive(&mut items, 0, &mut nodes, 0);
        let prims = items.into_iter().map(|it| (it.prim, it.orig_idx)).collect();
        Self { nodes, prims }
    }

    fn build_recursive(
        items: &mut [BvhItem],
        base_offset: u32,
        nodes: &mut Vec<BvhNode>,
        depth: u32,
    ) {
        let mut node_aabb = Aabb::EMPTY;
        let mut centroid_aabb = Aabb::EMPTY;
        for it in items.iter() {
            node_aabb = node_aabb.union(it.aabb);
            centroid_aabb.min = centroid_aabb.min.min(it.centroid);
            centroid_aabb.max = centroid_aabb.max.max(it.centroid);
        }

        if items.len() <= 4 || depth >= 48 {
            nodes.push(BvhNode {
                aabb: node_aabb,
                second: base_offset,
                count: items.len() as u32,
            });
            return;
        }

        let axis = centroid_aabb.longest_axis();
        let c_min = centroid_aabb.min.component(axis);
        let c_max = centroid_aabb.max.component(axis);
        if (c_max - c_min) <= 1e-6 {
            nodes.push(BvhNode {
                aabb: node_aabb,
                second: base_offset,
                count: items.len() as u32,
            });
            return;
        }

        let mid = 0.5 * (c_min + c_max);
        let mut split_idx = Self::partition_by_axis(items, axis, mid);
        if split_idx == 0 || split_idx == items.len() {
            items.sort_by(|a, b| {
                a.centroid
                    .component(axis)
                    .total_cmp(&b.centroid.component(axis))
            });
            split_idx = items.len() / 2;
        }

        let parent_idx = nodes.len();
        nodes.push(BvhNode {
            aabb: node_aabb,
            second: 0,
            count: 0,
        });

        let (left_slice, right_slice) = items.split_at_mut(split_idx);
        // Pre-order: left child sits immediately at parent_idx + 1.
        Self::build_recursive(left_slice, base_offset, nodes, depth + 1);
        let right_node_idx = nodes.len() as u32;
        nodes[parent_idx].second = right_node_idx;
        Self::build_recursive(
            right_slice,
            base_offset + split_idx as u32,
            nodes,
            depth + 1,
        );
    }

    fn partition_by_axis(items: &mut [BvhItem], axis: usize, pivot: f32) -> usize {
        let mut left = 0;
        let mut right = items.len();
        while left < right {
            if items[left].centroid.component(axis) < pivot {
                left += 1;
            } else {
                right -= 1;
                items.swap(left, right);
            }
        }
        left
    }

    #[inline]
    fn can_prune(dist_sq: f32, best_dist: f32) -> bool {
        if best_dist > 0.0 {
            dist_sq > best_dist * best_dist
        } else {
            dist_sq > 0.0
        }
    }

    /// Exact minimum-distance SDF query across all bounded primitives in the BVH.
    /// Zero heap allocations; tracks tie-break order identically to sequential evaluation.
    /// Find the closest bounded `Union` primitive in this BVH (shared core for 1-bit & color).
    fn query_hit<'a>(&'a self, p: Vec3, initial_dist: f32) -> (f32, Option<&'a CompiledPrim>) {
        if self.nodes.is_empty() {
            return (initial_dist, None);
        }

        let mut best_dist = initial_dist;
        let mut best_prim: Option<&'a CompiledPrim> = None;
        let mut best_orig_idx = u32::MAX;
        let root_d_sq = self.nodes[0].aabb.dist_sq_to_point(p);
        if Self::can_prune(root_d_sq, best_dist) {
            return (best_dist, None);
        }

        let mut stack = [0usize; 64];
        let mut sp = 1usize;
        stack[0] = 0;

        while sp > 0 {
            sp -= 1;
            let idx = stack[sp];
            let node = self.nodes[idx];

            if Self::can_prune(node.aabb.dist_sq_to_point(p), best_dist) {
                continue;
            }

            if node.count > 0 {
                let start = node.second as usize;
                let end = start + node.count as usize;
                for (prim, orig_idx) in &self.prims[start..end] {
                    let d = prim.eval_dist(p);
                    if d < best_dist || (d == best_dist && *orig_idx < best_orig_idx) {
                        best_dist = d;
                        best_prim = Some(prim);
                        best_orig_idx = *orig_idx;
                    }
                }
            } else {
                let left = idx + 1;
                let right = node.second as usize;
                let dl = self.nodes[left].aabb.dist_sq_to_point(p);
                let dr = self.nodes[right].aabb.dist_sq_to_point(p);

                let visit_l = !Self::can_prune(dl, best_dist);
                let visit_r = !Self::can_prune(dr, best_dist);

                if visit_l && visit_r {
                    // Push farther child first so nearer child is popped first.
                    if dl <= dr {
                        stack[sp] = right;
                        stack[sp + 1] = left;
                    } else {
                        stack[sp] = left;
                        stack[sp + 1] = right;
                    }
                    sp += 2;
                } else if visit_l {
                    stack[sp] = left;
                    sp += 1;
                } else if visit_r {
                    stack[sp] = right;
                    sp += 1;
                }
            }
        }

        (best_dist, best_prim)
    }

    pub fn query(&self, p: Vec3, initial: SdfHit) -> SdfHit {
        let (dist, prim) = self.query_hit(p, initial.dist);
        match prim {
            Some(pr) => SdfHit {
                dist,
                albedo: pr.albedo,
            },
            None => initial,
        }
    }

    pub fn query_color(&self, p: Vec3, initial: ColorSdfHit) -> ColorSdfHit {
        let (dist, prim) = self.query_hit(p, initial.dist);
        match prim {
            Some(pr) => ColorSdfHit::from_prim(dist, pr),
            None => initial,
        }
    }
}

/// Analytical ray-cell stepping bound for infinite domain-repeated fields.
/// Returns the minimum positive ray distance `t_step` to exit the current 2D XZ grid cell
/// (plus a small safety epsilon), allowing rays traversing empty cells to advance cleanly.
#[inline]
pub fn analytical_xz_cell_exit(p: Vec3, dir: Vec3, cell_size: f32) -> f32 {
    if cell_size <= 0.0 {
        return 1e6;
    }
    let tx = if dir.x > 1e-6 {
        let next_x = ((p.x / cell_size).floor() + 1.0) * cell_size;
        (next_x - p.x).max(0.0) / dir.x
    } else if dir.x < -1e-6 {
        let next_x = ((p.x / cell_size).ceil() - 1.0) * cell_size;
        (next_x - p.x).min(0.0) / dir.x
    } else {
        1e6
    };
    let tz = if dir.z > 1e-6 {
        let next_z = ((p.z / cell_size).floor() + 1.0) * cell_size;
        (next_z - p.z).max(0.0) / dir.z
    } else if dir.z < -1e-6 {
        let next_z = ((p.z / cell_size).ceil() - 1.0) * cell_size;
        (next_z - p.z).min(0.0) / dir.z
    } else {
        1e6
    };
    tx.min(tz).max(1e-4)
}

/// Combined scene acceleration structure:
/// - `bvh`: Flat pre-order BVH for bounded `Union` primitives.
/// - `unbounded_pre`: Infinite `Plane` / `repeat` primitives with `Union` op (bypass BVH).
/// - `csg_tail`: Ordered non-`Union` CSG ops and any primitives declared after them.
/// - `biome`: Procedural infinite domain-repeated biome field (bypasses BVH).
#[derive(Debug, Clone)]
pub struct SceneAccel {
    pub bvh: FlatBvh,
    pub unbounded_pre: Vec<CompiledPrim>,
    pub csg_tail: Vec<CompiledPrim>,
    pub biome: BiomeConfig,
    pub material_names: Vec<String>,
}

impl SceneAccel {
    pub fn compile(spec: &SceneSpec) -> Self {
        let mut bounded_pre = Vec::new();
        let mut unbounded_pre = Vec::new();
        let mut csg_tail = Vec::new();
        let mut material_names: Vec<String> = Vec::new();
        let mut seen_non_union = false;

        for p in &spec.primitives {
            let mat_id = if let Some(ref name) = p.material {
                if let Some(pos) = material_names.iter().position(|n| n == name) {
                    pos.min(u16::MAX as usize - 1) as u16
                } else if material_names.len() < (u16::MAX as usize) {
                    let id = material_names.len() as u16;
                    material_names.push(name.clone());
                    id
                } else {
                    u16::MAX
                }
            } else {
                u16::MAX
            };
            let compiled = CompiledPrim::compile_with_material(p, mat_id);
            if !seen_non_union && matches!(compiled.op, CsgOp::Union) {
                if compiled.is_bounded() {
                    bounded_pre.push(compiled);
                } else {
                    unbounded_pre.push(compiled);
                }
            } else {
                seen_non_union = true;
                csg_tail.push(compiled);
            }
        }

        Self {
            bvh: FlatBvh::build(&bounded_pre),
            unbounded_pre,
            csg_tail,
            biome: spec.biome.clone(),
            material_names,
        }
    }

    #[inline]
    pub fn eval(&self, p: Vec3, anim: AnimTime) -> SdfHit {
        self.eval_filtered(p, anim, false)
    }

    #[inline]
    pub fn eval_filtered(&self, p: Vec3, anim: AnimTime, skip_water: bool) -> SdfHit {
        let mut acc = self.bvh.query(p, SdfHit::FAR);

        for prim in &self.unbounded_pre {
            if skip_water && matches!(prim.shape, Shape::WaterPlane { .. }) {
                continue;
            }
            let d = prim.eval_dist(p);
            if d < acc.dist {
                acc.dist = d;
                acc.albedo = prim.albedo;
            }
        }

        for prim in &self.csg_tail {
            if skip_water && matches!(prim.shape, Shape::WaterPlane { .. }) {
                continue;
            }
            let d = prim.eval_dist(p);
            acc = apply_csg(acc, d, prim.albedo, prim.op);
        }

        if self.biome.kind != BiomeKind::None {
            let b_hit = eval_biome(&self.biome, p, anim);
            if b_hit.dist < acc.dist {
                acc = b_hit;
            }
        }

        acc
    }

    /// Evaluate full RGB/emissive material properties at a raymarch surface point `p`.
    pub fn eval_color(&self, p: Vec3, anim: AnimTime) -> ColorSdfHit {
        self.eval_color_filtered(p, anim, false)
    }

    pub fn eval_color_filtered(&self, p: Vec3, anim: AnimTime, skip_water: bool) -> ColorSdfHit {
        let mut acc = self.bvh.query_color(p, ColorSdfHit::FAR);

        for prim in &self.unbounded_pre {
            if skip_water && matches!(prim.shape, Shape::WaterPlane { .. }) {
                continue;
            }
            let d = prim.eval_dist(p);
            if d < acc.dist {
                acc = ColorSdfHit::from_prim(d, prim);
            }
        }

        for prim in &self.csg_tail {
            if skip_water && matches!(prim.shape, Shape::WaterPlane { .. }) {
                continue;
            }
            let d = prim.eval_dist(p);
            acc = apply_csg_color(acc, d, prim);
        }

        if self.biome.kind != BiomeKind::None {
            let b_hit = eval_biome(&self.biome, p, anim);
            if b_hit.dist < acc.dist {
                acc = color_hit_for_biome(self.biome.kind, b_hit);
            }
        }

        acc
    }

    /// Cheap vertical / cell-stepping hint for raymarching empty air above forest/monolith biomes.
    #[inline]
    pub fn ray_march_hint(&self, p: Vec3, dir: Vec3, sdf_step: f32) -> f32 {
        if self.bvh.nodes.is_empty()
            && self.unbounded_pre.is_empty()
            && self.csg_tail.is_empty()
            && dir.y >= 0.0
        {
            match self.biome.kind {
                BiomeKind::Forest | BiomeKind::Monolith
                    if p.y > self.biome.ground_y + 9.8 =>
                {
                    // Above canopy/monolith ceiling looking flat/upward: ray cannot hit terrain.
                    return 1e4;
                }
                _ => {}
            }
        }
        sdf_step
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsl::{parse_scene, PrimitiveSpec, Shape};
    use crate::math::{hash3i, hash_to_signed_f32, hash_to_unit_f32};

    fn brute_force_union(prims: &[CompiledPrim], p: Vec3) -> SdfHit {
        let mut best = SdfHit::FAR;
        for prim in prims {
            let d = prim.eval_dist(p);
            if d < best.dist {
                best.dist = d;
                best.albedo = prim.albedo;
            }
        }
        best
    }

    #[test]
    fn bvh_matches_brute_force_across_3500_points() {
        let mut prims = Vec::new();
        for i in 0..180 {
            let hx = hash3i(i, 1, 7, 101);
            let hy = hash3i(i, 2, 11, 202);
            let hz = hash3i(i, 3, 13, 303);
            let pos = Vec3::new(
                hash_to_signed_f32(hx) * 18.0,
                hash_to_signed_f32(hy) * 8.0,
                hash_to_signed_f32(hz) * 18.0,
            );
            let rot_deg = Vec3::new(
                hash_to_signed_f32(hx.rotate_left(5)) * 45.0,
                hash_to_signed_f32(hy.rotate_left(7)) * 45.0,
                hash_to_signed_f32(hz.rotate_left(9)) * 45.0,
            );
            let shape = match i % 5 {
                0 => Shape::Sphere {
                    radius: 0.4 + hash_to_unit_f32(hx) * 1.2,
                },
                1 => Shape::Box {
                    half_extents: Vec3::new(0.5, 0.9, 0.4),
                    round: 0.05,
                },
                2 => Shape::Capsule {
                    a: Vec3::new(0.0, -0.6, 0.0),
                    b: Vec3::new(0.2, 0.6, 0.0),
                    radius: 0.25,
                },
                3 => Shape::Cylinder {
                    radius: 0.45,
                    half_height: 0.8,
                },
                _ => Shape::Cone {
                    radius: 0.6,
                    height: 1.4,
                },
            };
            prims.push(CompiledPrim::compile(&PrimitiveSpec {
                shape,
                pos,
                rot_deg,
                op: CsgOp::Union,
                repeat: Vec3::ZERO,
                albedo: 0.3 + 0.7 * hash_to_unit_f32(hz),
                color: crate::color::Rgb::WHITE,
                emissive: crate::color::Rgb::BLACK,
                roughness: 0.45,
                pattern: crate::dsl::SurfacePattern::Solid,
                ..PrimitiveSpec::default()
            }));
        }

        let bvh = FlatBvh::build(&prims);
        assert!(!bvh.nodes.is_empty());
        // Verify pre-order invariant on root if internal.
        if bvh.nodes[0].count == 0 {
            assert!(bvh.nodes[0].second > 1);
        }

        // 3,600 query points covering exterior, surfaces, and deep interiors.
        for q in 0..3600 {
            let p = if q < 180 {
                // Directly inside primitive centers to test negative-distance pruning!
                prims[q as usize].pos
            } else {
                Vec3::new(
                    hash_to_signed_f32(hash3i(q, 10, 1, 999)) * 22.0,
                    hash_to_signed_f32(hash3i(q, 20, 2, 999)) * 10.0,
                    hash_to_signed_f32(hash3i(q, 30, 3, 999)) * 22.0,
                )
            };
            let bvh_hit = bvh.query(p, SdfHit::FAR);
            let brute_hit = brute_force_union(&prims, p);
            assert!(
                (bvh_hit.dist - brute_hit.dist).abs() < 1e-6,
                "BVH mismatch at q={q} p={p:?}: bvh={} brute={}",
                bvh_hit.dist,
                brute_hit.dist
            );
            assert!(
                (bvh_hit.albedo - brute_hit.albedo).abs() < 1e-6,
                "BVH albedo mismatch at q={q}"
            );
        }
    }

    #[test]
    fn scene_accel_bypasses_bvh_for_repeat_and_preserves_csg_order() {
        let src = r#"
            render { width 64 height 32 fps 30 duration 2 }
            plane { y 0.0 op union albedo 0.5 }
            box { pos 0 1 0 size 2 2 2 op union albedo 0.9 }
            sphere { pos 0 1 0 radius 0.8 op subtract albedo 0.9 }
            sphere { pos 0 2 0 radius 0.3 op union repeat 4 0 4 albedo 1.0 }
        "#;
        let spec = parse_scene(src).unwrap();
        let accel = SceneAccel::compile(&spec);
        // Box went into BVH, plane went into unbounded_pre, subtract + repeated sphere in csg_tail.
        assert_eq!(accel.bvh.prims.len(), 1);
        assert_eq!(accel.unbounded_pre.len(), 1);
        assert_eq!(accel.csg_tail.len(), 2);

        let compiled: Vec<CompiledPrim> = spec.primitives.iter().map(CompiledPrim::compile).collect();
        let anim = AnimTime {
            phase: 0.0,
            seconds: 0.0,
            looping: false,
        };
        for i in 0..400 {
            let p = Vec3::new(
                hash_to_signed_f32(hash3i(i, 1, 2, 55)) * 8.0,
                hash_to_unit_f32(hash3i(i, 3, 4, 55)) * 4.0,
                hash_to_signed_f32(hash3i(i, 5, 6, 55)) * 8.0,
            );
            let got = accel.eval(p, anim);
            let mut expected = SdfHit::FAR;
            for prim in &compiled {
                expected = apply_csg(expected, prim.eval_dist(p), prim.albedo, prim.op);
            }
            assert!((got.dist - expected.dist).abs() < 1e-6);
        }
    }
}
