//! Gzip-compresses files for the travel-time catalogue
//! (`assets/traveltime`, see its README) with [`qn_velocity::gz::compress`]:
//! no time stamp, no stored file name, so compressing the same file again
//! gives the same bytes.
//!
//! ```text
//! cargo run -p qn-velocity --example gzip_asset -- <in> <out.gz>
//! cargo run -p qn-velocity --example gzip_asset -- -d <in.gz> <out>
//! ```
//!
//! `-d` decompresses instead (as `gunzip -c` does).

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (decompress, paths) = match args.first().map(String::as_str) {
        Some("-d") => (true, &args[1..]),
        _ => (false, &args[..]),
    };
    let [input, output] = paths else {
        eprintln!("usage: gzip_asset [-d] <in> <out>");
        std::process::exit(2);
    };
    let bytes = std::fs::read(input).unwrap_or_else(|e| {
        eprintln!("{input}: {e}");
        std::process::exit(1);
    });
    let out = if decompress {
        qn_velocity::gz::decompress(&bytes).unwrap_or_else(|e| {
            eprintln!("{input}: {e}");
            std::process::exit(1);
        })
    } else {
        qn_velocity::gz::compress(&bytes)
    };
    if let Err(e) = std::fs::write(output, out) {
        eprintln!("{output}: {e}");
        std::process::exit(1);
    }
}
