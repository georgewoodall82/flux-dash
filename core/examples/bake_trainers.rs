//! The second half of `tools/gen_trainers.py`: reads each trainer as the
//! console would and writes the list of them.
//!
//!     bake_trainers <manifest.tsv> <trainers.bin>

use flux_core::trainers;

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(manifest), Some(out)) = (args.next(), args.next()) else { panic!("usage: bake_trainers <manifest.tsv> <trainers.bin>") };
    let manifest = std::fs::read_to_string(manifest).expect("the manifest");
    let mut lines = String::new();
    let (mut read, mut left) = (0, 0);
    for row in manifest.lines() {
        let mut fields = row.split('\t');
        let (Some(sha1), Some(path), Some(file)) = (fields.next(), fields.next(), fields.next()) else { continue };
        let data = std::fs::read(file).expect("a trainer");
        match trainers::read(&data).filter(|trainer| !trainer.cheats.is_empty()) {
            Some(trainer) => {
                lines.push_str(&trainers::listed(&trainer, path, sha1));
                lines.push('\n');
                read += 1;
            }
            None => {
                println!("left out, as it does not say what it is: {path}");
                left += 1;
            }
        }
    }
    let packed = miniz_oxide::deflate::compress_to_vec(lines.as_bytes(), 9);
    std::fs::write(&out, &packed).expect("the list");
    println!("{read} trainers ({left} left out), {} bytes in {out}", packed.len());
}
