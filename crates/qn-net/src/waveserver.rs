//! Earthworm WaveServerV and Winston Wave Server (WWS) TCP client.
//!
//! Both Earthworm WaveServerV and USGS Winston Wave Server speak the same
//! ASCII command + binary TraceBuf2 wire protocol (default port 16022):
//! - `MENU: <id> SCNL\n` — lists available channels and their time bounds.
//! - `GETSCNLRAW: <id> <sta> <cha> <net> <loc> <t0> <t1>\n` — fetches raw
//!   TraceBuf2 packets decoded into [`qn_core::Trace`]s.
//! - `GETCHANNELS: <id> METADATA\n` — Winston extension returning station
//!   coordinates (`lat`, `lon`, `elev`).

use qn_core::{ChannelInfo, Epoch, Nslc, Station, StationId, Trace};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

/// Default port for Earthworm WaveServerV / Winston Wave Server.
pub const DEFAULT_WAVESERVER_PORT: u16 = 16022;

/// Maximum TraceBuf2 payload accepted for one `GETSCNLRAW` reply (64 MiB).
const MAX_RAW_BYTES: usize = 64 << 20;
const TRACEBUF2_HEADER_LEN: usize = 64;

/// Errors from WaveServerV / Winston clients.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum WaveServerError {
    #[error("I/O error: {0}")]
    Io(String),
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("server flag {0}")]
    ServerFlag(String),
}

/// One entry from a `MENU: <id> SCNL` reply.
#[derive(Clone, Debug, PartialEq)]
pub struct WaveMenuEntry {
    pub pinno: i32,
    pub nslc: Nslc,
    pub start: Epoch,
    pub end: Epoch,
    pub datatype: String,
}

/// Blocking TCP client for Earthworm WaveServerV and Winston Wave Server.
#[derive(Clone, Debug)]
pub struct WaveServerClient {
    addr: String,
    timeout: Duration,
}

impl WaveServerClient {
    /// Creates a client targeting `host:port` (appends `:16022` when port is omitted).
    pub fn new(addr: impl Into<String>) -> Self {
        let raw = addr.into();
        let trimmed = raw
            .trim()
            .trim_start_matches("wws://")
            .trim_start_matches("winston://")
            .trim_start_matches("earthworm://")
            .trim_start_matches("ew://");
        let addr = if trimmed.contains(':') || trimmed.is_empty() {
            trimmed.to_string()
        } else {
            format!("{trimmed}:{DEFAULT_WAVESERVER_PORT}")
        };
        Self {
            addr,
            timeout: Duration::from_secs(15),
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn addr(&self) -> &str {
        &self.addr
    }

    fn connect(&self) -> Result<TcpStream, WaveServerError> {
        let addrs: Vec<_> = self
            .addr
            .to_socket_addrs()
            .map_err(|e| WaveServerError::Io(format!("resolve {}: {e}", self.addr)))?
            .collect();
        let mut last_err = None;
        for sock in addrs {
            match TcpStream::connect_timeout(&sock, self.timeout) {
                Ok(stream) => {
                    let _ = stream.set_read_timeout(Some(self.timeout));
                    let _ = stream.set_write_timeout(Some(self.timeout));
                    return Ok(stream);
                }
                Err(e) => last_err = Some(e),
            }
        }
        Err(WaveServerError::Io(format!(
            "connect {}: {}",
            self.addr,
            last_err
                .map(|e| e.to_string())
                .unwrap_or_else(|| "no addresses".into())
        )))
    }

    /// Opens a [`WaveServerSession`] on a new connection. The session
    /// serializes requests on that connection and must be dropped at the
    /// end of the batch that uses it.
    pub fn session(&self) -> Result<WaveServerSession, WaveServerError> {
        let stream = self.connect()?;
        Ok(WaveServerSession {
            stream: Some(BufReader::new(stream)),
            next_id: 1,
        })
    }

    /// Queries `MENU: 1 SCNL` and parses every available channel entry.
    /// One-shot: opens a session and discards it.
    pub fn menu(&self) -> Result<Vec<WaveMenuEntry>, WaveServerError> {
        self.session()?.menu()
    }

    /// Queries Winston's `GETCHANNELS: 1 METADATA` extension for station coordinates.
    /// Plain Earthworm WaveServerV servers do not implement this command, in which
    /// case callers should treat errors gracefully as empty metadata.
    /// One-shot: opens a session and discards it.
    pub fn winston_channels(&self) -> Result<Vec<Station>, WaveServerError> {
        self.session()?.winston_channels()
    }

    /// Fetches raw TraceBuf2 packets for `nslc` over `[t0, t1]` via `GETSCNLRAW`.
    /// One-shot: opens a session and discards it.
    pub fn get_raw(
        &self,
        nslc: &Nslc,
        t0: Epoch,
        t1: Epoch,
    ) -> Result<Vec<Trace>, WaveServerError> {
        if !(t0.is_finite() && t1.is_finite() && t1 > t0) {
            return Ok(Vec::new());
        }
        self.session()?.get_raw(nslc, t0, t1)
    }
}

/// A single TCP connection to a WaveServer, reused for a batch of requests.
///
/// Replies to `MENU`, `GETSCNLRAW` and `GETCHANNELS` echo the request id
/// supplied in the command as their first token. Session requests therefore
/// use monotonically increasing ids and every reply is checked against the
/// id that was sent; a mismatch is a protocol error and poisons the
/// session. The check is only possible because the echo is present in the
/// wire format.
///
/// A session is strictly serial: each request is fully read before the next
/// is sent. On any error other than a benign no-data flag
/// (`FL`/`FR`/`FG`/`FN`/`FB`), the session is poisoned — the socket is
/// dropped and further calls fail — so a caller must discard it and open a
/// fresh session for the next request. Benign no-data replies leave the
/// session usable.
pub struct WaveServerSession {
    stream: Option<BufReader<TcpStream>>,
    next_id: u64,
}

impl WaveServerSession {
    /// Opens a session against `client`'s target. Equivalent to
    /// `client.session()`.
    pub fn new(client: &WaveServerClient) -> Result<Self, WaveServerError> {
        client.session()
    }

    fn poison(&mut self) {
        self.stream = None;
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    fn request_header(&mut self, cmd: &[u8]) -> Result<String, WaveServerError> {
        let Some(reader) = self.stream.as_mut() else {
            return Err(WaveServerError::Protocol(
                "WaveServer session is closed".into(),
            ));
        };
        if reader.get_mut().write_all(cmd).is_err() {
            self.poison();
            return Err(WaveServerError::Io("write to WaveServer failed".into()));
        }
        let mut line = String::new();
        if reader.read_line(&mut line).is_err() {
            self.poison();
            return Err(WaveServerError::Io(
                "read of WaveServer reply failed".into(),
            ));
        }
        Ok(line)
    }

    pub fn menu(&mut self) -> Result<Vec<WaveMenuEntry>, WaveServerError> {
        let id = self.alloc_id();
        let header = self.request_header(&format!("MENU: {id} SCNL\n").into_bytes())?;
        if header.trim().is_empty() {
            self.poison();
            return Err(WaveServerError::Protocol("empty MENU reply".into()));
        }
        if header_is_bad_id(&header, id) {
            self.poison();
            return Err(WaveServerError::Protocol(
                "MENU reply request id mismatch".into(),
            ));
        }
        match parse_menu_scnl(&header) {
            Ok(v) => Ok(v),
            Err(e) => {
                self.poison();
                Err(e)
            }
        }
    }

    pub fn winston_channels(&mut self) -> Result<Vec<Station>, WaveServerError> {
        let id = self.alloc_id();
        let header = self.request_header(&format!("GETCHANNELS: {id} METADATA\n").into_bytes())?;
        if header_is_bad_id(&header, id) {
            self.poison();
            return Err(WaveServerError::Protocol(
                "GETCHANNELS reply request id mismatch".into(),
            ));
        }
        let tokens: Vec<&str> = header.split_whitespace().collect();
        let count: usize = match tokens.get(1).and_then(|s| s.parse().ok()) {
            Some(v) => v,
            None => {
                self.poison();
                return Err(WaveServerError::Protocol(format!(
                    "unexpected GETCHANNELS reply: {}",
                    header.trim()
                )));
            }
        };
        let mut lines = Vec::with_capacity(count.min(100_000));
        let mut hit_eof = false;
        for _ in 0..count.min(100_000) {
            let mut row = String::new();
            match self.stream.as_mut() {
                Some(r) => match r.read_line(&mut row) {
                    Ok(0) => {
                        hit_eof = true;
                        break;
                    }
                    Ok(_) => lines.push(row),
                    Err(_) => {
                        self.poison();
                        return Err(WaveServerError::Io(
                            "read of GETCHANNELS reply failed".into(),
                        ));
                    }
                },
                None => {
                    self.poison();
                    return Err(WaveServerError::Io(
                        "read of GETCHANNELS reply failed".into(),
                    ));
                }
            }
        }
        if hit_eof {
            self.poison();
        }
        Ok(parse_winston_metadata(&lines))
    }

    pub fn get_raw(
        &mut self,
        nslc: &Nslc,
        t0: Epoch,
        t1: Epoch,
    ) -> Result<Vec<Trace>, WaveServerError> {
        if !(t0.is_finite() && t1.is_finite() && t1 > t0) {
            return Ok(Vec::new());
        }
        let loc = if nslc.loc.is_empty() {
            "--"
        } else {
            nslc.loc.as_str()
        };
        let id = self.alloc_id();
        let cmd = format!(
            "GETSCNLRAW: {id} {} {} {} {} {:.3} {:.3}\n",
            nslc.sta, nslc.cha, nslc.net, loc, t0, t1
        );
        let header = self.request_header(cmd.as_bytes())?;
        if header_is_bad_id(&header, id) {
            self.poison();
            return Err(WaveServerError::Protocol(
                "GETSCNLRAW reply request id mismatch".into(),
            ));
        }
        let tokens: Vec<&str> = header.split_whitespace().collect();
        // Format: reqid pinno sta cha net loc flag [datatype start end nbytes]
        if tokens.len() < 7 {
            self.poison();
            return Err(WaveServerError::Protocol(format!(
                "short GETSCNLRAW reply: {}",
                header.trim()
            )));
        }
        let flag = tokens[6];
        match flag {
            "F" => {}
            // Standard no-data / out-of-range flags: return empty without failing.
            "FL" | "FR" | "FG" | "FN" | "FB" => return Ok(Vec::new()),
            other => {
                self.poison();
                return Err(WaveServerError::ServerFlag(other.to_string()));
            }
        }
        let nbytes: usize = tokens.get(10).and_then(|s| s.parse().ok()).ok_or_else(|| {
            WaveServerError::Protocol(format!("missing byte count in: {}", header.trim()))
        })?;
        if nbytes == 0 {
            return Ok(Vec::new());
        }
        if nbytes > MAX_RAW_BYTES {
            self.poison();
            return Err(WaveServerError::Protocol(format!(
                "GETSCNLRAW reply too large ({nbytes} bytes)"
            )));
        }
        let mut buf = vec![0u8; nbytes];
        let payload_read = match self.stream.as_mut() {
            Some(r) => r.read_exact(&mut buf),
            None => Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionAborted,
                "WaveServer session is closed",
            )),
        };
        if payload_read.is_err() {
            self.poison();
            return Err(WaveServerError::Io(
                "read of GETSCNLRAW payload failed".into(),
            ));
        }
        match parse_tracebuf2_stream(&buf) {
            Ok(v) => Ok(v),
            Err(e) => {
                self.poison();
                Err(e)
            }
        }
    }
}

fn header_is_bad_id(header: &str, id: u64) -> bool {
    // Only a numeric request id that disagrees with the request counts as
    // an id mismatch; non-numeric garbage falls through to the reply
    // parsers, which reject it with their usual errors.
    match header
        .split_whitespace()
        .next()
        .and_then(|t| t.parse::<u64>().ok())
    {
        Some(other) => other != id,
        None => false,
    }
}

/// Parses a `MENU: <id> SCNL` reply line.
/// Format: `<req_id> <pinno> <sta> <cha> <net> <loc> <start> <end> <dtype> ...`
fn parse_menu_scnl(line: &str) -> Result<Vec<WaveMenuEntry>, WaveServerError> {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    if tokens.is_empty() {
        return Err(WaveServerError::Protocol("empty MENU reply".into()));
    }
    let mut out = Vec::new();
    let mut i = 1; // skip request id
    while i + 8 <= tokens.len() {
        let Ok(pinno) = tokens[i].parse::<i32>() else {
            break;
        };
        let sta = tokens[i + 1];
        let cha = tokens[i + 2];
        let net = tokens[i + 3];
        let loc = if tokens[i + 4] == "--" {
            ""
        } else {
            tokens[i + 4]
        };
        let start = tokens[i + 5].parse::<f64>().unwrap_or(0.0);
        let end = tokens[i + 6].parse::<f64>().unwrap_or(0.0);
        let datatype = tokens[i + 7].to_string();
        if !net.is_empty() && !sta.is_empty() && !cha.is_empty() {
            out.push(WaveMenuEntry {
                pinno,
                nslc: Nslc::new(net, sta, loc, cha),
                start,
                end,
                datatype,
            });
        }
        i += 8;
    }
    Ok(out)
}

/// Parses Winston `GETCHANNELS: <id> METADATA` rows into [`Station`] entries.
/// Each row is colon-delimited:
/// `sid:STA$CHA$NET[$LOC]:start:end:lon:lat:height:alias:unit:...`
fn parse_winston_metadata(lines: &[String]) -> Vec<Station> {
    let mut map: BTreeMap<StationId, Station> = BTreeMap::new();
    for line in lines {
        let fields: Vec<&str> = line.trim().split(':').collect();
        if fields.len() < 7 {
            continue;
        }
        let code_parts: Vec<&str> = fields[1].split('$').collect();
        let (sta, cha, net, loc) = match code_parts.as_slice() {
            [sta, cha, net] => (*sta, *cha, *net, ""),
            [sta, cha, net, loc] => (*sta, *cha, *net, if *loc == "--" { "" } else { *loc }),
            _ => continue,
        };
        if net.is_empty() || sta.is_empty() || cha.is_empty() {
            continue;
        }
        let lon = fields[4].parse::<f64>().unwrap_or(f64::NAN);
        let lat = fields[5].parse::<f64>().unwrap_or(f64::NAN);
        let elev = fields[6].parse::<f64>().unwrap_or(0.0);
        if !(lat.is_finite()
            && lon.is_finite()
            && (-90.0..=90.0).contains(&lat)
            && (-180.0..=180.0).contains(&lon))
        {
            continue;
        }
        let id = StationId::new(net, sta);
        let entry = map.entry(id.clone()).or_insert_with(|| Station {
            id,
            name: sta.to_string(),
            lat,
            lon,
            elev_m: if elev.is_finite() { elev } else { 0.0 },
            channels: Vec::new(),
        });
        if !entry.channels.iter().any(|c| c.loc == loc && c.cha == cha) {
            entry.channels.push(ChannelInfo {
                loc: loc.to_string(),
                cha: cha.to_string(),
                ..Default::default()
            });
        }
    }
    map.into_values().collect()
}

/// Decodes a sequence of concatenated Earthworm TraceBuf2 packets into [`Trace`]s.
fn parse_tracebuf2_stream(bytes: &[u8]) -> Result<Vec<Trace>, WaveServerError> {
    let mut offset = 0usize;
    let mut traces = Vec::new();
    while offset + TRACEBUF2_HEADER_LEN <= bytes.len() {
        let hdr = &bytes[offset..offset + TRACEBUF2_HEADER_LEN];
        let dtype = read_cstr(&hdr[57..60]);
        let (be, sample_bytes, kind) = match dtype.as_str() {
            "s2" => (true, 2usize, SampleKind::I16),
            "i2" => (false, 2usize, SampleKind::I16),
            "s4" => (true, 4usize, SampleKind::I32),
            "i4" => (false, 4usize, SampleKind::I32),
            "t4" => (true, 4usize, SampleKind::F32),
            "f4" => (false, 4usize, SampleKind::F32),
            "t8" => (true, 8usize, SampleKind::F64),
            "f8" => (false, 8usize, SampleKind::F64),
            other => {
                return Err(WaveServerError::Protocol(format!(
                    "unsupported TraceBuf2 datatype '{other}'"
                )));
            }
        };
        let nsamp = read_i32(&hdr[4..8], be);
        if nsamp < 0 {
            return Err(WaveServerError::Protocol(format!(
                "negative TraceBuf2 sample count: {nsamp}"
            )));
        }
        let nsamp = nsamp as usize;
        let payload_len = nsamp.saturating_mul(sample_bytes);
        let end = offset + TRACEBUF2_HEADER_LEN + payload_len;
        if end > bytes.len() {
            break;
        }
        let start = read_f64(&hdr[8..16], be);
        let rate = read_f64(&hdr[24..32], be);
        let sta = read_cstr(&hdr[32..39]);
        let net = read_cstr(&hdr[39..48]);
        let cha = read_cstr(&hdr[48..52]);
        let loc_raw = read_cstr(&hdr[52..55]);
        let loc = if loc_raw == "--" {
            ""
        } else {
            loc_raw.as_str()
        };

        let raw = &bytes[offset + TRACEBUF2_HEADER_LEN..end];
        let mut data: Vec<f32> = Vec::with_capacity(nsamp);
        for chunk in raw.chunks_exact(sample_bytes) {
            let val = match kind {
                SampleKind::I16 => read_i16(chunk, be) as f32,
                SampleKind::I32 => read_i32(chunk, be) as f32,
                SampleKind::F32 => read_f32(chunk, be),
                SampleKind::F64 => read_f64(chunk, be) as f32,
            };
            data.push(val);
        }
        if !data.is_empty() && start.is_finite() && rate.is_finite() && rate > 0.0 {
            traces.push(Trace {
                nslc: Nslc::new(&net, &sta, loc, &cha),
                start,
                rate,
                data: data.into(),
            });
        }
        offset = end;
    }
    Ok(traces)
}

#[derive(Clone, Copy)]
enum SampleKind {
    I16,
    I32,
    F32,
    F64,
}

fn read_cstr(slice: &[u8]) -> String {
    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    String::from_utf8_lossy(&slice[..end]).trim().to_string()
}

fn read_i16(b: &[u8], be: bool) -> i16 {
    let arr = [b[0], b[1]];
    if be {
        i16::from_be_bytes(arr)
    } else {
        i16::from_le_bytes(arr)
    }
}

fn read_i32(b: &[u8], be: bool) -> i32 {
    let arr = [b[0], b[1], b[2], b[3]];
    if be {
        i32::from_be_bytes(arr)
    } else {
        i32::from_le_bytes(arr)
    }
}

fn read_f32(b: &[u8], be: bool) -> f32 {
    let arr = [b[0], b[1], b[2], b[3]];
    if be {
        f32::from_be_bytes(arr)
    } else {
        f32::from_le_bytes(arr)
    }
}

fn read_f64(b: &[u8], be: bool) -> f64 {
    let arr = [b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]];
    if be {
        f64::from_be_bytes(arr)
    } else {
        f64::from_le_bytes(arr)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    fn make_tracebuf2_i4(
        net: &str,
        sta: &str,
        loc: &str,
        cha: &str,
        start: f64,
        rate: f64,
        samples: &[i32],
    ) -> Vec<u8> {
        let mut buf = vec![0u8; TRACEBUF2_HEADER_LEN + samples.len() * 4];
        buf[4..8].copy_from_slice(&(samples.len() as i32).to_le_bytes());
        buf[8..16].copy_from_slice(&start.to_le_bytes());
        let end = start + (samples.len().saturating_sub(1) as f64) / rate;
        buf[16..24].copy_from_slice(&end.to_le_bytes());
        buf[24..32].copy_from_slice(&rate.to_le_bytes());
        buf[32..32 + sta.len()].copy_from_slice(sta.as_bytes());
        buf[39..39 + net.len()].copy_from_slice(net.as_bytes());
        buf[48..48 + cha.len()].copy_from_slice(cha.as_bytes());
        let loc_str = if loc.is_empty() { "--" } else { loc };
        buf[52..52 + loc_str.len()].copy_from_slice(loc_str.as_bytes());
        buf[55..57].copy_from_slice(b"20");
        buf[57..59].copy_from_slice(b"i4");
        for (i, &s) in samples.iter().enumerate() {
            let off = TRACEBUF2_HEADER_LEN + i * 4;
            buf[off..off + 4].copy_from_slice(&s.to_le_bytes());
        }
        buf
    }

    #[test]
    fn parses_menu_and_winston_metadata() {
        let entries = parse_menu_scnl("1 101 NACB BHZ TW -- 1700000000.0 1700003600.0 s4 102 TATO BHZ IU 00 1700000000.0 1700003600.0 i4\n").unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].nslc, Nslc::new("TW", "NACB", "", "BHZ"));
        assert_eq!(entries[1].nslc, Nslc::new("IU", "TATO", "00", "BHZ"));

        let stations = parse_winston_metadata(&[
            "1:NACB$BHZ$TW$--:1700000000:1700003600:121.59:24.17:150.0::counts\n".into(),
            "2:NACB$BHN$TW$--:1700000000:1700003600:121.59:24.17:150.0::counts\n".into(),
        ]);
        assert_eq!(stations.len(), 1);
        assert_eq!(stations[0].id, StationId::new("TW", "NACB"));
        assert_eq!(stations[0].channels.len(), 2);
    }

    /// Serves one scripted reply per connection; returns the address and the
    /// command lines seen.
    fn scripted_server(replies: Vec<Vec<u8>>) -> (String, thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let server = thread::spawn(move || {
            let mut seen = Vec::new();
            for reply in replies {
                let (mut sock, _) = listener.accept().unwrap();
                sock.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut reader = BufReader::new(sock.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                seen.push(line);
                sock.write_all(&reply).unwrap();
            }
            seen
        });
        (addr, server)
    }

    #[test]
    fn tcp_replies_flags_and_errors() {
        let payload = make_tracebuf2_i4("TW", "NACB", "", "BHZ", 1_700_000_100.0, 20.0, &[1, 2]);
        let mut raw_ok = format!(
            "1 101 NACB BHZ TW -- F i4 1700000100.0 1700000100.05 {}\n",
            payload.len()
        )
        .into_bytes();
        raw_ok.extend_from_slice(&payload);
        let mut truncated = b"1 101 NACB BHZ TW -- F i4 1 2 100\n".to_vec();
        truncated.extend_from_slice(&payload[..10]);
        let (addr, server) = scripted_server(vec![
            b"1 2\n\
              1:NACB$BHZ$TW$--:1700000000:1700003600:121.59:24.17:150.0::counts\n\
              2:TATO$BHZ$IU$00:1700000000:1700003600:121.49:24.97:160.0::counts\n"
                .to_vec(),
            b"1 5\n1:NACB$BHZ$TW:0:0:121.59:24.17:150.0::counts\n".to_vec(),
            b"ERROR\n".to_vec(),
            b"".to_vec(),
            raw_ok,
            b"1 101 NACB BHZ TW 00 FL\n".to_vec(),
            b"1 101 NACB BHZ TW -- FX\n".to_vec(),
            b"1 101 NACB\n".to_vec(),
            b"1 101 NACB BHZ TW -- F i4 1 2\n".to_vec(),
            b"1 101 NACB BHZ TW -- F i4 1 2 0\n".to_vec(),
            format!("1 101 NACB BHZ TW -- F i4 1 2 {}\n", MAX_RAW_BYTES + 1).into_bytes(),
            truncated,
        ]);
        let client = WaveServerClient::new(addr.as_str()).with_timeout(Duration::from_secs(5));
        let nacb = Nslc::new("TW", "NACB", "", "BHZ");
        let nacb00 = Nslc::new("TW", "NACB", "00", "BHZ");
        let (t0, t1) = (1_700_000_000.0, 1_700_000_200.5);

        let stations = client.winston_channels().unwrap();
        let ids: Vec<String> = stations
            .iter()
            .map(|s| format!("{}.{}", s.id.net, s.id.sta))
            .collect();
        assert_eq!(ids, ["IU.TATO", "TW.NACB"]);
        assert_eq!(stations[0].channels[0].loc, "00");
        // Fewer rows than announced: what arrived is kept.
        assert_eq!(client.winston_channels().unwrap().len(), 1);
        assert_eq!(
            client.winston_channels(),
            Err(WaveServerError::Protocol(
                "unexpected GETCHANNELS reply: ERROR".into()
            ))
        );
        assert_eq!(
            client.menu(),
            Err(WaveServerError::Protocol("empty MENU reply".into()))
        );
        let traces = client.get_raw(&nacb, t0, t1).unwrap();
        assert_eq!(traces.len(), 1);
        assert_eq!(traces[0].data, vec![1.0f32, 2.0]);
        assert_eq!(client.get_raw(&nacb00, t0, t1), Ok(vec![]));
        assert_eq!(
            client.get_raw(&nacb, t0, t1),
            Err(WaveServerError::ServerFlag("FX".into()))
        );
        assert_eq!(
            client.get_raw(&nacb, t0, t1),
            Err(WaveServerError::Protocol(
                "short GETSCNLRAW reply: 1 101 NACB".into()
            ))
        );
        assert_eq!(
            client.get_raw(&nacb, t0, t1),
            Err(WaveServerError::Protocol(
                "missing byte count in: 1 101 NACB BHZ TW -- F i4 1 2".into()
            ))
        );
        assert_eq!(client.get_raw(&nacb, t0, t1), Ok(vec![]));
        assert_eq!(
            client.get_raw(&nacb, t0, t1),
            Err(WaveServerError::Protocol(format!(
                "GETSCNLRAW reply too large ({} bytes)",
                MAX_RAW_BYTES + 1
            )))
        );
        assert!(matches!(
            client.get_raw(&nacb, t0, t1),
            Err(WaveServerError::Io(_))
        ));

        let seen = server.join().unwrap();
        assert_eq!(seen[0], "GETCHANNELS: 1 METADATA\n");
        assert_eq!(seen[3], "MENU: 1 SCNL\n");
        assert_eq!(
            seen[4],
            "GETSCNLRAW: 1 NACB BHZ TW -- 1700000000.000 1700000200.500\n"
        );
        assert_eq!(
            seen[5],
            "GETSCNLRAW: 1 NACB BHZ TW 00 1700000000.000 1700000200.500\n"
        );
        assert_eq!(seen.len(), 12);
    }

    #[test]
    fn connect_and_window_errors() {
        let free = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().to_string()
        };
        let client = WaveServerClient::new(free.as_str()).with_timeout(Duration::from_secs(2));
        // An empty or reversed window returns nothing without connecting.
        let nacb = Nslc::new("TW", "NACB", "", "BHZ");
        assert_eq!(client.get_raw(&nacb, 10.0, 10.0), Ok(vec![]));
        assert_eq!(client.get_raw(&nacb, f64::NAN, 10.0), Ok(vec![]));
        let io_msg = |e: WaveServerError| match e {
            WaveServerError::Io(msg) => msg,
            other => panic!("{other:?}"),
        };
        let refused = format!("connect {free}: ");
        let msg = io_msg(client.menu().unwrap_err());
        assert!(msg.starts_with(&refused), "{msg}");
        let msg = io_msg(client.winston_channels().unwrap_err());
        assert!(msg.starts_with(&refused), "{msg}");
        let msg = io_msg(client.get_raw(&nacb, 0.0, 1.0).unwrap_err());
        assert!(msg.starts_with(&refused), "{msg}");
        let bad = WaveServerClient::new("127.0.0.1:notaport");
        let msg = io_msg(bad.menu().unwrap_err());
        assert!(msg.starts_with("resolve 127.0.0.1:notaport: "), "{msg}");
        assert_eq!(WaveServerClient::new(" ew://host ").addr(), "host:16022");
        assert_eq!(WaveServerClient::new("wws://host:1").addr(), "host:1");
    }

    #[test]
    fn round_trips_tcp_menu_and_getscnlraw() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let payload = make_tracebuf2_i4(
            "TW",
            "NACB",
            "",
            "BHZ",
            1_700_000_100.0,
            20.0,
            &[10, -20, 30, 40],
        );
        let payload_clone = payload.clone();

        let server = thread::spawn(move || {
            for _ in 0..2 {
                let (mut sock, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(sock.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line.starts_with("MENU:") {
                    sock.write_all(b"1 101 NACB BHZ TW -- 1700000000.0 1700003600.0 i4\n")
                        .unwrap();
                } else if line.starts_with("GETSCNLRAW:") {
                    let hdr = format!(
                        "1 101 NACB BHZ TW -- F i4 1700000100.0 1700000100.15 {}\n",
                        payload_clone.len()
                    );
                    sock.write_all(hdr.as_bytes()).unwrap();
                    sock.write_all(&payload_clone).unwrap();
                }
            }
        });

        let client = WaveServerClient::new(&addr).with_timeout(Duration::from_secs(5));
        let menu = client.menu().unwrap();
        assert_eq!(menu.len(), 1);
        assert_eq!(menu[0].nslc, Nslc::new("TW", "NACB", "", "BHZ"));

        let traces = client
            .get_raw(
                &Nslc::new("TW", "NACB", "", "BHZ"),
                1_700_000_000.0,
                1_700_000_200.0,
            )
            .unwrap();
        assert_eq!(traces.len(), 1);
        assert_eq!(traces[0].nslc, Nslc::new("TW", "NACB", "", "BHZ"));
        assert_eq!(traces[0].data, vec![10.0f32, -20.0, 30.0, 40.0]);
        server.join().unwrap();
    }

    /// Persistent WaveServer mock: serves MENU and GETSCNLRAW on one
    /// connection, echoing the request id. NACB gets a payload, other
    /// stations get `FN`. Returns the address plus shared counters.
    fn multi_request_server() -> (
        String,
        std::sync::Arc<std::sync::atomic::AtomicUsize>,
        std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let conns = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let (conns2, seen2) = (conns.clone(), seen.clone());
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                conns2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut writer = match stream.try_clone() {
                    Ok(w) => w,
                    Err(_) => continue,
                };
                let mut reader = BufReader::new(stream);
                loop {
                    let mut line = String::new();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                    seen2.lock().unwrap().push(line.clone());
                    let tokens: Vec<&str> = line.split_whitespace().collect();
                    let req_id = tokens
                        .get(1)
                        .and_then(|s| s.parse::<u64>().ok())
                        .unwrap_or(0);
                    if line.starts_with("MENU:") {
                        let resp =
                            format!("{req_id} 101 NACB BHZ TW -- 1700000000.0 1700003600.0 i4\n");
                        if writer.write_all(resp.as_bytes()).is_err() {
                            break;
                        }
                    } else if line.starts_with("GETSCNLRAW:") {
                        let sta = tokens.get(2).copied().unwrap_or("");
                        if sta == "NACB" {
                            let payload = make_tracebuf2_i4(
                                "TW",
                                "NACB",
                                "",
                                "BHZ",
                                1_700_000_100.0,
                                20.0,
                                &[7, 8],
                            );
                            let mut out = format!(
                                "{req_id} 101 NACB BHZ TW -- F i4 1700000100.0 1700000100.05 {}\n",
                                payload.len()
                            )
                            .into_bytes();
                            out.extend_from_slice(&payload);
                            if writer.write_all(&out).is_err() {
                                break;
                            }
                        } else {
                            let resp = format!("{req_id} 101 {sta} BHZ TW -- FN\n");
                            if writer.write_all(resp.as_bytes()).is_err() {
                                break;
                            }
                        }
                    } else {
                        break;
                    }
                }
            }
        });
        (addr, conns, seen)
    }

    #[test]
    fn session_reuses_one_connection_for_menu_and_multiple_getscnlraw() {
        let (addr, conns, seen) = multi_request_server();
        let client = WaveServerClient::new(&addr).with_timeout(Duration::from_secs(5));
        let mut session = WaveServerSession::new(&client).unwrap();
        assert_eq!(session.menu().unwrap().len(), 1);
        let nacb = Nslc::new("TW", "NACB", "", "BHZ");
        assert_eq!(
            session
                .get_raw(&nacb, 1_700_000_000.0, 1_700_000_200.0)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            session
                .get_raw(&nacb, 1_700_000_000.0, 1_700_000_200.0)
                .unwrap()
                .len(),
            1
        );
        drop(session);
        assert_eq!(conns.load(std::sync::atomic::Ordering::SeqCst), 1);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 3);
        assert!(seen[0].starts_with("MENU: 1 "));
        assert!(seen[1].starts_with("GETSCNLRAW: 2 "));
        assert!(seen[2].starts_with("GETSCNLRAW: 3 "));
    }

    #[test]
    fn session_survives_benign_no_data_flag() {
        let (addr, conns, _seen) = multi_request_server();
        let client = WaveServerClient::new(&addr).with_timeout(Duration::from_secs(5));
        let mut session = WaveServerSession::new(&client).unwrap();
        let none = Nslc::new("TW", "NONE", "", "BHZ");
        assert!(
            session
                .get_raw(&none, 1_700_000_000.0, 1_700_000_200.0)
                .unwrap()
                .is_empty()
        );
        let nacb = Nslc::new("TW", "NACB", "", "BHZ");
        assert_eq!(
            session
                .get_raw(&nacb, 1_700_000_000.0, 1_700_000_200.0)
                .unwrap()
                .len(),
            1
        );
        drop(session);
        assert_eq!(conns.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn session_id_mismatch_poisons_and_next_session_is_fresh() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let conns = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let conns2 = conns.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let n = conns2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut writer = match stream.try_clone() {
                    Ok(w) => w,
                    Err(_) => continue,
                };
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() || line.is_empty() {
                    continue;
                }
                if n == 0 {
                    // Wrong request id: client must reject and poison.
                    let resp = "999 101 NACB BHZ TW -- F i4 1 2 0\n";
                    let _ = writer.write_all(resp.as_bytes());
                } else {
                    let payload =
                        make_tracebuf2_i4("TW", "NACB", "", "BHZ", 1_700_000_100.0, 20.0, &[1]);
                    let mut out = format!(
                        "1 101 NACB BHZ TW -- F i4 1700000100.0 1700000100.05 {}\n",
                        payload.len()
                    )
                    .into_bytes();
                    out.extend_from_slice(&payload);
                    let _ = writer.write_all(&out);
                }
            }
        });
        let client = WaveServerClient::new(&addr).with_timeout(Duration::from_secs(5));
        let nacb = Nslc::new("TW", "NACB", "", "BHZ");
        let mut session = WaveServerSession::new(&client).unwrap();
        assert!(
            session
                .get_raw(&nacb, 1_700_000_000.0, 1_700_000_200.0)
                .is_err()
        );
        drop(session);
        // A fresh session against a compliant server succeeds.
        assert_eq!(
            client
                .get_raw(&nacb, 1_700_000_000.0, 1_700_000_200.0)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(conns.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[test]
    fn session_eof_mid_batch_poisons_and_next_session_is_fresh() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let conns = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let conns2 = conns.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let n = conns2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut writer = match stream.try_clone() {
                    Ok(w) => w,
                    Err(_) => continue,
                };
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() || line.is_empty() {
                    continue;
                }
                if n == 0 {
                    // Serve MENU once, then drop the connection on the
                    // next request (simulated EOF mid-batch).
                    if line.starts_with("MENU:") {
                        let _ = writer
                            .write_all(b"1 101 NACB BHZ TW -- 1700000000.0 1700003600.0 i4\n");
                        // Drain one more request, then close.
                        let mut second = String::new();
                        let _ = reader.read_line(&mut second);
                    }
                } else {
                    let payload =
                        make_tracebuf2_i4("TW", "NACB", "", "BHZ", 1_700_000_100.0, 20.0, &[1]);
                    let mut out = format!(
                        "1 101 NACB BHZ TW -- F i4 1700000100.0 1700000100.05 {}\n",
                        payload.len()
                    )
                    .into_bytes();
                    out.extend_from_slice(&payload);
                    let _ = writer.write_all(&out);
                }
            }
        });
        let client = WaveServerClient::new(&addr).with_timeout(Duration::from_secs(5));
        let nacb = Nslc::new("TW", "NACB", "", "BHZ");
        let mut session = WaveServerSession::new(&client).unwrap();
        assert_eq!(session.menu().unwrap().len(), 1);
        assert!(
            session
                .get_raw(&nacb, 1_700_000_000.0, 1_700_000_200.0)
                .is_err()
        );
        drop(session);
        assert_eq!(
            client
                .get_raw(&nacb, 1_700_000_000.0, 1_700_000_200.0)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(conns.load(std::sync::atomic::Ordering::SeqCst), 2);
    }
}
