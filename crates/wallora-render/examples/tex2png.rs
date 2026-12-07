//! Throwaway diagnostic tool (chantier 4): decode the first mip of a .tex to a PNG,
//! the way `decode_texture` does (raw RGBA, or an embedded encoded image).
use wallora_formats::Texture;
fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().expect("usage: tex2png FILE.tex OUT.png");
    let out = args.next().expect("usage: tex2png FILE.tex OUT.png");
    let data = std::fs::read(&path).unwrap();
    let t = Texture::parse(&data).unwrap();
    let mip = &t.images[0][0];
    let bytes = mip.data().unwrap();
    let img = match mip.rgba(t.format) {
        Ok(rgba) => image::RgbaImage::from_raw(mip.width, mip.height, rgba).unwrap(),
        Err(_) => {
            let decoded = image::load_from_memory(&bytes).map_err(|e| format!("encoded mip unreadable: {e}")).unwrap();
            decoded.to_rgba8()
        }
    };
    println!("{out}: {}x{} format {:?}", img.width(), img.height(), t.format);
    img.save(&out).unwrap();
}
