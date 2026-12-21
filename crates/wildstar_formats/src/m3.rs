//! Native reader for WildStar `.m3` models (magic `LDOM`, version 100, build 16042).
//! Format: `docs/m3_format_spec.md`.
//! Sources of the format knowledge: the NexusVault binary template `WS_M3_100.bt`
//! (MarbleBag, AGPL v3) and analysis of the game client, which also corrected it
//! (the material layer is 0x128 bytes in this build). The code is written independently.
//! Reads geometry, meshes, textures, materials, bones, clips, and bone and
//! material color/opacity tracks.
use crate::binary::*;

const HEADER_END:usize=0x630;

#[derive(Debug,Clone,Copy,Default)]
pub struct M3Vertex {
    pub pos:[f32;3],
    pub normal:[f32;3],
    /// Octahedral source tangent, with handedness recovered from the authored bitangent.
    pub tangent:Option<[f32;4]>,
    pub uv:[f32;2],
    /// Optional second half-float UV channel, used by detail/lightmap shaders.
    pub uv1:[f32;2],
    pub has_uv1:bool,
    /// Color0: the WildStar vertex shader multiplies RGB by two (0x80 = 1.0).
    pub color0:[u8;4],
    /// Extra material/color channel (includes secondary texture coordinates).
    pub color1:[u8;4],
    pub bone_idx:[u8;4],
    pub bone_weight:[u8;4],
}
#[derive(Debug,Clone)]
pub struct M3Mesh {
    /// Index range into `M3Model::indices` (indices are already global vertex indices).
    pub start_index:u32,
    pub index_count:u32,
    pub start_vertex:u32,
    pub vertex_count:u32,
    pub material:u16,
    pub bone_start:u16,
    pub bone_count:u16,
    pub group:u16,
    pub cluster:u8,
    pub geometry:u32,
    pub flags:u32,
}
impl M3Mesh {
    /// The client excludes meshes with `(flags & 0x0A) == 0x0A` from the normal draw list.
    pub fn is_hidden(&self)->bool{self.flags&0x0A==0x0A}

    /// Visibility filter matching the WildStar client:
    /// 1. Collision / volume envelopes (`flags & 0x0A == 0x0A`) are never drawn.
    /// 2. If `group` is an index into `mesh_display`, the group's default bit (`flags & 1`)
    ///    must be set. If bit 0 is 0, the mesh is an alternate / damage / animated state and skipped.
    /// 3. If `group` is 0xFFFF (or not within `mesh_display`), it defaults to visible.
    pub fn is_visible_default(&self,mesh_display:&[(u16,u16)])->bool{
        if self.is_hidden(){return false;}
        let g=self.group as usize;
        if g<mesh_display.len(){
            (mesh_display[g].1&1)!=0
        }else{
            true
        }
    }
}
#[derive(Debug,Clone)]
pub struct M3Texture {
    pub name:String,
    /// 0 color, 1 normal, 2 skinfx
    pub kind:u8,
    pub model_texture_id:u16,
}
/// Material header +0x14 (confirmed by the original renderer).
#[derive(Debug,Clone,Copy,PartialEq,Eq,Default)]
pub enum M3Blend { #[default] Opaque, Cutout, Alpha, Add, AlphaAdd, Multiply, Multiply2x, Special }
impl M3Blend {
    pub fn from_raw(v:u32)->Self{
        match v{0=>Self::Opaque,1=>Self::Cutout,2=>Self::Alpha,3=>Self::Add,4=>Self::AlphaAdd,
            5=>Self::Multiply,6=>Self::Multiply2x,_=>Self::Special}
    }
}
/// One native 0x128-byte WildStar M3 material-layer description.
/// Static values retain the first key for renderers without a clip clock.
#[derive(Debug,Clone)]
pub struct M3MaterialLayer {
    pub color_texture:Option<usize>,
    pub normal_texture:Option<usize>,
    pub class:u32,
    pub type_id:u32,
    /// The original five mode selectors; their exact shader semantics
    /// are still not fully reverse engineered.
    pub modes:[u32;5],
    pub opacity:f32,
    pub gloss:f32,
    pub glow:f32,
    pub color_mod:[f32;3],
    pub opacity_track:M3BoneTrack,
    pub color_mod_track:M3BoneTrack,
}
impl Default for M3MaterialLayer {
    fn default()->Self{
        Self{color_texture:None,normal_texture:None,class:3,type_id:0,
            modes:[0;5],opacity:1.0,gloss:0.0,glow:0.0,color_mod:[1.0;3],
            opacity_track:M3BoneTrack::default(),color_mod_track:M3BoneTrack::default()}
    }
}

#[derive(Debug,Clone)]
pub struct M3Material {
    pub blend:M3Blend,
    /// Header +0x08: 0 normal, 1 special permutation, 2 effect.
    pub material_type:u32,
    /// Header +0x0C flags (bit 1 = effect).
    pub flags:u32,
    /// First layer parameters (first key of each track); defaults when absent.
    pub opacity:f32,
    pub gloss:f32,
    pub glow:f32,
    /// HDR colour multiplier of the first layer.
    pub color_mod:[f32;3],
    pub layer_count:u32,
    /// Up to four original layer records, in source order.
    pub layers:Vec<M3MaterialLayer>,
    /// Texture index of the first layer (`None` = no texture).
    pub color_texture:Option<usize>,
    pub normal_texture:Option<usize>,
}
impl Default for M3Material {
    fn default()->Self{
        Self{blend:M3Blend::Opaque,material_type:0,flags:0,opacity:1.0,gloss:0.0,glow:0.0,
            color_mod:[1.0;3],layer_count:0,layers:Vec::new(),color_texture:None,normal_texture:None}
    }
}
/// A native M3 DPointer keyframe track used by bones and material layers.
#[derive(Debug,Clone,Default)]
pub struct M3BoneTrack {
    pub times_ms:Vec<u32>,
    /// xyz for scales/translations, xyzw for quaternion rotation.
    pub values:Vec<[f32;4]>,
}
impl M3BoneTrack {
    pub fn sample(&self,time_ms:u32,rotation:bool)->Option<[f32;4]>{
        let count=self.times_ms.len();
        if count==0||count!=self.values.len(){return None;}
        if count==1||time_ms<=self.times_ms[0]{return Some(self.values[0]);}
        if time_ms>=self.times_ms[count-1]{return Some(self.values[count-1]);}
        let hi=self.times_ms.partition_point(|&t|t<=time_ms);
        let lo=hi-1;
        let duration=self.times_ms[hi]-self.times_ms[lo];
        if duration==0{return Some(self.values[hi]);}
        let t=(time_ms-self.times_ms[lo]) as f32/duration as f32;
        let a=self.values[lo];
        let mut b=self.values[hi];
        // Rotate along the quaternion's shortest arc.
        if rotation && (0..4).map(|i|a[i]*b[i]).sum::<f32>()<0.0 {
            for v in &mut b{*v = -*v;}
        }
        let mut v=[0.0;4];
        for i in 0..4{v[i]=a[i]+(b[i]-a[i])*t;}
        if rotation{
            let len=v.iter().map(|v|v*v).sum::<f32>().sqrt();
            if len>1e-8{for c in &mut v{*c/=len;}}
        }
        Some(v)
    }
}

fn read_material_track(
    data: &[u8], base: usize, descriptor: usize, components: usize,
) -> Option<M3BoneTrack> {
    let count = u64_at(data, descriptor)?;
    if count == 0 || count > 1_000_000 {
        return None;
    }
    let keys = range(data.len(), base, u64_at(data, descriptor + 8)?, count, 4)?;
    let stride = components * 4;
    let values = range(data.len(), base, u64_at(data, descriptor + 16)?, count, stride)?;
    let mut track = M3BoneTrack::default();
    for key in 0..count as usize {
        let time = u32_at(data, keys + key * 4)?;
        if track.times_ms.last().is_some_and(|&prev| time < prev) {
            return None;
        }
        let mut sample = [0.0; 4];
        for (channel, component) in sample.iter_mut().take(components).enumerate() {
            *component = f32_at(data, values + key * stride + channel * 4)?;
            if !component.is_finite() {
                return None;
            }
        }
        track.times_ms.push(time);
        track.values.push(sample);
    }
    Some(track)
}

#[derive(Debug,Clone)]
pub struct M3Bone {
    pub model_bone_id:u16,
    /// Native transform inheritance flags at bone +0x02.
    pub flags:u16,
    pub parent:i16,
    pub hash:u32,
    /// Bind pose world translation (WildStar axes).
    pub pivot:[f32;3],
    /// World bind matrix as stored (row-vector convention).
    pub bind_world:[f32;16],
    /// Inverse world bind matrix as stored (row-vector convention).
    pub inverse_bind:[f32;16],
    /// Native tracks (primary 0/2/4/6; alternate 1/3/5/7).
    pub tracks:[M3BoneTrack;8],
}
#[derive(Debug,Clone)]
pub struct M3Clip {
    pub anim_id:u16,
    pub variant:u16,
    pub start_ms:u32,
    pub end_ms:u32,
    pub speed:f32,
}
#[derive(Debug,Clone,Default)]
pub struct M3Model {
    pub vertices:Vec<M3Vertex>,
    pub indices:Vec<u32>,
    pub meshes:Vec<M3Mesh>,
    pub textures:Vec<M3Texture>,
    pub materials:Vec<M3Material>,
    pub bones:Vec<M3Bone>,
    pub bone_map:Vec<u16>,
    pub clips:Vec<M3Clip>,
    /// (ModelMesh id, default-render flag); `M3Mesh::group` indexes this list (255 = always drawn).
    pub mesh_display:Vec<(u16,u16)>,
    pub bounds_min:[f32;3],
    pub bounds_max:[f32;3],
}
impl M3Model {
    /// Sample a bone track directly on the model's shared millisecond timeline.
    pub fn sample_bone_track(&self,bone:usize,track:usize,time_ms:u32)->Option<[f32;4]>{
        let values=self.bones.get(bone)?.tracks.get(track)?;
        values.sample(time_ms,track==4||track==5)
    }
    pub fn triangle_count(&self)->usize{self.indices.len()/3}
    pub fn bounds_size(&self)->[f32;3]{
        [self.bounds_max[0]-self.bounds_min[0],self.bounds_max[1]-self.bounds_min[1],
         self.bounds_max[2]-self.bounds_min[2]]
    }
    /// Index list of all meshes that the client draws by default.
    pub fn visible_indices(&self)->Vec<u32>{
        let mut out=Vec::new();
        for mesh in self.meshes.iter().filter(|m|m.is_visible_default(&self.mesh_display)){
            let s=mesh.start_index as usize;
            out.extend_from_slice(&self.indices[s..s+mesh.index_count as usize]);
        }
        out
    }
    pub fn color_texture_of(&self,mesh:&M3Mesh)->Option<&str>{
        let tex=self.materials.get(mesh.material as usize)?.color_texture?;
        self.textures.get(tex).map(|t|t.name.as_str())
    }
}

fn octahedral(b0:u8,b1:u8)->[f32;3]{
    let mut x=b0 as f32/255.0*2.0-1.0;
    let mut y=b1 as f32/255.0*2.0-1.0;
    let z=1.0-x.abs()-y.abs();
    if z<0.0{
        let nx=(1.0-y.abs())*if x>=0.0{1.0}else{-1.0};
        let ny=(1.0-x.abs())*if y>=0.0{1.0}else{-1.0};
        x=nx;y=ny;
    }
    let mut n=(x*x+y*y+z*z).sqrt();
    if n==0.0{n=1.0;}
    [x/n,y/n,z/n]
}

pub fn is_m3(data:&[u8])->bool{data.len()>=HEADER_END&&&data[..4]==b"LDOM"}

pub fn read_m3(d:&[u8])->Result<M3Model,String>{
    if !is_m3(d){return Err("not an M3 file".into());}
    let len=d.len();
    // Header array: {u64 count, u64 offset relative to 0x630}.
    let ap=|slot:usize|->Option<(u64,usize)>{
        let count=u64_at(d,slot)?;
        let off=u64_at(d,slot+8)?;
        if off>len as u64{return None;}
        Some((count,off as usize+HEADER_END))
    };
    let mut m=M3Model::default();

    let (n,a)=ap(0x1B0).filter(|&(n,a)|n<=len as u64&&a as u64+n*2<=len as u64)
        .ok_or("bone map out of bounds")?;
    for i in 0..n as usize{m.bone_map.push(u16_at(d,a+i*2).unwrap_or(0));}

    if let Some((n,a))=ap(0x200).filter(|&(n,a)|n<4096&&a as u64+n*4<=len as u64){
        for i in 0..n as usize{
            m.mesh_display.push((u16_at(d,a+i*4).unwrap_or(0),u16_at(d,a+i*4+2).unwrap_or(0)));
        }
    }

    let (n,a)=ap(0x180).filter(|&(n,a)|n<=len as u64&&a as u64+n*0x160<=len as u64)
        .ok_or("bones out of bounds")?;
    // Bone DPointer offsets are relative to the aligned end of the full bone table.
    let track_base=align16(a+n as usize*0x160);
    for i in 0..n as usize{
        let o=a+i*0x160;
        let mut tracks:[M3BoneTrack;8]=std::array::from_fn(|_|M3BoneTrack::default());
        for (ti,track) in tracks.iter_mut().enumerate(){
            let p=o+0x10+ti*0x18;
            let count=u64_at(d,p).unwrap_or(0);
            if count==0{continue;}
            if count>1_000_000{return Err("bone animation has too many keys".into());}
            let stride=if ti<4{6}else if ti<6{8}else{12};
            let key=u64_at(d,p+8).ok_or("bone animation key pointer missing")?;
            let value=u64_at(d,p+16).ok_or("bone animation value pointer missing")?;
            let ka=range(len,track_base,key,count,4).ok_or("bone animation keys out of bounds")?;
            let va=range(len,track_base,value,count,stride).ok_or("bone animation values out of bounds")?;
            for k in 0..count as usize{
                let time=u32_at(d,ka+k*4).ok_or("bone animation key missing")?;
                if track.times_ms.last().is_some_and(|&prev|time<prev){
                    return Err("bone animation keys are not ordered".into());
                }
                track.times_ms.push(time);
                let at=va+k*stride;
                let mut out=[0.0;4];
                if ti<4{
                    for j in 0..3{out[j]=half_to_f32(u16_at(d,at+j*2).unwrap_or(0));}
                }else if ti<6{
                    for j in 0..4{out[j]=(u16_at(d,at+j*2).unwrap_or(0) as i16) as f32/16384.0;}
                }else{
                    for j in 0..3{out[j]=f32_at(d,at+j*4).unwrap_or(0.0);}
                }
                if out.iter().any(|v|!v.is_finite()){
                    return Err("non-finite bone animation value".into());
                }
                track.values.push(out);
            }
        }
        let mut bind_world=[0f32;16];
        for (k,v) in bind_world.iter_mut().enumerate(){*v=f32_at(d,o+0xD0+k*4).unwrap_or(0.0);}
        let mut inverse_bind=[0f32;16];
        for (k,v) in inverse_bind.iter_mut().enumerate(){*v=f32_at(d,o+0x110+k*4).unwrap_or(0.0);}
        m.bones.push(M3Bone{
            model_bone_id:u16_at(d,o).unwrap_or(0),
            flags:u16_at(d,o+2).unwrap_or(0),
            parent:u16_at(d,o+4).unwrap_or(0xFFFF) as i16,
            hash:u32_at(d,o+8).unwrap_or(0),
            pivot:[bind_world[12],bind_world[13],bind_world[14]],
            bind_world,inverse_bind,tracks,
        });
    }

    if let Some((cc,ca))=ap(0x10).filter(|&(c,a)|c<100_000&&a as u64+c*0x70<=len as u64){
        for i in 0..cc as usize{
            let r=ca+i*0x70;
            m.clips.push(M3Clip{
                anim_id:u16_at(d,r).unwrap_or(0),variant:u16_at(d,r+2).unwrap_or(0),
                start_ms:u32_at(d,r+12).unwrap_or(0),end_ms:u32_at(d,r+16).unwrap_or(0),
                speed:f32_at(d,r+20).unwrap_or(1.0),
            });
        }
    }

    let (tc,ta)=ap(0x1C0).filter(|&(n,a)|n<=len as u64&&a as u64+n*0x20<=len as u64)
        .ok_or("textures out of bounds")?;
    let name_base=align16(ta+tc as usize*0x20);
    for i in 0..tc as usize{
        let o=ta+i*0x20;
        let nc=u64_at(d,o+16).unwrap_or(0);
        let no=u64_at(d,o+24).unwrap_or(0);
        let p=range(len,name_base,no,nc,2).ok_or("texture name out of bounds")?;
        m.textures.push(M3Texture{
            name:utf16(d,p,nc as usize),kind:d[o+2],
            model_texture_id:u16_at(d,o).unwrap_or(0xFFFF),
        });
    }

    let (mc,ma)=ap(0x1F0).filter(|&(n,a)|n<=len as u64&&a as u64+n*0x30<=len as u64)
        .ok_or("materials out of bounds")?;
    let desc_base=align16(ma+mc as usize*0x30);
    for i in 0..mc as usize{
        let r=ma+i*0x30;
        let dc=u64_at(d,r+0x20).unwrap_or(0);
        let doff=u64_at(d,r+0x28).unwrap_or(0);
        let mut mat=M3Material{
            material_type:u32_at(d,r+0x08).unwrap_or(0),flags:u32_at(d,r+0x0C).unwrap_or(0),
            blend:M3Blend::from_raw(u32_at(d,r+0x14).unwrap_or(0)),..Default::default()
        };
        if dc>0{
            let p=if dc<=4{range(len,desc_base,doff,dc,0x128)}else{None}
                .ok_or("material layers out of bounds")?;
            mat.layer_count=dc as u32;
            let tex=|v:u16|if v==0xFFFF{None}else{Some(v as usize)};
            // DP value offsets of every layer are relative to the same
            // 16-byte-aligned end of this material's entire layer array.
            let nbase=align16(desc_base+doff as usize+dc as usize*0x128);
            for layer_index in 0..dc as usize {
                let lp=p+layer_index*0x128;
                let mut layer=M3MaterialLayer{
                    color_texture:u16_at(d,lp).and_then(tex),
                    normal_texture:u16_at(d,lp+2).and_then(tex),
                    class:u32_at(d,lp+0x120).unwrap_or(3),
                    type_id:u32_at(d,lp+0x124).unwrap_or(0),
                    ..Default::default()
                };
                for (j,mode) in layer.modes.iter_mut().enumerate(){
                    *mode=u32_at(d,lp+0x04+j*4).unwrap_or(0);
                }
                let first=|dp:usize,n:usize|->Option<Vec<f32>>{
                    if u64_at(d,lp+dp)?==0{return None;}
                    let at=range(len,nbase,u64_at(d,lp+dp+0x10)?,1,n*4)?;
                    let v:Vec<f32>=(0..n).map(|k|f32_at(d,at+k*4).unwrap_or(f32::NAN)).collect();
                    v.iter().all(|x|x.is_finite()).then_some(v)
                };
                if let Some(v)=first(0x60,1){layer.opacity=v[0].clamp(0.0,1.0);}
                if let Some(v)=first(0x30,1){layer.gloss=v[0].clamp(0.0,4.0);}
                if let Some(v)=first(0x48,1){layer.glow=v[0].clamp(0.0,4.0);}
                if let Some(v)=first(0x108,3).filter(|v|v.iter().all(|x|(0.0..64.0).contains(x))){
                    layer.color_mod=[v[0],v[1],v[2]];
                }
                layer.opacity_track = read_material_track(d, nbase, lp + 0x60, 1)
                    .unwrap_or_default();
                layer.color_mod_track = read_material_track(d, nbase, lp + 0x108, 3)
                    .unwrap_or_default();
                mat.layers.push(layer);
            }
            if let Some(first)=mat.layers.first(){
                mat.color_texture=first.color_texture;
                mat.normal_texture=first.normal_texture;
                mat.opacity=first.opacity;
                mat.gloss=first.gloss;
                mat.glow=first.glow;
                mat.color_mod=first.color_mod;
            }
        }
        m.materials.push(mat);
    }

    let (gc,ga)=ap(0x250).filter(|&(n,a)|n<=len as u64&&a as u64+n*0xC8<=len as u64)
        .ok_or("geometry out of bounds")?;
    let gb=align16(ga+gc as usize*0xC8);
    for gi in 0..gc as usize{
        let g=ga+gi*0xC8;
        let vcount=u32_at(d,g+0x18).unwrap_or(0) as usize;
        let vsize=u16_at(d,g+0x1C).unwrap_or(0) as usize;
        let types=&d[g+0x20..g+0x2B];
        let vdo=u64_at(d,g+0x40).unwrap_or(0);
        let icount=u32_at(d,g+0x68).unwrap_or(0) as usize;
        let ido=u64_at(d,g+0x78).unwrap_or(0);
        let msc=u64_at(d,g+0x80).unwrap_or(0);
        let mso=u64_at(d,g+0x88).unwrap_or(0);

        // Field order is sequential; the sum of field sizes must equal the vertex size.
        let mut off=0usize;
        let (mut pos_off,mut nor_off,mut bi_off,mut bw_off,mut uv_off,mut uv1_off,mut c0_off,mut c1_off)=
            (None,None,None,None,None,None,None,None);
        let mut tangent_off = None;
        let mut bitangent_off = None;
        match types[0]{1=>{pos_off=Some(off);off+=12;},2=>{pos_off=Some(off);off+=6;},_=>{}}
        if types[1]==3{tangent_off=Some(off);off+=2;}
        if types[2]==3{nor_off=Some(off);off+=2;}
        if types[3]==3{bitangent_off=Some(off);off+=2;}
        if types[4]==4{bi_off=Some(off);off+=4;}
        if types[5]==4{bw_off=Some(off);off+=4;}
        if types[6]==4{c0_off=Some(off);off+=4;}
        if types[7]==4{c1_off=Some(off);off+=4;}
        if types[8]==5{uv_off=Some(off);off+=4;}
        if types[9]==5{uv1_off=Some(off);off+=4;}
        if types[10]==6{off+=1;}
        // Geometry-less models (cameras, rigs, collision-only hulls) carry a placeholder group: 0 vertices, stored vertex size 0.
        if off!=vsize&&!(vcount==0&&vsize==0){return Err(format!("vertex layout size mismatch (types {types:?}, summed {off}, stored {vsize})"));}

        let va=range(len,gb,vdo,vcount as u64,vsize).ok_or("vertex data out of bounds")?;
        let base=m.vertices.len();
        for v in 0..vcount{
            let p=va+v*vsize;
            let mut out=M3Vertex{normal:[0.0,1.0,0.0],color0:[128,128,128,255],
                bone_weight:[255,0,0,0],..Default::default()};
            if let Some(o)=pos_off{
                for k in 0..3{
                    out.pos[k]=if types[0]==1{f32_at(d,p+o+k*4).unwrap_or(0.0)}
                        else{u16_at(d,p+o+k*2).unwrap_or(0) as i16 as f32/1024.0};
                }
            }
            if let Some(o)=nor_off{out.normal=octahedral(d[p+o],d[p+o+1]);}
            if let (Some(t),Some(b),Some(_))=(tangent_off,bitangent_off,nor_off){
                let [tx,ty,tz]=octahedral(d[p+t],d[p+t+1]);
                let [bx,by,bz]=octahedral(d[p+b],d[p+b+1]);
                let [nx,ny,nz]=out.normal;
                let handedness=(ny*tz-nz*ty)*bx+(nz*tx-nx*tz)*by+(nx*ty-ny*tx)*bz;
                out.tangent=Some([tx,ty,tz,if handedness<0.0{-1.0}else{1.0}]);
            }
            if let Some(o)=uv_off{
                out.uv=[half_to_f32(u16_at(d,p+o).unwrap_or(0)),half_to_f32(u16_at(d,p+o+2).unwrap_or(0))];
            }
            if let Some(o)=uv1_off{
                out.uv1=[half_to_f32(u16_at(d,p+o).unwrap_or(0)),half_to_f32(u16_at(d,p+o+2).unwrap_or(0))];
                out.has_uv1=true;
            }
            if let Some(o)=c0_off{out.color0.copy_from_slice(&d[p+o..p+o+4]);}
            if let Some(o)=c1_off{out.color1.copy_from_slice(&d[p+o..p+o+4]);}
            if let Some(o)=bi_off{out.bone_idx.copy_from_slice(&d[p+o..p+o+4]);}
            if let Some(o)=bw_off{out.bone_weight.copy_from_slice(&d[p+o..p+o+4]);}
            m.vertices.push(out);
        }

        // Index buffer byte size at +0x70: a buffer holding at least icount * 4 bytes is 32 bit (models above 65 535 vertices).
        let idx_bytes=u64_at(d,g+0x70).unwrap_or(0);
        let index32=idx_bytes>=icount as u64*4&&icount>0;
        let ia=range(len,gb,ido,icount as u64,if index32{4}else{2}).ok_or("index data out of bounds")?;
        let ma2=range(len,gb,mso,msc,0x70).ok_or("mesh table out of bounds")?;
        let index_base=m.indices.len();
        if index32{
            m.indices.extend((0..icount).map(|k|u32_at(d,ia+k*4).unwrap_or(0)));
        }else{
            m.indices.extend((0..icount).map(|k|u16_at(d,ia+k*2).unwrap_or(0) as u32));
        }
        for k in 0..msc as usize{
            let r=ma2+k*0x70;
            let mut me=M3Mesh{
                start_index:u32_at(d,r).unwrap_or(0),start_vertex:u32_at(d,r+4).unwrap_or(0),
                index_count:u32_at(d,r+8).unwrap_or(0),vertex_count:u32_at(d,r+12).unwrap_or(0),
                material:u16_at(d,r+0x16).unwrap_or(0),bone_start:u16_at(d,r+0x10).unwrap_or(0),
                bone_count:u16_at(d,r+0x12).unwrap_or(0),group:u16_at(d,r+0x1E).unwrap_or(0xFFFF),cluster:d[r+0x22],
                geometry:gi as u32,flags:u32_at(d,r+0x38).unwrap_or(0),
            };
            if me.start_index as u64+me.index_count as u64>icount as u64
                ||me.start_vertex as u64+me.vertex_count as u64>vcount as u64{
                return Err("mesh range out of bounds".into());
            }
            // Indices are local to the mesh: make them global.
            for q in 0..me.index_count as usize{
                let ix=&mut m.indices[index_base+me.start_index as usize+q];
                if *ix>=me.vertex_count{return Err("index outside of mesh vertex range".into());}
                *ix+=me.start_vertex+base as u32;
            }
            me.start_index+=index_base as u32;
            me.start_vertex+=base as u32;
            m.meshes.push(me);
        }
    }

    if let Some(first)=m.vertices.first(){
        let (mut lo,mut hi)=(first.pos,first.pos);
        for v in &m.vertices{
            for k in 0..3{lo[k]=lo[k].min(v.pos[k]);hi[k]=hi[k].max(v.pos[k]);}
        }
        m.bounds_min=lo;m.bounds_max=hi;
    }
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn put(d:&mut Vec<u8>,at:usize,bytes:&[u8]){
        if d.len()<at+bytes.len(){d.resize(at+bytes.len(),0);}
        d[at..at+bytes.len()].copy_from_slice(bytes);
    }
    /// One geometry (3 f32 vertices, 1 mesh, 1 triangle), one material, one texture.
    fn sample()->Vec<u8>{
        let mut d=vec![0u8;HEADER_END];
        d[..4].copy_from_slice(b"LDOM");
        d[4..8].copy_from_slice(&100u32.to_le_bytes());
        let set_ap=|d:&mut Vec<u8>,slot:usize,count:u64,off:u64|{
            put(d,slot,&count.to_le_bytes());put(d,slot+8,&off.to_le_bytes());
        };
        // sections after the header, all 16-byte aligned
        set_ap(&mut d,0x1C0,1,0);           // textures at 0x630 (0x20), names at 0x650
        set_ap(&mut d,0x1F0,1,0x30);        // materials at 0x660 (0x30), layers at 0x690
        set_ap(&mut d,0x250,1,0x30+0x30+0x128+0x8);
        let tex=HEADER_END;
        d.resize(tex+0x20,0);
        put(&mut d,tex+2,&[0]);
        put(&mut d,tex+16,&3u64.to_le_bytes());put(&mut d,tex+24,&0u64.to_le_bytes());
        for (i,c) in "A.t".encode_utf16().enumerate(){put(&mut d,tex+0x20+i*2,&c.to_le_bytes());}
        d.resize(tex+0x30,0);
        let mat=tex+0x30;                    // 0x660
        d.resize(mat+0x30,0);
        put(&mut d,mat+0x20,&1u64.to_le_bytes());put(&mut d,mat+0x28,&0u64.to_le_bytes());
        let layer=mat+0x30;                  // 0x690
        d.resize(layer+0x128,0);
        put(&mut d,layer,&0u16.to_le_bytes());put(&mut d,layer+2,&0xFFFFu16.to_le_bytes());
        let geo=layer+0x128;                 // geometry array
        // fix header offset of geometry: relative to 0x630
        let geo_rel=(geo-HEADER_END) as u64;
        set_ap(&mut d,0x250,1,geo_rel);
        d.resize(geo+0xC8,0);
        put(&mut d,geo+0x18,&3u32.to_le_bytes());
        put(&mut d,geo+0x1C,&12u16.to_le_bytes());
        put(&mut d,geo+0x20,&[1]);
        put(&mut d,geo+0x68,&3u32.to_le_bytes());
        put(&mut d,geo+0x80,&1u64.to_le_bytes());
        let gb=align16(geo+0xC8);
        // vertices at gb+0, indices at gb+0x30, meshes at gb+0x40
        put(&mut d,geo+0x40,&0u64.to_le_bytes());
        put(&mut d,geo+0x78,&0x30u64.to_le_bytes());
        put(&mut d,geo+0x88,&0x40u64.to_le_bytes());
        d.resize(gb+0x40+0x70,0);
        let verts=[[0f32,0.0,0.0],[1.0,0.0,0.0],[0.0,2.0,0.0]];
        for (i,v) in verts.iter().enumerate(){for k in 0..3{put(&mut d,gb+i*12+k*4,&v[k].to_le_bytes());}}
        for (i,ix) in [0u16,1,2].iter().enumerate(){put(&mut d,gb+0x30+i*2,&ix.to_le_bytes());}
        let me=gb+0x40;
        put(&mut d,me+8,&3u32.to_le_bytes());put(&mut d,me+12,&3u32.to_le_bytes());
        put(&mut d,me+0x16,&0u16.to_le_bytes());
        d
    }
    #[test]
    fn retains_four_layer_records_and_secondary_parameter_tracks(){
        let mut d=sample();
        let old_geo=HEADER_END+u64_at(&d,0x258).unwrap() as usize;
        // Relocate geometry, leaving space for three more 0x128-byte
        // layer descriptions and for the shared DP payload.
        let extra=0x480usize;
        d.splice(old_geo..old_geo,std::iter::repeat_n(0u8,extra));
        put(&mut d,0x258,&((old_geo+extra-HEADER_END) as u64).to_le_bytes());
        let mat=HEADER_END+0x30;
        put(&mut d,mat+0x20,&4u64.to_le_bytes());
        let layers=mat+0x30;
        // Material 0 has 4 layers, each layer owns its own texture IDs.
        for n in 0..4 {
            let lp=layers+n*0x128;
            put(&mut d,lp,&(if n==2{0xFFFFu16}else{0u16}).to_le_bytes());
            put(&mut d,lp+2,&(if n==1{0u16}else{0xFFFFu16}).to_le_bytes());
            put(&mut d,lp+0x120,&3u32.to_le_bytes());
            put(&mut d,lp+0x124,&(n as u32).to_le_bytes());
            put(&mut d,lp+0x08,&(n as u32+1).to_le_bytes());
        }
        let lp=layers+0x128;
        let values=align16(layers+4*0x128);
        put(&mut d,lp+0x60,&1u64.to_le_bytes());
        put(&mut d,lp+0x60+0x10,&0u64.to_le_bytes());
        put(&mut d,values,&0.25f32.to_le_bytes());
        let model=read_m3(&d).unwrap();
        let mat=&model.materials[0];
        assert_eq!(mat.layer_count,4);
        assert_eq!(mat.layers.len(),4);
        assert_eq!(mat.layers[0].color_texture,Some(0));
        assert_eq!(mat.layers[1].normal_texture,Some(0));
        assert_eq!(mat.layers[2].color_texture,None);
        assert_eq!(mat.layers[3].type_id,3);
        assert_eq!(mat.layers[1].modes[1],2);
        assert_eq!(mat.layers[1].opacity,0.25);
        assert_eq!(mat.opacity,1.0);
        assert_eq!(model.vertices.len(),3);
        assert_eq!(model.visible_indices(),vec![0,1,2]);
    }
    #[test]
    fn rejects_more_than_four_material_layers(){
        let mut d=sample();
        let mat=HEADER_END+0x30;
        put(&mut d,mat+0x20,&5u64.to_le_bytes());
        assert!(read_m3(&d).is_err());
    }
    #[test]
    fn reads_geometry_textures_and_materials(){
        let m=read_m3(&sample()).unwrap();
        assert_eq!(m.vertices.len(),3);
        assert_eq!(m.triangle_count(),1);
        assert_eq!(m.meshes.len(),1);
        assert_eq!(m.textures[0].name,"A.t");
        assert_eq!(m.color_texture_of(&m.meshes[0]),Some("A.t"));
        assert_eq!(m.bounds_max,[1.0,2.0,0.0]);
        assert_eq!(m.visible_indices(),vec![0,1,2]);
    }
    #[test]
    fn rejects_bad_magic_and_truncation(){
        assert!(read_m3(b"nope").is_err());
        let d=sample();
        assert!(read_m3(&d[..d.len()-40]).is_err());
    }
    #[test]
    fn hidden_mesh_flag(){
        let mut m=read_m3(&sample()).unwrap();
        m.meshes[0].flags=0x0A;
        assert!(m.visible_indices().is_empty());
    }
    #[test]
    fn mesh_display_default_visibility(){
        let mut m=read_m3(&sample()).unwrap();
        m.mesh_display = vec![(10, 1), (11, 0)]; // group 0 default ON, group 1 default OFF
        m.meshes[0].group = 0;
        assert!(m.meshes[0].is_visible_default(&m.mesh_display));
        m.meshes[0].group = 1;
        assert!(!m.meshes[0].is_visible_default(&m.mesh_display));
        assert!(m.visible_indices().is_empty());
        m.meshes[0].group = 0xFFFF; // unassigned
        assert!(m.meshes[0].is_visible_default(&m.mesh_display));
    }
    #[test]
    fn preserves_both_uvs_and_vertex_colours(){
        let mut d=sample();
        let geo=HEADER_END+u64_at(&d,0x258).unwrap() as usize;
        let gb=align16(geo+0xC8);
        let original_mesh=d[gb+0x40..gb+0x40+0x70].to_vec();
        // pos f32x3, color0 RGBA, color1 RGBA, UV0 half2, UV1 half2.
        put(&mut d,geo+0x1C,&28u16.to_le_bytes());
        put(&mut d,geo+0x20,&[1,0,0,0,0,0,4,4,5,5,0]);
        put(&mut d,geo+0x78,&0x60u64.to_le_bytes());
        put(&mut d,geo+0x88,&0x70u64.to_le_bytes());
        for i in 0..3 {
            let at=gb+i*28;
            put(&mut d,at,&(i as f32).to_le_bytes());
            put(&mut d,at+12,&[128,64,255,192]);
            put(&mut d,at+16,&[11,22,33,44]);
            put(&mut d,at+20,&0x3C00u16.to_le_bytes()); // UV0.x = 1
            put(&mut d,at+22,&0x3800u16.to_le_bytes()); // UV0.y = 0.5
            put(&mut d,at+24,&0x4000u16.to_le_bytes()); // UV1.x = 2
            put(&mut d,at+26,&0x0000u16.to_le_bytes());
        }
        for (i,ix) in [0u16,1,2].iter().enumerate(){put(&mut d,gb+0x60+i*2,&ix.to_le_bytes());}
        put(&mut d,gb+0x70,&original_mesh);
        let m=read_m3(&d).unwrap();
        assert_eq!(m.visible_indices(),vec![0,1,2]);
        assert_eq!(m.vertices[0].uv,[1.0,0.5]);
        assert_eq!(m.vertices[0].uv1,[2.0,0.0]);
        assert_eq!(m.vertices[0].color0,[128,64,255,192]);
        assert_eq!(m.vertices[0].color1,[11,22,33,44]);
    }
    #[test]
    fn decodes_and_samples_bone_quaternion_track(){
        let mut d=sample();
        let bones=align16(d.len());
        put(&mut d,0x180,&1u64.to_le_bytes());
        put(&mut d,0x188,&((bones-HEADER_END) as u64).to_le_bytes());
        d.resize(bones+0x160,0);
        let keys=align16(bones+0x160);
        let p=bones+0x70; // rotation track 4
        put(&mut d,p,&2u64.to_le_bytes());
        put(&mut d,p+8,&0u64.to_le_bytes());
        put(&mut d,p+16,&16u64.to_le_bytes());
        put(&mut d,keys,&0u32.to_le_bytes());
        put(&mut d,keys+4,&1000u32.to_le_bytes());
        // First quaternion = identity; last = 90-degree around Z.
        let q0=[0i16,0,0,16384];
        let q1=[0i16,0,11585,11585];
        for (k,q) in [q0,q1].iter().enumerate(){
            for j in 0..4{put(&mut d,keys+16+k*8+j*2,&q[j].to_le_bytes());}
        }
        let m=read_m3(&d).unwrap();
        assert_eq!(m.bones[0].tracks[4].times_ms,[0,1000]);
        let halfway=m.sample_bone_track(0,4,500).unwrap();
        assert!((halfway[2]-0.38268).abs()<0.002);
        assert!((halfway[3]-0.92388).abs()<0.002);
    }
    #[test]
    fn half_floats(){
        assert_eq!(half_to_f32(0x3C00),1.0);
        assert_eq!(half_to_f32(0xC000),-2.0);
    }
}
