//! Dump a WildStar .tex as raw RGBA (analysis helper): tex_dump <in.tex> <out.rgba>; prints WxH
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let bytes = std::fs::read(&a[1]).expect("read");
    let img = wildstar_formats::tex::decode_tex(&bytes, 8192).expect("decode");
    println!("{} {}", img.width, img.height);
    std::fs::write(&a[2], &img.rgba).expect("write");
}
