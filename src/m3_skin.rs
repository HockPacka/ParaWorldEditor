//! Shared CPU evaluation of the native M3 bone palette.

use wildstar_formats::m3;

pub(super) fn sky_clip(model: &m3::M3Model) -> Option<&m3::M3Clip> {
    model
        .clips
        .iter()
        .find(|clip| clip.anim_id == 150 && clip.variant == 0)
        .or_else(|| model.clips.iter().find(|clip| clip.anim_id == 150))
        .or_else(|| model.clips.first())
}

pub(super) fn has_bone_motion(model: &m3::M3Model) -> bool {
    !model.bone_map.is_empty()
        && model.bones.iter().any(|bone| {
            bone.tracks
                .iter()
                .step_by(2)
                .any(|track| track.values.windows(2).any(|keys| keys[0] != keys[1]))
        })
}

pub(super) fn skin_positions(
    model: &m3::M3Model,
    matrices: &[[f32; 16]],
    sources: &[(u32, u16)],
) -> Vec<[f32; 3]> {
    sources
        .iter()
        .map(|&(index, palette)| {
            skin_position(model, matrices, palette, &model.vertices[index as usize])
        })
        .collect()
}

#[derive(Clone, Copy)]
struct BonePose {
    scale: [f32; 4],
    rotation: [f32; 4],
    matrix: [f32; 16],
}

impl BonePose {
    fn identity() -> Self {
        Self {
            scale: [1.0, 1.0, 1.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            matrix: [
                1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
            ],
        }
    }
}

fn matrix_multiply(a: [f32; 16], b: [f32; 16]) -> [f32; 16] {
    let mut out = [0.0; 16];
    for row in 0..4 {
        for column in 0..4 {
            out[row * 4 + column] = (0..4)
                .map(|index| a[row * 4 + index] * b[index * 4 + column])
                .sum();
        }
    }
    out
}

fn transform_source_point(position: [f32; 3], matrix: [f32; 16]) -> [f32; 3] {
    let [x, y, z] = position;
    [
        x * matrix[0] + y * matrix[4] + z * matrix[8] + matrix[12],
        x * matrix[1] + y * matrix[5] + z * matrix[9] + matrix[13],
        x * matrix[2] + y * matrix[6] + z * matrix[10] + matrix[14],
    ]
}

fn quaternion_multiply(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let [ax, ay, az, aw] = a;
    let [bx, by, bz, bw] = b;
    [
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    ]
}

fn compose_bone(scale: [f32; 4], q: [f32; 4], translation: [f32; 4]) -> [f32; 16] {
    let [x, y, z, w] = q;
    [
        scale[0] * (1.0 - 2.0 * (y * y + z * z)),
        scale[0] * 2.0 * (x * y + z * w),
        scale[0] * 2.0 * (x * z - y * w),
        0.0,
        scale[1] * 2.0 * (x * y - z * w),
        scale[1] * (1.0 - 2.0 * (x * x + z * z)),
        scale[1] * 2.0 * (y * z + x * w),
        0.0,
        scale[2] * 2.0 * (x * z + y * w),
        scale[2] * 2.0 * (y * z - x * w),
        scale[2] * (1.0 - 2.0 * (x * x + y * y)),
        0.0,
        translation[0],
        translation[1],
        translation[2],
        1.0,
    ]
}

/// Native evaluator order: inherited scale, track-2 compensation, parent rotation,
/// then translation transformed by the parent's world matrix.
fn evaluate_bone(
    model: &m3::M3Model,
    time_ms: u32,
    index: usize,
    poses: &mut [Option<BonePose>],
    visiting: &mut [bool],
) -> BonePose {
    if let Some(pose) = poses.get(index).copied().flatten() {
        return pose;
    }
    if index >= model.bones.len() || visiting[index] {
        return BonePose::identity();
    }
    visiting[index] = true;
    let (parent, flags) = {
        let bone = &model.bones[index];
        (bone.parent, bone.flags)
    };
    let parent_pose = if flags & 0x70 == 0x70 {
        None
    } else {
        usize::try_from(parent)
            .ok()
            .filter(|&parent| parent < model.bones.len() && parent != index)
            .map(|parent| evaluate_bone(model, time_ms, parent, poses, visiting))
    };

    let sampled_scale = model.sample_bone_track(index, 0, time_ms);
    let mut scale = match (sampled_scale, parent_pose) {
        (Some(mut value), Some(parent)) if flags & 0x10 == 0 => {
            for axis in 0..4 {
                value[axis] *= parent.scale[axis];
            }
            value
        }
        (Some(value), _) => value,
        (None, Some(parent)) if flags & 0x10 == 0 => parent.scale,
        (None, _) => [1.0, 1.0, 1.0, 0.0],
    };
    if let Some(compensation) = model.sample_bone_track(index, 2, time_ms) {
        for axis in 0..4 {
            if compensation[axis].abs() > 1e-8 {
                scale[axis] /= compensation[axis];
            }
        }
    }

    let sampled_rotation = model.sample_bone_track(index, 4, time_ms);
    let rotation = match (sampled_rotation, parent_pose) {
        (Some(value), Some(parent)) if flags & 0x20 == 0 => {
            quaternion_multiply(parent.rotation, value)
        }
        (Some(value), _) => value,
        (None, Some(parent)) if flags & 0x20 == 0 => parent.rotation,
        (None, _) => [0.0, 0.0, 0.0, 1.0],
    };

    let sampled_translation = model.sample_bone_track(index, 6, time_ms);
    let mut translation = sampled_translation.unwrap_or([0.0; 4]);
    if let Some(parent) = parent_pose.filter(|_| flags & 0x40 == 0) {
        let world = transform_source_point(
            [translation[0], translation[1], translation[2]],
            parent.matrix,
        );
        translation[..3].copy_from_slice(&world);
    }
    let pose = BonePose {
        scale,
        rotation,
        matrix: compose_bone(scale, rotation, translation),
    };
    visiting[index] = false;
    poses[index] = Some(pose);
    pose
}

/// The client uploads inverse_bind * runtime_world to the M3 palette.
pub(super) fn skin_matrices(model: &m3::M3Model, time_ms: u32) -> Vec<[f32; 16]> {
    let mut poses = vec![None; model.bones.len()];
    let mut visiting = vec![false; model.bones.len()];
    (0..model.bones.len())
        .map(|index| {
            let pose = evaluate_bone(model, time_ms, index, &mut poses, &mut visiting);
            matrix_multiply(model.bones[index].inverse_bind, pose.matrix)
        })
        .collect()
}

/// Vertex normals follow the same weighted palette, without its translation.
pub(super) fn skin_normals(
    model: &m3::M3Model,
    matrices: &[[f32; 16]],
    sources: &[(u32, u16)],
) -> Vec<[f32; 3]> {
    let linear: Vec<[f32; 16]> = matrices.iter().map(|matrix| {
        let mut matrix = *matrix;
        matrix[12..15].fill(0.0);
        matrix
    }).collect();
    sources
        .iter()
        .map(|&(index, palette)| {
            let mut vertex = model.vertices[index as usize].clone();
            vertex.pos = vertex.normal;
            let [x, y, z] = skin_position(model, &linear, palette, &vertex);
            let length = (x * x + y * y + z * z).sqrt();
            if length > 1e-6 { [x / length, y / length, z / length] } else { vertex.normal }
        })
        .collect()
}

pub(super) fn skin_position(
    model: &m3::M3Model,
    skin_matrices: &[[f32; 16]],
    bone_start: u16,
    vertex: &m3::M3Vertex,
) -> [f32; 3] {
    if skin_matrices.is_empty() || model.bone_map.is_empty() {
        return vertex.pos;
    }
    let has_weights = vertex.bone_weight.iter().any(|&weight| weight != 0);
    let mut position = [0.0; 3];
    let mut any = false;
    for influence in 0..4 {
        let weight = if has_weights {
            vertex.bone_weight[influence]
        } else if influence == 0 {
            255
        } else {
            0
        };
        if weight == 0 {
            continue;
        }
        let palette = bone_start as usize + vertex.bone_idx[influence] as usize;
        let Some(&bone) = model.bone_map.get(palette) else {
            continue;
        };
        let Some(&matrix) = skin_matrices.get(bone as usize) else {
            continue;
        };
        if matrix.iter().any(|value| !value.is_finite()) {
            continue;
        }
        let transformed = transform_source_point(vertex.pos, matrix);
        let weight = f32::from(weight) / 255.0;
        for axis in 0..3 {
            position[axis] += transformed[axis] * weight;
        }
        any = true;
    }
    if any { position } else { vertex.pos }
}
