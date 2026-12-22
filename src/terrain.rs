//! Terrain geometry produced directly from binary decoded 19x19 cell heights.
use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;

use wildstar_formats::area::{HeightGrid, RawArea, tile_heights};

pub fn terrain_mesh(area:&RawArea, preview:usize, layer:usize)->Result<(Mesh,Vec3),String>{
    let grid=tile_heights(area);
    terrain_mesh_from_grid(area,preview,layer,&grid)
}

/// Render a live sculpted heightfield using the original AREA metadata and masks.
pub fn terrain_mesh_from_grid(area:&RawArea, preview:usize, layer:usize,
    grid:&HeightGrid)->Result<(Mesh,Vec3),String>{
    mesh_with_border(area, preview, layer, grid, HeightBorder::read(area))
}

/// The file halo describes the original heightfield. During a stroke the
/// neighbouring tile's first interior row is the actual sample across the seam.
pub(crate) fn live_mesh(area: &RawArea, preview: usize, layer: usize, grid: &HeightGrid,
    coords: Option<wildstar_formats::zone::ZoneTileCoords>, streaming: &crate::streaming::WorldStreaming,
    edit: &crate::terrain_edit::TerrainEdit) -> Result<(Mesh, Vec3), String> {
    let mut border = HeightBorder::read(area);
    if let Some(c) = coords { border.follow(c, streaming, edit); }
    mesh_with_border(area, preview, layer, grid, border)
}

/// Whether the ground beside a tile no longer is what its file says.
pub(crate) fn border_moved(area: &RawArea, coords: wildstar_formats::zone::ZoneTileCoords,
    streaming: &crate::streaming::WorldStreaming, edit: &crate::terrain_edit::TerrainEdit) -> bool {
    let old = HeightBorder::read(area);
    let mut new = HeightBorder::read(area);
    new.follow(coords, streaming, edit);
    let moved = |a: &[Option<f32>; 257], b: &[Option<f32>; 257]| a.iter().zip(b).any(|(a, b)| match (a, b) {
        (Some(a), Some(b)) => (a - b).abs() > 0.05,
        (a, b) => a.is_some() != b.is_some(),
    });
    moved(&old.west, &new.west) || moved(&old.east, &new.east)
        || moved(&old.north, &new.north) || moved(&old.south, &new.south)
}

impl HeightBorder {
    /// Take the heights the neighbouring tiles have now.
    fn follow(&mut self, c: wildstar_formats::zone::ZoneTileCoords, streaming: &crate::streaming::WorldStreaming,
        edit: &crate::terrain_edit::TerrainEdit) {
        self.update(|dx, dz, index| {
            let other = wildstar_formats::zone::ZoneTileCoords::new(
                c.z.checked_add_signed(dz)?, c.x.checked_add_signed(dx)?);
            if Some(other) == streaming.bound_tile { return edit.vertex_height(index); }
            if let Some(space) = streaming.cross.tiles.get(&other) {
                if let Some(h) = space.edit.vertex_height(index) { return Some(h); }
            }
            let neighbour = streaming.loaded_tiles.get(&other)?.cached_heights.as_ref()?;
            neighbour.present[index].then_some(neighbour.heights[index])
        });
    }
}

fn mesh_with_border(area: &RawArea, preview: usize, layer: usize, grid: &HeightGrid,
    border: HeightBorder) -> Result<(Mesh, Vec3), String> {
    if grid.cells==0 {return Err("AREA contains no heightmap blocks".into());}
    let mut positions=Vec::with_capacity(257*257);
    let mut normals=Vec::with_capacity(257*257);
    let mut tangents=Vec::with_capacity(257*257);
    let mut colors=Vec::with_capacity(257*257);
    let mut uvs=Vec::with_capacity(257*257);
    let center_height=grid.heights[128*257+128];
    let visual_mid=if grid.present[128*257+128]{center_height}
                   else {(grid.min+grid.max)*0.5};
    for z in 0..257 {
        for x in 0..257 {
            let i=z*257+x;
            let h=grid.heights[i];
            positions.push([x as f32*2.0-256.0,h,z as f32*2.0-256.0]);
            // Full-tile UV; the baked 16x16-cell albedo atlas shares this
            // exact coordinate grid, so borders remain spatially aligned.
            uvs.push([x as f32/256.,z as f32/256.]);
            let normal = normal_at(grid, &border, x, z);
            normals.push(normal.to_array());
            // U runs along +X and V along +Z in the heightfield. The tangent
            // follows the X slope and the negative sign makes the bitangent
            // follow increasing V.
            let tangent = Vec3::new(normal.y, -normal.x, 0.0).normalize();
            tangents.push([tangent.x, tangent.y, tangent.z, -1.0]);
            let amount=if grid.max>grid.min {
                ((h-grid.min)/(grid.max-grid.min)).clamp(0.,1.)
            } else { 0.5 };
            let steep=1.0-normal.y.max(0.0);
            // Temporary vertex tint only. Native WildStar texture layers are a later step.
            let fallback=[
                (0.28+amount*0.30+steep*0.18).clamp(0.,1.),
                (0.39+amount*0.22-steep*0.11).clamp(0.,1.),
                (0.29+amount*0.18-steep*0.08).clamp(0.,1.),
                1.0
            ];
            // Debug views use REAL source IDs/maps, not guessed material paths.
            // Colour IDs are deterministic identifiers, NOT WildStar material colours.
            let cell_index=(z/16).min(15)*16+(x/16).min(15);
            let local_x=x.saturating_sub((x/16).min(15)*16);
            let local_z=z.saturating_sub((z/16).min(15)*16);
            let tone=area.cells[cell_index].as_ref().and_then(|cell|{
                match preview {
                    1=>cell.color_rgb565((local_x*4).min(64),(local_z*4).min(64))
                        .map(|v|[v[0] as f32/255.,v[1] as f32/255.,v[2] as f32/255.,1.]),
                    2=>cell.layers().map(|ids|debug_id_color(ids[layer.min(3)])),
                    3=>cell.zone_id_at((local_x*4).min(63),(local_z*4).min(63))
                        .map(debug_id_color),
                    4=>cell.normalized_weights((local_x*4).min(64),(local_z*4).min(64))
                        .or_else(||cell.authoring_weights((local_x*4).min(64),(local_z*4).min(64)))
                        .map(|weights|{
                            let heat=weights[layer.min(3)] as f32/15.;
                            [heat,0.1+0.55*(1.-heat),0.12+0.2*(1.-heat),1.]
                        }),
                    _=>None,
                }
            }).unwrap_or(fallback);
            // The genuine texture atlas already contains blended albedo;
            // neutralize vertex tint to avoid multiplying it by debug colors.
            colors.push(if preview==5{[1.,1.,1.,1.]}else{tone});
        }
    }
    let holes = hole_vertices(area);
    // A quad is cut when any of its corners carries the hole flag; `PARAWORLD_HOLE_RULE=all`
    // keeps it unless all four do (the client rule is not yet confirmed).
    let need = if std::env::var("PARAWORLD_HOLE_RULE").is_ok_and(|v| v == "all") { 4 } else { 1 };
    let mut indices=Vec::with_capacity(256*256*6);
    for z in 0..256 {
        for x in 0..256 {
            // Do not fabricate geometry for cells that are absent from the source file.
            let source_index=(z/16)*16+(x/16);
            if area.cells[source_index].as_ref().and_then(|c|c.block(0)).is_none(){
                continue;
            }
            let a=(z*257+x) as u32;
            let b=a+1;
            let c=a+257;
            let d=c+1;
            if [a,b,c,d].iter().filter(|&&v|holes[v as usize]).count()>=need {
                continue;
            }
            indices.extend_from_slice(&[a,c,b,b,c,d]);
        }
    }
    let mut mesh=Mesh::new(PrimitiveTopology::TriangleList,RenderAssetUsages::default());
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION,positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL,normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR,colors);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0,uvs);
    mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, tangents);
    mesh.insert_indices(Indices::U32(indices));
    Ok((mesh,Vec3::new(0.0,visual_mid,0.0)))
}

/// Hole flags on the 257x257 vertex grid; a shared vertex is flagged when any stored copy is.
fn hole_vertices(area: &RawArea) -> Vec<bool> {
    let mut holes = vec![false; 257 * 257];
    for cell in area.cells.iter().flatten() {
        for z in 0..17 {
            for x in 0..17 {
                if cell.hole_vertex(x, z) {
                    holes[(cell.index / 16 * 16 + z) * 257 + cell.index % 16 * 16 + x] = true;
                }
            }
        }
    }
    holes
}

/// Native height samples outside the 257x257 visible grid. The first
/// available sample wins at an adjoining cell vertex, just as in tile_heights.
struct HeightBorder {
    west: [Option<f32>; 257],
    east: [Option<f32>; 257],
    north: [Option<f32>; 257],
    south: [Option<f32>; 257],
}

impl HeightBorder {
    fn update(&mut self, sample: impl Fn(i8, i8, usize) -> Option<f32>) {
        for i in 0..257 {
            self.west[i] = sample(-1, 0, i * 257 + 255).or(self.west[i]);
            self.east[i] = sample(1, 0, i * 257 + 1).or(self.east[i]);
            self.north[i] = sample(0, -1, 255 * 257 + i).or(self.north[i]);
            self.south[i] = sample(0, 1, 257 + i).or(self.south[i]);
        }
    }

    fn read(area: &RawArea) -> Self {
        let mut border = Self { west: [None; 257], east: [None; 257],
            north: [None; 257], south: [None; 257] };
        for cell in area.cells.iter().flatten() {
            let (x, z) = (cell.index % 16, cell.index / 16);
            if x == 0 || x == 15 {
                let (samples, local_x) = if x == 0 { (&mut border.west, -1) } else { (&mut border.east, 17) };
                for local_z in 0..17 {
                    let at = &mut samples[z * 16 + local_z];
                    *at = at.or_else(|| cell.height_with_border(local_x, local_z as i32));
                }
            }
            if z == 0 || z == 15 {
                let (samples, local_z) = if z == 0 { (&mut border.north, -1) } else { (&mut border.south, 17) };
                for local_x in 0..17 {
                    let at = &mut samples[x * 16 + local_x];
                    *at = at.or_else(|| cell.height_with_border(local_x as i32, local_z));
                }
            }
        }
        border
    }
}

fn height_slope(before: Option<f32>, center: f32, after: Option<f32>) -> f32 {
    match (before, after) {
        (Some(a), Some(b)) => (b - a) / 4.0,
        (Some(a), None) => (center - a) / 2.0,
        (None, Some(b)) => (b - center) / 2.0,
        (None, None) => 0.0,
    }
}

fn normal_at(grid: &HeightGrid, border: &HeightBorder, x: usize, z: usize) -> Vec3 {
    let sample = |x: usize, z: usize| {
        let at = z * 257 + x;
        grid.present[at].then_some(grid.heights[at])
    };
    let Some(center) = sample(x, z) else { return Vec3::Y; };
    let left = if x == 0 { border.west[z] } else { sample(x - 1, z) };
    let right = if x == 256 { border.east[z] } else { sample(x + 1, z) };
    let front = if z == 0 { border.north[x] } else { sample(x, z - 1) };
    let back = if z == 256 { border.south[x] } else { sample(x, z + 1) };
    Vec3::new(-height_slope(left, center, right), 1.0, -height_slope(front, center, back)).normalize()
}


/// A legible stable hash for IDs in debug overlays; not a material lookup.
fn debug_id_color(id:u32)->[f32;4]{
    if id==0{return [0.22,0.22,0.22,1.];}
    let n=id.wrapping_mul(0x9E3779B1);
    [0.28+((n&255) as f32)/510.,
     0.28+(((n>>8)&255) as f32)/510.,
     0.28+(((n>>16)&255) as f32)/510.,1.]
}


#[cfg(test)]
mod generated_area_tests {
    use super::*;
    use bevy::mesh::VertexAttributeValues;
    use wildstar_formats::area::builder::AreaBuilder;

    #[test]
    fn edited_hills_use_live_halo_on_both_axes() {
        let area = RawArea::from_bytes(AreaBuilder::flat(0.0, 0).build().unwrap()).unwrap();
        let mut a = tile_heights(&area);
        let mut b = tile_heights(&area);
        for i in 0..257 {
            a.heights[i * 257 + 255] = 18.0;
            a.heights[255 * 257 + i] = 18.0;
            b.heights[i * 257 + 1] = 22.0;
            b.heights[257 + i] = 22.0;
        }
        let mut left = HeightBorder::read(&area);
        let mut right = HeightBorder::read(&area);
        left.update(|x,z,i| (x == 1 || z == 1).then_some(b.heights[i]));
        right.update(|x,z,i| (x == -1 || z == -1).then_some(a.heights[i]));
        assert_eq!(normal_at(&a, &left, 256, 128), normal_at(&b, &right, 0, 128));
        assert_eq!(normal_at(&a, &left, 128, 256), normal_at(&b, &right, 128, 0));
        assert_eq!(normal_at(&a, &left, 256, 128), Vec3::new(-1.0, 1.0, 0.0).normalize());
    }

    #[test]
    fn terrain_mesh_normals_match_across_both_tile_axes_and_the_corner() {
        let flat = AreaBuilder::flat(0.0, 0).build().unwrap();
        let bake = |offset_x: i32, offset_z: i32| {
            let mut area = RawArea::from_bytes(flat.clone()).unwrap();
            for cell in area.cells.iter_mut().flatten() {
                let x = offset_x + (cell.index % 16 * 16) as i32 - 256;
                let z = offset_z + (cell.index / 16 * 16) as i32 - 256;
                let raw = cell.blocks[0].as_mut().unwrap();
                for (i, dst) in raw.chunks_exact_mut(2).enumerate() {
                    let dx = x + (i % 19) as i32 - 1;
                    let dz = z + (i / 19) as i32 - 1;
                    let value = 16384 + 24 * dx + 80 * dx.abs() + 16 * dz + 55 * dz.abs();
                    dst.copy_from_slice(&(value as u16).to_le_bytes());
                }
            }
            let (mesh, _) = terrain_mesh(&area, 5, 0).unwrap();
            let Some(VertexAttributeValues::Float32x3(normals)) = mesh.attribute(Mesh::ATTRIBUTE_NORMAL) else {
                panic!("terrain mesh has no normals");
            };
            normals.clone()
        };
        let northwest = bake(0, 0);
        let northeast = bake(256, 0);
        let southwest = bake(0, 256);
        let southeast = bake(256, 256);
        for i in 0..257 {
            assert_eq!(northwest[i * 257 + 256], northeast[i * 257]);
            assert_eq!(northwest[256 * 257 + i], southwest[i]);
        }
        assert_eq!(northwest[257 * 257 - 1], southeast[0]);
        assert_eq!(southeast[0], Vec3::new(-1.5, 1.0, -1.0).normalize().to_array());
    }

    #[test]
    fn flat_new_area_produces_a_visible_terrain_mesh() {
        let raw=AreaBuilder::flat(0.0,0).build().unwrap();
        let area=RawArea::from_bytes(raw).unwrap();
        let (mesh,focus)=terrain_mesh(&area,0,0).unwrap();
        assert!(mesh.attribute(Mesh::ATTRIBUTE_POSITION).is_some());
        assert!(mesh.indices().is_some());
        assert_eq!(focus.y,0.0);
        let Some(VertexAttributeValues::Float32x4(tangents)) = mesh.attribute(Mesh::ATTRIBUTE_TANGENT) else {
            panic!("terrain mesh has no tangent frame");
        };
        assert_eq!(tangents[128 * 257 + 128], [1.0, 0.0, 0.0, -1.0]);
    }
}
