//! The GEBCO client and the one-time files against a local HTTP server.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use qn_net::{Gebco, GebcoError, GebcoTile, RepoFile, TILE_BYTES, ensure_files};

/// What the server does with a request: the number of the request and its target.
type Answer = dyn Fn(usize, &str) -> Option<(u16, Vec<u8>)> + Send + Sync;

/// Answers every connection in a thread of its own; `None` is silence. Gives the
/// address and the targets that were asked for.
fn serve(answer: Arc<Answer>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    std::thread::spawn(move || {
        let count = AtomicUsize::new(0);
        for stream in listener.incoming().map_while(Result::ok) {
            let n = count.fetch_add(1, Ordering::Relaxed);
            let (answer, log) = (Arc::clone(&answer), Arc::clone(&log));
            std::thread::spawn(move || one(stream, n, &*answer, &log));
        }
    });
    (base, seen)
}

fn one(mut stream: TcpStream, n: usize, answer: &Answer, log: &Mutex<Vec<String>>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let target = line.split(' ').nth(1).unwrap_or_default().to_string();
    while line.trim() != "" {
        line.clear();
        reader.read_line(&mut line).unwrap();
        let personal = line.to_ascii_lowercase().starts_with("from:");
        assert!(!personal && !line.contains('@'), "{line}");
    }
    log.lock().unwrap().push(target.clone());
    match answer(n, &target) {
        Some((status, body)) => {
            let length = body.len();
            let head = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
            );
            // The client may have gone.
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&body);
        }
        None => std::thread::sleep(Duration::from_secs(20)),
    }
}

/// Elevation of a cell of the made-up Earth.
fn elevation(row: usize, col: usize) -> i32 {
    ((row * 7 + col * 3) % 9000) as i32 - 8000
}

/// A DAP2 answer for `…?elevation[a:s:b][c:s:d]`.
fn dap(target: &str) -> Vec<u8> {
    let ranges: Vec<Vec<usize>> = target
        .replace("%5B", "[")
        .replace("%5D", "]")
        .split('[')
        .skip(1)
        .map(|r| {
            r.trim_end_matches(']')
                .split(':')
                .map(|n| n.parse().unwrap())
                .collect()
        })
        .map(|r: Vec<usize>| (r[0]..=r[2]).step_by(r[1]).collect())
        .collect();
    let (rows, cols) = (&ranges[0], &ranges[1]);
    let (ny, nx) = (rows.len(), cols.len());
    let mut out = format!(
        "Dataset {{\n    Grid {{\n     ARRAY:\n        Int16 elevation[lat = {ny}][lon = {nx}];\n     MAPS:\n        Float64 lat[lat = {ny}];\n        Float64 lon[lon = {nx}];\n    }} elevation;\n}} g.nc;\n\nData:\n"
    )
    .into_bytes();
    let length = |out: &mut Vec<u8>, n: usize| {
        out.extend((n as u32).to_be_bytes());
        out.extend((n as u32).to_be_bytes());
    };
    length(&mut out, ny * nx);
    for &row in rows {
        out.extend(
            cols.iter()
                .flat_map(|&col| elevation(row, col).to_be_bytes()),
        );
    }
    for (list, start) in [(rows, -90.0), (cols, -180.0)] {
        length(&mut out, list.len());
        out.extend(
            list.iter()
                .flat_map(|&n| ((n as f64 + 0.5) / 240.0 + start).to_be_bytes()),
        );
    }
    out
}

fn folder(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("qn-net-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn tile(cells_per_degree: u32, col: u32, row: u32) -> GebcoTile {
    GebcoTile {
        cells_per_degree,
        col,
        row,
    }
}

fn client(base: &str) -> Gebco {
    Gebco::new(&format!("{base}/g.nc")).with_pauses(Duration::from_millis(1))
}

#[test]
fn tiles_are_fetched_once_in_the_order_asked_for() {
    let (base, seen) = serve(Arc::new(|_, target| Some((200, dap(target)))));
    let cache = folder("gebco-once");
    let tiles = [
        tile(240, 60, 22),
        tile(60, 3, 4),
        tile(240, 61, 22),
        tile(240, 0, 0),
    ];
    assert!(tiles.iter().all(|tile| !tile.is_kept(&cache)));
    let go = AtomicBool::new(false);
    let mut steps = Vec::new();
    let cells = client(&base)
        .tiles(
            &tiles,
            &cache,
            &mut |done, total| steps.push((done, total)),
            &go,
        )
        .unwrap();
    for (tile, cells) in tiles.iter().zip(&cells) {
        let stride = 240 / tile.cells_per_degree as usize;
        let at = |t: u32, k: usize| (t as usize * 1200 + k) * stride + stride / 2;
        for (j, i) in [(0, 0), (0, 1199), (1199, 0), (1199, 1199), (600, 7)] {
            let exact = elevation(at(tile.row, j), at(tile.col, i));
            assert_eq!(i32::from(cells[j * 1200 + i]), exact, "{tile:?} {j} {i}");
        }
    }
    let total = 4 * qn_net::TILE_BYTES;
    assert!(tiles.iter().all(|tile| tile.is_kept(&cache)));
    assert!(steps.windows(2).all(|w| w[0].0 <= w[1].0));
    assert!(steps.iter().all(|s| s.1 == total));
    assert_eq!(steps.last(), Some(&(total, total)));

    // Again, and from a server that is gone: everything is on disk.
    assert_eq!(seen.lock().unwrap().len(), 4);
    let again = client("http://127.0.0.1:1").tiles(&tiles, &cache, &mut |_, _| panic!(), &go);
    assert_eq!(again.unwrap(), cells);

    // A damaged file is fetched again.
    let path = cache.join("gebco-2026/240-00-00.tile");
    std::fs::write(&path, b"QNGT").unwrap();
    let last = client(&base)
        .tiles(&tiles[3..], &cache, &mut |_, _| {}, &go)
        .unwrap();
    assert_eq!(last[0], cells[3]);
    assert_eq!(seen.lock().unwrap().len(), 5);
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn a_busy_server_and_a_short_answer_are_tried_again() {
    let (base, seen) = serve(Arc::new(|n, target| {
        let mut body = dap(target);
        match n {
            0 => Some((503, b"busy".to_vec())),
            1 => {
                body.truncate(1_000_000);
                Some((200, body))
            }
            _ => Some((200, body)),
        }
    }));
    let cache = folder("gebco-again");
    let go = AtomicBool::new(false);
    let cells = client(&base).tiles(&[tile(240, 60, 22)], &cache, &mut |_, _| {}, &go);
    assert_eq!(cells.unwrap()[0].len(), 1_440_000);
    assert_eq!(seen.lock().unwrap().len(), 3);
    let _ = std::fs::remove_dir_all(&cache);
}

/// The first answer stops half-way and the connection stays open.
#[test]
fn an_attempt_ends_when_nothing_comes_and_its_bytes_count_no_more() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let mut open = Vec::new();
        for (n, mut stream) in listener.incoming().map_while(Result::ok).enumerate() {
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                head.extend(byte);
            }
            let head = String::from_utf8(head).unwrap();
            let body = dap(head.split(' ').nth(1).unwrap());
            let length = body.len();
            let sent = if n == 0 { length / 2 } else { length };
            write!(
                stream,
                "HTTP/1.1 200 X\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            stream.write_all(&body[..sent]).unwrap();
            open.push(stream);
        }
    });
    let cache = folder("gebco-silent");
    let go = AtomicBool::new(false);
    let mut steps = Vec::new();
    let started = Instant::now();
    let cells = client(&base)
        // Longer than the progress is told apart, so that the loss is seen.
        .with_pauses(Duration::from_millis(400))
        .with_silence(Duration::from_millis(400))
        .tiles(
            &[tile(240, 60, 22)],
            &cache,
            &mut |done, total| steps.push((done, total)),
            &go,
        );
    assert_eq!(cells.unwrap()[0].len(), 1_440_000);
    assert!(started.elapsed() < Duration::from_secs(10));
    let half = steps.iter().map(|s| s.0).position(|n| n >= TILE_BYTES / 3);
    let back = steps[half.expect("half of it came")..]
        .windows(2)
        .any(|w| w[1].0 < w[0].0);
    assert!(back, "{steps:?}");
    assert!(steps.iter().all(|s| s.1 == TILE_BYTES));
    // Everything is done at the end and not before.
    let whole = steps.iter().filter(|s| s.0 == TILE_BYTES).count();
    assert_eq!((whole, steps.last()), (1, Some(&(TILE_BYTES, TILE_BYTES))));
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn a_kept_tile_that_is_read_is_as_new() {
    let (base, _) = serve(Arc::new(|_, target| Some((200, dap(target)))));
    let cache = folder("gebco-use");
    let go = AtomicBool::new(false);
    let read = || client(&base).tiles(&[tile(60, 3, 4)], &cache, &mut |_, _| {}, &go);
    read().unwrap();
    let path = cache.join("gebco-2026/60-03-04.tile");
    let hour = Duration::from_secs(3600);
    let file = std::fs::File::options().write(true).open(&path).unwrap();
    file.set_modified(SystemTime::now() - hour).unwrap();
    read().unwrap();
    let age = std::fs::metadata(&path)
        .unwrap()
        .modified()
        .unwrap()
        .elapsed();
    assert!(age.unwrap_or_default() < hour / 2);
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn what_cannot_succeed_is_not_tried_again_and_says_why() {
    let (base, seen) = serve(Arc::new(|_, _| {
        Some((
            400,
            b"Error {\n    code = 400;\n    message = \"Bad range\";\n};".to_vec(),
        ))
    }));
    let cache = folder("gebco-bad");
    let go = AtomicBool::new(false);
    let error = client(&base)
        .tiles(&[tile(240, 60, 22)], &cache, &mut |_, _| {}, &go)
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("HTTP 400: Error { code = 400; message = \"Bad range\"")
    );
    assert_eq!(seen.lock().unwrap().len(), 1);
    let none = client(&base).tiles(&[tile(240, 72, 0)], &cache, &mut |_, _| {}, &go);
    assert_eq!(none, Err(GebcoError::NoTile(tile(240, 72, 0))));
    let refused =
        client("http://127.0.0.1:1").tiles(&[tile(60, 0, 0)], &cache, &mut |_, _| {}, &go);
    assert!(matches!(refused, Err(GebcoError::Connection(_))));
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn a_cancel_is_answered_at_once_even_when_the_server_is_silent() {
    let (base, _) = serve(Arc::new(|_, _| None));
    let cache = folder("gebco-cancel");
    let stop = Arc::new(AtomicBool::new(false));
    let later = Arc::clone(&stop);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        later.store(true, Ordering::Relaxed);
    });
    let started = Instant::now();
    let result = client(&base).tiles(&[tile(240, 60, 22)], &cache, &mut |_, _| {}, &stop);
    assert_eq!(result, Err(GebcoError::Cancelled));
    assert!(started.elapsed() < Duration::from_secs(2));
    let _ = std::fs::remove_dir_all(&cache);
}

fn file<'a>(name: &'a str, content: &[u8]) -> RepoFile<'a> {
    let mut crc = flate2::Crc::new();
    crc.update(content);
    RepoFile {
        name,
        bytes: content.len() as u64,
        crc32: crc.sum(),
    }
}

#[test]
fn files_come_from_the_folder_the_seed_or_the_network() {
    let (base, seen) = serve(Arc::new(|_, target| match target {
        "/data/net.bin" => Some((200, vec![7; 200_000])),
        "/data/short.bin" => Some((200, vec![7; 99])),
        "/data/other.bin" => Some((200, vec![7; 50])),
        _ => Some((404, b"no such file".to_vec())),
    }));
    let url = format!("{base}/data");
    let (here, seed) = (folder("files"), folder("files-seed"));
    std::fs::write(here.join("have.bin"), [1; 10]).unwrap();
    std::fs::write(seed.join("seed.bin"), [2; 20]).unwrap();
    std::fs::write(seed.join("net.bin"), [3; 20]).unwrap(); // of another version
    let net = file("net.bin", &[7; 200_000]);
    let files = [file("have.bin", &[1; 10]), file("seed.bin", &[2; 20]), net];
    let go = AtomicBool::new(false);
    let mut steps = Vec::new();
    let mut log = |done, total| steps.push((done, total));
    ensure_files(&here, &files, Some(&seed), &url, &mut log, &go).unwrap();
    assert_eq!(std::fs::read(here.join("seed.bin")).unwrap(), [2; 20]);
    assert_eq!(
        std::fs::read(here.join("net.bin")).unwrap(),
        vec![7; 200_000]
    );
    assert_eq!(steps.first(), Some(&(0, 200_000)));
    assert_eq!(steps.last(), Some(&(200_000, 200_000)));
    // Nothing is left to do.
    ensure_files(&here, &files, None, &url, &mut |_, _| panic!(), &go).unwrap();
    assert_eq!(seen.lock().unwrap().len(), 1);

    // One that fails does not keep the others away, and its bytes will not come.
    std::fs::remove_file(here.join("net.bin")).unwrap();
    let short = file("short.bin", &[7; 100]);
    let files = [short, file("gone.bin", &[0; 5]), net];
    let mut steps = Vec::new();
    let mut log = |done, total| steps.push((done, total));
    let error = ensure_files(&here, &files, None, &url, &mut log, &go).unwrap_err();
    assert_eq!(error, "short.bin: 99 bytes instead of 100");
    assert_eq!(steps.first(), Some(&(0, 200_105)));
    assert_eq!(steps.last(), Some(&(200_000, 200_000)));
    assert!(here.join("net.bin").is_file() && !here.join("short.bin").exists());
    let other = [file("other.bin", &[8; 50])];
    let error = ensure_files(&here, &other, None, &url, &mut |_, _| {}, &go).unwrap_err();
    assert_eq!(error, "other.bin: damaged: the checksum is another");
    let stopped = ensure_files(
        &here,
        &files,
        None,
        &url,
        &mut |_, _| {},
        &AtomicBool::new(true),
    );
    assert_eq!(stopped, Err("cancelled".into()));
    let left = std::fs::read_dir(&here).unwrap().count();
    assert_eq!(left, 3, "no parts are left behind");
    for folder in [here, seed] {
        let _ = std::fs::remove_dir_all(folder);
    }
}

/// The size alone does not tell a damaged file.
#[test]
fn a_damaged_file_of_the_right_size_is_replaced() {
    let (base, seen) = serve(Arc::new(|_, _| Some((200, vec![7; 50]))));
    let (here, seed) = (folder("damaged"), folder("damaged-seed"));
    let (copied, fetched) = (file("copied.bin", &[2; 20]), file("net.bin", &[7; 50]));
    let files = [copied, fetched];
    let go = AtomicBool::new(false);
    std::fs::write(seed.join("copied.bin"), [2; 20]).unwrap();
    std::fs::write(seed.join("net.bin"), [0; 50]).unwrap();
    for (name, bytes) in [("copied.bin", 20), ("net.bin", 50)] {
        std::fs::write(here.join(name), vec![9; bytes]).unwrap();
    }
    ensure_files(&here, &files, Some(&seed), &base, &mut |_, _| {}, &go).unwrap();
    assert_eq!(std::fs::read(here.join("copied.bin")).unwrap(), [2; 20]);
    assert_eq!(std::fs::read(here.join("net.bin")).unwrap(), [7; 50]);
    assert_eq!(*seen.lock().unwrap(), ["/net.bin"]);

    // Without a replacement it is gone rather than wrong.
    std::fs::write(here.join("net.bin"), [9; 50]).unwrap();
    let nowhere = "http://127.0.0.1:1";
    ensure_files(&here, &files, None, nowhere, &mut |_, _| {}, &go).unwrap_err();
    assert!(!here.join("net.bin").exists() && here.join("copied.bin").is_file());
    for folder in [here, seed] {
        let _ = std::fs::remove_dir_all(folder);
    }
}

/// One tile of each kind from the real server (12 MB):
/// `cargo test -p qn-net --test gebco -- --ignored --nocapture`
#[test]
#[ignore = "network: fetches two tiles from GEBCO's server"]
fn the_real_server_gives_the_known_depths() {
    let cache = folder("gebco-real");
    let started = Instant::now();
    // 120–125° E, 20–25° N and 120–140° E, 10–30° N.
    let tiles = [tile(240, 60, 22), tile(60, 15, 5)];
    let cells = Gebco::default()
        .tiles(&tiles, &cache, &mut |_, _| {}, &AtomicBool::new(false))
        .unwrap();
    println!("{:.1} s", started.elapsed().as_secs_f64());
    // The coast at Hualien as in `fixtures/gebco/hualien.dods`.
    let (row, col) = (27_348 - 22 * 1200, 72_372 - 60 * 1200);
    assert_eq!(cells[0][row * 1200 + col..][..4], [68, 62, 57, 51]);
    // Every fourth cell of the same place.
    let (row, col) = ((27_350 - 5 * 4800 - 2) / 4, (72_374 - 15 * 4800 - 2) / 4);
    let same = cells[0][(27_350 - 22 * 1200) * 1200 + 72_374 - 60 * 1200];
    assert_eq!(cells[1][row * 1200 + col], same);
    let _ = std::fs::remove_dir_all(&cache);
}
