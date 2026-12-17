use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

const MAX_WAL_BYTES: u64 = 32 * 1024 * 1024;
const MAX_WAL_FRAMES: usize = 4096;

fn wal_checksum(data: &[u8], big_endian: bool, init: (u32, u32)) -> (u32, u32) {
    let (mut s0, mut s1) = init;
    for chunk in data.chunks_exact(8) {
        let (x0, x1) = if big_endian {
            (
                u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]),
                u32::from_be_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]),
            )
        } else {
            (
                u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]),
                u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]),
            )
        };
        s0 = s0.wrapping_add(x0).wrapping_add(s1);
        s1 = s1.wrapping_add(x1).wrapping_add(s0);
    }
    (s0, s1)
}

pub(crate) fn load_wal_overlay(db_path: &Path, page_size: usize) -> HashMap<u32, Vec<u8>> {
    let mut overlay = HashMap::new();
    let mut os = OsString::from(db_path.as_os_str());
    os.push("-wal");
    let wal_path = PathBuf::from(os);
    let Ok(meta) = std::fs::metadata(&wal_path) else { return overlay; };
    if !meta.is_file() || meta.len() < 32 || meta.len() > MAX_WAL_BYTES {
        return overlay;
    }
    let Ok(raw) = std::fs::read(&wal_path) else { return overlay; };
    if raw.len() < 32 {
        return overlay;
    }
    let magic = u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]);
    let big_endian = match magic {
        0x377f_0682 => false,
        0x377f_0683 => true,
        _ => return overlay,
    };
    let ver = u32::from_be_bytes([raw[4], raw[5], raw[6], raw[7]]);
    let wps = u32::from_be_bytes([raw[8], raw[9], raw[10], raw[11]]) as usize;
    if ver != 3_007_000 || wps != page_size {
        return overlay;
    }
    let salt1 = u32::from_be_bytes([raw[16], raw[17], raw[18], raw[19]]);
    let salt2 = u32::from_be_bytes([raw[20], raw[21], raw[22], raw[23]]);
    let hc = (
        u32::from_be_bytes([raw[24], raw[25], raw[26], raw[27]]),
        u32::from_be_bytes([raw[28], raw[29], raw[30], raw[31]]),
    );
    let mut cksum = wal_checksum(&raw[..24], big_endian, (0, 0));
    if cksum != hc {
        return overlay;
    }
    let stride = 24 + page_size;
    let mut off = 32usize;
    let mut pending = Vec::new();
    let mut frames = 0usize;
    while off + stride <= raw.len() && frames < MAX_WAL_FRAMES {
        let f = &raw[off..off + stride];
        let pg_no = u32::from_be_bytes([f[0], f[1], f[2], f[3]]);
        let commit = u32::from_be_bytes([f[4], f[5], f[6], f[7]]);
        let fs1 = u32::from_be_bytes([f[8], f[9], f[10], f[11]]);
        let fs2 = u32::from_be_bytes([f[12], f[13], f[14], f[15]]);
        if pg_no == 0 || fs1 != salt1 || fs2 != salt2 {
            break;
        }
        cksum = wal_checksum(&f[..8], big_endian, cksum);
        cksum = wal_checksum(&f[24..], big_endian, cksum);
        let fc = (
            u32::from_be_bytes([f[16], f[17], f[18], f[19]]),
            u32::from_be_bytes([f[20], f[21], f[22], f[23]]),
        );
        if cksum != fc {
            break;
        }
        pending.push((pg_no, f[24..].to_vec()));
        if commit > 0 {
            for (p, data) in pending.drain(..) {
                overlay.insert(p, data);
            }
        }
        off += stride;
        frames += 1;
    }
    overlay
}

pub(crate) fn parse_table_col_indices(sql: &str) -> Option<(usize, usize)> {
    let open = sql.find('(')?;
    let (mut depth, mut quote, mut close) = (0usize, None::<char>, None);
    for (i, ch) in sql[open..].char_indices() {
        if let Some(q) = quote {
            if ch == q { quote = None; }
            continue;
        }
        match ch {
            '\'' | '"' | '`' => quote = Some(ch),
            '(' => depth += 1,
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    close = Some(open + i);
                    break;
                }
            }
            _ => {}
        }
    }
    let body = &sql[open + 1..close?];
    let (mut conv_idx, mut agent_idx, mut col_i) = (None, None, 0usize);
    let (mut start, mut d, mut q) = (0usize, 0usize, None::<char>);
    for (i, ch) in body.char_indices().chain(std::iter::once((body.len(), ','))) {
        if let Some(qc) = q {
            if ch == qc { q = None; }
            continue;
        }
        match ch {
            '\'' | '"' | '`' => q = Some(ch),
            '(' => d += 1,
            ')' => d = d.saturating_sub(1),
            ',' if d == 0 => {
                let def = body[start..i].trim();
                start = i + 1;
                if let Some(tok) = def.split_whitespace().next() {
                    let clean = tok.trim_matches(|c| matches!(c, '"' | '`' | '[' | ']' | '\''));
                    if matches!(
                        clean.to_ascii_uppercase().as_str(),
                        "PRIMARY" | "UNIQUE" | "CHECK" | "FOREIGN" | "CONSTRAINT"
                    ) {
                        continue;
                    }
                    if clean.eq_ignore_ascii_case("conversation_id") {
                        conv_idx = Some(col_i);
                    } else if clean.eq_ignore_ascii_case("agent_name") {
                        agent_idx = Some(col_i);
                    }
                    col_i += 1;
                }
            }
            _ => {}
        }
    }
    Some((conv_idx?, agent_idx?))
}
