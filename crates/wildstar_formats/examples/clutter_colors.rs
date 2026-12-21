//! `cargo run -p wildstar_formats --example clutter_colors -- <file.m3>`: vertex colour 0/1 and UV1 statistics.
use wildstar_formats::m3;
fn main(){
    let path=std::env::args().nth(1).expect("usage: clutter_colors <file.m3>");
    let d=std::fs::read(&path).expect("read");
    let m=m3::read_m3(&d).expect("m3");
    let n=m.vertices.len();
    let mut c0=[0f64;4]; let mut c1=[0f64;4]; let mut uv1=0usize;
    for v in &m.vertices{
        for k in 0..4{c0[k]+=v.color0[k] as f64;c1[k]+=v.color1[k] as f64;}
        if v.has_uv1{uv1+=1;}
    }
    println!("{path}: {n} vertices, with uv1 {uv1}");
    println!("mean colour0 {:?}",c0.map(|x|(x/n as f64).round()));
    println!("mean colour1 {:?}",c1.map(|x|(x/n as f64).round()));
    for (i,v) in m.vertices.iter().take(6).enumerate(){println!("v{i} c0 {:?} c1 {:?} uv {:?} uv1 {:?}",v.color0,v.color1,v.uv,v.uv1);}
    for (i,t) in m.textures.iter().enumerate(){println!("tex[{i}] kind {} {}",t.kind,t.name);}
    for (i,x) in m.materials.iter().enumerate(){println!("material[{i}] type {} blend {:?} colorMod {:?} color {:?} normal {:?}",x.material_type,x.blend,x.color_mod,x.color_texture,x.normal_texture);}
}
