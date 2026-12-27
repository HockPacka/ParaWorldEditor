//! Native WildStar terrain macro-color editing (bit 3 RGB565 + bit 13 BC2).
//! Only the RGB attribute is edited; all existing BC2 alpha nibbles are kept
//! byte-for-byte. Never fabricate or alter unknown alpha semantics.
use super::{RawArea,AreaCell};
use super::texture_write::bc1_encode;
use std::collections::{BTreeSet,BTreeMap};

pub const COLOR_SIDE:usize=64;
pub const COLOR_BYTES:usize=COLOR_SIDE*COLOR_SIDE*4;
const SOURCE_SIDE:usize=65;
const BLOCK_SIDE:usize=17;

#[derive(Debug,Clone)]
pub struct ColorCellEdit{
    pub index:usize,
    /// 64x64 RGBA8 colors in cell-local row-major order.
    pub before:Vec<u8>,
    pub after:Vec<u8>,
}

pub(super) fn encode_rgb565(rgb:&[u8])->u16{
    let r=(rgb[0] as u32*31+127)/255;
    let g=(rgb[1] as u32*63+127)/255;
    let b=(rgb[2] as u32*31+127)/255;
    ((r<<11)|(g<<5)|b) as u16
}
fn modified_rgb(before:&[u8],after:&[u8],pixel:usize)->bool{
    let off=pixel*4;
    before[off..off+3]!=after[off..off+3]
}
fn patches_for_cell(cell:&AreaCell,edit:&ColorCellEdit)
    ->Result<Vec<(usize,Vec<u8>)>,String>
{
    if edit.before.len()!=COLOR_BYTES||edit.after.len()!=COLOR_BYTES {
        return Err("AREA color edit requires 64x64 RGBA8 source and target".into());
    }
    for (old,new) in edit.before.chunks_exact(4).zip(edit.after.chunks_exact(4)){
        if old[3]!=new[3] {
            return Err("AREA color export cannot change unverified alpha attributes".into());
        }
    }
    let changes=(0..COLOR_SIDE*COLOR_SIDE).filter(|&pixel|
        modified_rgb(&edit.before,&edit.after,pixel)).collect::<Vec<_>>();
    if changes.is_empty(){return Ok(Vec::new());}
    let bit3=cell.block(3);
    let bit13=cell.block(13);
    if bit3.is_none()&&bit13.is_none(){
        return Err(format!("AREA cell {} has no supported RGB color blocks (3/13)",cell.index));
    }
    let mut patches=Vec::new();
    if let Some(raw)=bit3 {
        if raw.len()!=SOURCE_SIDE*SOURCE_SIDE*2{
            return Err("AREA RGB565 source block has wrong length".into());
        }
        let mut rgb=raw.to_vec();
        for &pixel in &changes{
            let x=pixel%COLOR_SIDE;
            let z=pixel/COLOR_SIDE;
            let src=pixel*4;
            let off=(z*SOURCE_SIDE+x)*2;
            rgb[off..off+2].copy_from_slice(&encode_rgb565(&edit.after[src..src+3]).to_le_bytes());
        }
        patches.push((3,rgb));
    }
    if let Some(raw)=bit13 {
        if raw.len()!=BLOCK_SIDE*BLOCK_SIDE*16{
            return Err("AREA BC2 source block has wrong length".into());
        }
        let mut bc2=raw.to_vec();
        let changed_samples=changes.into_iter().collect::<BTreeSet<_>>();
        let mut blocks=BTreeSet::new();
        for &pixel in &changed_samples{
            let x=pixel%COLOR_SIDE;
            let z=pixel/COLOR_SIDE;
            blocks.insert((z/4)*BLOCK_SIDE+x/4);
        }
        for block in blocks {
            let bx=block%BLOCK_SIDE;
            let bz=block/BLOCK_SIDE;
            let mut colors=[[0u8;3];16];
            for z in 0..4{
                for x in 0..4{
                    let sx=bx*4+x;
                    let sz=bz*4+z;
                    let pixel=sz*COLOR_SIDE+sx;
                    colors[z*4+x]=if changed_samples.contains(&pixel){
                        let off=pixel*4;
                        [edit.after[off],edit.after[off+1],edit.after[off+2]]
                    }else{
                        // Bit 3 RGB565 can have different original RGB from Bit 13
                        // BC2. Never recolor every untouched BC2 pixel with the
                        // Bit 3 preview merely because one pixel was edited.
                        cell.color_bc2(sx,sz).ok_or("AREA: BC2 original pixel unreadable")?
                    };
                }
            }
            let offset=block*16;
            // BC2's 8-byte alpha payload is not RGB: it must be retained.
            bc2[offset+8..offset+16].copy_from_slice(&bc1_encode(colors));
        }
        patches.push((13,bc2));
    }
    Ok(patches)
}
/// Produce byte-exact-size native block changes. Unknown block payloads remain
/// untouched via RawArea::with_cell_block_changes.
pub fn plan_color_edits(area:&RawArea,edits:&[ColorCellEdit])
    ->Result<Vec<(usize,usize,Vec<u8>)>,String>
{
    // A 65x65 raster includes a duplicate sample at x=64 / z=64. These
    // trailing samples belong to the next cell's first column/row. Patches
    // therefore propagate LEFT, UP and UP-LEFT from edited x=0/z=0 samples.
    // At the far rim of the tile there is no next cell: the extra sample
    // follows the texel beside it, as the texture weights do.
    let mut patches=BTreeMap::<(usize,usize),Vec<u8>>::new();
    let mut seen=BTreeSet::new();
    let mut ghost=BTreeMap::<usize,BTreeMap<(usize,usize),[u8;3]>>::new();
    for edit in edits{
        if !seen.insert(edit.index){return Err("Duplicate AREA color cell edit".into());}
        let cell=area.cells.get(edit.index).and_then(Option::as_ref)
            .ok_or("Color edit targets a missing AREA cell")?;
        for (bit,bytes) in patches_for_cell(cell,edit)?{
            patches.insert((edit.index,bit),bytes);
        }
        if edit.before.len()!=COLOR_BYTES || edit.after.len()!=COLOR_BYTES{
            return Err("AREA color edit requires 64x64 RGBA8 source and target".into());
        }
        let cx=edit.index%16;
        let cz=edit.index/16;
        for z in 0..COLOR_SIDE{
            for x in 0..COLOR_SIDE{
                let pixel=z*COLOR_SIDE+x;
                if !modified_rgb(&edit.before,&edit.after,pixel){continue;}
                let far_x=cx==15 && x==COLOR_SIDE-1;
                let far_z=cz==15 && z==COLOR_SIDE-1;
                if x!=0 && z!=0 && !far_x && !far_z{continue;}
                let p=&edit.after[pixel*4..pixel*4+3];
                let rgb=[p[0],p[1],p[2]];
                if x==0 && cx>0 {
                    ghost.entry(edit.index-1).or_default().insert((64,z),rgb);
                }
                if z==0 && cz>0 {
                    ghost.entry(edit.index-16).or_default().insert((x,64),rgb);
                }
                if x==0 && z==0 && cx>0 && cz>0 {
                    ghost.entry(edit.index-17).or_default().insert((64,64),rgb);
                }
                if far_x {
                    ghost.entry(edit.index).or_default().insert((64,z),rgb);
                    if z==0 && cz>0 {
                        ghost.entry(edit.index-16).or_default().insert((64,64),rgb);
                    }
                }
                if far_z {
                    ghost.entry(edit.index).or_default().insert((x,64),rgb);
                    if x==0 && cx>0 {
                        ghost.entry(edit.index-1).or_default().insert((64,64),rgb);
                    }
                }
                if far_x && far_z {
                    ghost.entry(edit.index).or_default().insert((64,64),rgb);
                }
            }
        }
    }
    for (index,samples) in ghost {
        let cell=area.cells.get(index).and_then(Option::as_ref)
            .ok_or_else(||format!("Color seam targets missing AREA cell {index}"))?;
        if let Some(original)=cell.block(3){
            let mut raw=patches.remove(&(index,3)).unwrap_or_else(||original.to_vec());
            for (&(x,z),rgb) in &samples{
                let offset=(z*SOURCE_SIDE+x)*2;
                raw[offset..offset+2].copy_from_slice(&encode_rgb565(rgb).to_le_bytes());
            }
            patches.insert((index,3),raw);
        }
        if let Some(original)=cell.block(13){
            let mut compressed=patches.remove(&(index,13))
                .unwrap_or_else(||original.to_vec());
            let blocks=samples.keys().map(|&(x,z)|{
                (z/4)*BLOCK_SIDE+x/4
            }).collect::<BTreeSet<_>>();
            for block in blocks{
                let bx=block%BLOCK_SIDE;
                let bz=block/BLOCK_SIDE;
                let mut colors=[[0u8;3];16];
                for dy in 0..4{
                    for dx in 0..4{
                        let x=bx*4+dx;
                        let z=bz*4+dy;
                        // Texels past the raster repeat its last one. The old colour there
                        // would cost the new one precision.
                        colors[dy*4+dx]=samples.get(&(x.min(64),z.min(64))).copied()
                            .or_else(||cell.color_bc2(x.min(64),z.min(64)))
                            .ok_or("Color seam: BC2 sample unavailable")?;
                    }
                }
                // Change RGB only. The BC2 alpha nibbles are not understood
                // and must stay exactly as they were in the source bytes.
                compressed[block*16+8..block*16+16]
                    .copy_from_slice(&bc1_encode(colors));
            }
            patches.insert((index,13),compressed);
        }
        if cell.block(3).is_none() && cell.block(13).is_none(){
            return Err(format!("Color seam cell {index} has no native color blocks"));
        }
    }
    Ok(patches.into_iter().map(|((cell,bit),bytes)|(cell,bit,bytes)).collect())
}

#[cfg(test)]
mod tests{
    use super::*;
    use super::super::{RawChunk};
    use flate2::{Compression,write::ZlibEncoder};
    use std::io::Write;

    #[test]
    fn rgb565_encoder_quantizes_primary_colors(){
        assert_eq!(encode_rgb565(&[255,0,0]),0xf800);
        assert_eq!(encode_rgb565(&[0,255,0]),0x07e0);
        assert_eq!(encode_rgb565(&[0,0,255]),0x001f);
    }
    #[test]
    fn color_writer_preserves_bc2_alpha_and_untouched_regions(){
        let mut blocks=vec![None;32];
        blocks[3]=Some(vec![0;SOURCE_SIDE*SOURCE_SIDE*2]);
        let mut bc2=vec![0;BLOCK_SIDE*BLOCK_SIDE*16];
        for b in bc2.chunks_exact_mut(16){
            b[..8].copy_from_slice(&[0,1,2,3,4,5,6,7]);
        }
        blocks[13]=Some(bc2.clone());
        let cell=AreaCell{index:0,flags:(1<<3)|(1<<13),
            blocks,subchunks:Vec::new()};
        let before=vec![0u8;COLOR_BYTES];
        let mut after=before.clone();
        after[0..3].copy_from_slice(&[255,0,0]);
        let patches=patches_for_cell(&cell,&ColorCellEdit{index:0,before,after}).unwrap();
        assert_eq!(patches.len(),2);
        assert_eq!(&patches[0].1[..2],&[0x00,0xf8]);
        assert_eq!(&patches[0].1[2..],&vec![0;SOURCE_SIDE*SOURCE_SIDE*2-2]);
        let encoded=&patches[1].1;
        for (i,block) in encoded.chunks_exact(16).enumerate(){
            assert_eq!(&block[..8],&[0,1,2,3,4,5,6,7]);
            if i!=0{assert_eq!(&block[8..],&[0;8]);}
        }
    }
    fn populated_cell(index:usize)->AreaCell{
        let mut blocks=vec![None;32];
        let mut raw=vec![0u8;SOURCE_SIDE*SOURCE_SIDE*2];
        for px in raw.chunks_exact_mut(2){px.copy_from_slice(&0xF800u16.to_le_bytes());}
        blocks[3]=Some(raw);
        let mut bc2=vec![0u8;BLOCK_SIDE*BLOCK_SIDE*16];
        for block in bc2.chunks_exact_mut(16){
            block[..8].fill(0xA5);
            block[8..16].copy_from_slice(&bc1_encode([[255,0,0];16]));
        }
        blocks[13]=Some(bc2);
        AreaCell{index,flags:(1<<3)|(1<<13),blocks,subchunks:Vec::new()}
    }
    #[test]
    fn internal_color_seams_sync_rgb565_bc2_without_changing_alpha(){
        let mut cells=vec![None;256];
        for index in [0,1,16,17]{cells[index]=Some(populated_cell(index));}
        let area=RawArea{version:0,compressed:false,original:Vec::new(),
            chunks:Vec::new(),cells,lod_prefix:None};
        let mut before=vec![0u8;COLOR_BYTES];
        for px in before.chunks_exact_mut(4){
            px.copy_from_slice(&[255,0,0,165]);
        }
        let mut after=before.clone();
        after[0..3].copy_from_slice(&[0,255,0]);
        let edits=plan_color_edits(&area,&[
            ColorCellEdit{index:17,before,after}
        ]).unwrap();
        assert_eq!(edits.len(),8);
        let mut rewritten=area.clone();
        for (index,bit,data) in edits{
            rewritten.cells[index].as_mut().unwrap().blocks[bit]=Some(data);
        }
        for (index,x,z) in [(17,0,0),(16,64,0),(1,0,64),(0,64,64)]{
            let cell=rewritten.cells[index].as_ref().unwrap();
            assert_eq!(cell.color_rgb565(x,z),Some([0,255,0]));
            let color=cell.color_bc2(x,z).unwrap();
            assert!(color[1]>220,"BC2 seam {index} ({x},{z}): {color:?}");
            let before=area.cells[index].as_ref().unwrap().block(13).unwrap();
            let after=cell.block(13).unwrap();
            for (a,b) in before.chunks_exact(16).zip(after.chunks_exact(16)){
                assert_eq!(&a[..8],&b[..8],"BC2 alpha was overwritten");
            }
            assert_eq!(cell.color_rgb565(63,63),Some([255,0,0]));
        }
        let mut edit=vec![0u8;COLOR_BYTES];
        for px in edit.chunks_exact_mut(4){px.copy_from_slice(&[255,0,0,165]);}
        let mut target=edit.clone();
        target[0..3].copy_from_slice(&[0,255,0]);
        let changes=plan_color_edits(&area,&[ColorCellEdit{
            index:0,before:edit,after:target
        }]).unwrap();
        assert!(changes.iter().all(|(index,_,_)|*index==0));
    }
    #[test]
    fn the_far_rim_of_the_tile_follows_the_painted_texel(){
        let mut cells=vec![None;256];
        for index in [238,239,254,255]{cells[index]=Some(populated_cell(index));}
        let area=RawArea{version:0,compressed:false,original:Vec::new(),
            chunks:Vec::new(),cells,lod_prefix:None};
        let before=[255u8,0,0,165].repeat(COLOR_SIDE*COLOR_SIDE);
        let after=[0u8,255,0,165].repeat(COLOR_SIDE*COLOR_SIDE);
        let mut rewritten=area.clone();
        for (index,bit,data) in plan_color_edits(&area,&[ColorCellEdit{index:255,before,after}]).unwrap(){
            rewritten.cells[index].as_mut().unwrap().blocks[bit]=Some(data);
        }
        for (index,x,z) in [(255,64,0),(255,64,63),(255,0,64),(255,64,64),(239,64,64),(254,64,64)]{
            let cell=rewritten.cells[index].as_ref().unwrap();
            assert_eq!(cell.color_rgb565(x,z),Some([0,255,0]),"cell {index} ({x},{z})");
            let color=cell.color_bc2(x,z).unwrap();
            assert!(color[1]>240 && color[0]<16,"BC2 {index} ({x},{z}): {color:?}");
        }
        assert_eq!(rewritten.cells[239].as_ref().unwrap().color_rgb565(64,63),Some([255,0,0]));
    }
    #[test]
    fn color_seam_refuses_missing_neighbour_color_data(){
        let mut cells=vec![None;256];
        cells[0]=Some(AreaCell{
            index:0,flags:0,blocks:vec![None;32],subchunks:Vec::new()
        });
        cells[1]=Some(populated_cell(1));
        let area=RawArea{version:0,compressed:false,original:Vec::new(),
            chunks:Vec::new(),cells,lod_prefix:None};
        let before=vec![0u8;COLOR_BYTES];
        let mut after=before.clone();
        after[0..3].copy_from_slice(&[0,255,0]);
        assert!(plan_color_edits(&area,&[ColorCellEdit{
            index:1,before,after,
        }]).unwrap_err().contains("no native color blocks"));
    }
    #[test]
    fn bc2_reencoding_preserves_unpainted_original_color_if_bit3_differs(){
        let mut cell=populated_cell(0);
        // The preview reads Bit 3 (red), but the original Bit 13 is green.
        // Painting a single blue texel must not repaint the other 15 BC2
        // texels red just because the two color attributes differ.
        let compressed=cell.blocks[13].as_mut().unwrap();
        for block in compressed.chunks_exact_mut(16){
            block[8..16].copy_from_slice(&bc1_encode([[0,255,0];16]));
        }
        let mut before=vec![0u8;COLOR_BYTES];
        for px in before.chunks_exact_mut(4){
            px.copy_from_slice(&[255,0,0,165]);
        }
        let mut after=before.clone();
        after[0..3].copy_from_slice(&[0,0,255]);
        let patches=patches_for_cell(&cell,&ColorCellEdit{
            index:0,before,after,
        }).unwrap();
        for (bit,data) in patches{cell.blocks[bit]=Some(data);}
        assert!(cell.color_bc2(0,0).unwrap()[2]>180,
            "painted pixel must be blue in Bit 13");
        assert!(cell.color_bc2(1,0).unwrap()[1]>200,
            "unpainted neighbor must preserve original green Bit 13");
        assert_eq!(cell.color_rgb565(1,0),Some([255,0,0]),
            "separate Bit 3 original remains red");
        assert!(cell.block(13).unwrap().chunks_exact(16)
            .all(|b|b[..8]==[0xA5;8]));
    }
    #[test]
    fn compressed_area_color_export_roundtrip_preserves_alpha(){
        let flags=(1u32<<3)|(1u32<<13);
        let mut decoded=flags.to_le_bytes().to_vec();
        decoded.extend(vec![0;SOURCE_SIDE*SOURCE_SIDE*2]);
        let mut bc2=vec![0;BLOCK_SIDE*BLOCK_SIDE*16];
        for block in bc2.chunks_exact_mut(16){block[..8].fill(0xa5);}
        decoded.extend(bc2);
        let zip=|source:&[u8]| {
            let mut enc=ZlibEncoder::new(Vec::new(),Compression::default());
            enc.write_all(source).unwrap();
            enc.finish().unwrap()
        };
        let mut stream=3u32.to_le_bytes().to_vec();
        stream.extend(zip(b"LOD"));
        stream.extend((decoded.len() as u32).to_le_bytes());
        stream.extend(zip(&decoded));
        let mut input=b"AERA".to_vec();
        input.extend(0u32.to_le_bytes());
        input.extend(b"KNHC");
        input.extend((stream.len() as u32).to_le_bytes());
        input.extend(stream);
        input.extend(b"TEST");
        input.extend(1u32.to_le_bytes());
        input.push(123);
        let source=RawArea::from_bytes(input).unwrap();
        let before=vec![0u8;COLOR_BYTES];
        let mut after=before.clone();
        after[0..3].copy_from_slice(&[255,0,0]);
        let edits=plan_color_edits(&source,&[ColorCellEdit{index:0,before,after}]).unwrap();
        let result=RawArea::from_bytes(source.with_cell_block_changes(&edits).unwrap()).unwrap();
        let cell=result.cells[0].as_ref().unwrap();
        assert_eq!(cell.color_rgb565(0,0),Some([255,0,0]));
        assert!(cell.terrain_color(0,0).is_some());
        assert_eq!(cell.block(13).unwrap()[0..8],[0xa5;8]);
        assert_eq!(result.chunks[1].data,vec![123]);
        assert_eq!(result.lod_prefix,Some(b"LOD".to_vec()));
    }
}
