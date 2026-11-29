//! Decodes BCPack chunks listed in a manifest, one per line:
//! `codec<TAB>decoded bytes<TAB>input<TAB>output` (codec as DirectStorage
//! numbers it: 1 BC1, 3 BC3, 4 BC4, 5 BC5, 6 BC6H, 7 BC7). For checking the
//! decoder against another one on the title's own texture pools.
use std::io::BufRead;

fn main() {
    let tables = victory_formats::bcpack::Tables::builtin().expect("tables");
    let manifest = std::env::args().nth(1).expect("manifest path");
    let file = std::fs::File::open(&manifest).expect("manifest");
    let (mut ok, mut failed) = (0u32, 0u32);
    for line in std::io::BufReader::new(file).lines() {
        let line = line.expect("line");
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() != 4 {
            continue;
        }
        let codec: u8 = f[0].parse().expect("codec");
        let size: usize = f[1].parse().expect("size");
        let src = std::fs::read(f[2]).expect("input");
        let mut dst = vec![0u8; size];
        match victory_formats::bcpack::decode(codec, &src, &mut dst, &tables) {
            Ok(()) => {
                std::fs::write(f[3], &dst).expect("output");
                ok += 1;
            }
            Err(e) => {
                eprintln!("{}: {}", f[2], e.0);
                failed += 1;
            }
        }
    }
    println!("decoded {ok}, failed {failed}");
}
