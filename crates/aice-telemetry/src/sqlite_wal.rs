use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const SQLITE_MAGIC: &[u8; 16] = b"SQLite format 3\0";
const WAL_MAGIC_LE: u32 = 0x377f_0682;
const WAL_MAGIC_BE: u32 = 0x377f_0683;

pub(crate) struct PagedDb {
    db: File,
    wal: Option<File>,
    wal_pages: BTreeMap<u32, u64>,
    pub page_size: usize,
    pub usable_size: usize,
    db_len: u64,
    pub pages_read: usize,
}

impl PagedDb {
    pub(crate) fn open(db_path: &Path) -> Result<Option<Self>, String> {
        let mut db = File::open(db_path).map_err(|e| format!("open db: {e}"))?;
        let db_len = db.metadata().map(|m| m.len()).unwrap_or(0);
        if db_len < 100 {
            return Ok(None);
        }
        let mut hdr = [0u8; 100];
        db.read_exact(&mut hdr).map_err(|e| format!("read hdr: {e}"))?;
        if &hdr[0..16] != SQLITE_MAGIC {
            return Ok(None);
        }
        let raw_ps = u16::from_be_bytes([hdr[16], hdr[17]]);
        let page_size = if raw_ps == 1 { 65_536 } else { raw_ps as usize };
        if !(512..=65_536).contains(&page_size) || !page_size.is_power_of_two() {
            return Err(format!("invalid sqlite page size: {page_size}"));
        }
        let reserved = hdr[20] as usize;
        let usable_size = page_size.saturating_sub(reserved);
        if usable_size < 480 {
            return Err(format!("invalid sqlite usable size: {usable_size}"));
        }
        let wal_path = Path::new(&format!("{}-wal", db_path.display())).to_path_buf();
        let (wal, wal_pages) = load_wal_index(&wal_path, page_size);
        Ok(Some(Self { db, wal, wal_pages, page_size, usable_size, db_len, pages_read: 0 }))
    }

    pub(crate) fn read_page(&mut self, pgno: u32, buf: &mut [u8]) -> bool {
        if pgno == 0 || buf.len() != self.page_size {
            return false;
        }
        self.pages_read += 1;
        if let Some(&wal_off) = self.wal_pages.get(&pgno)
            && let Some(ref mut wf) = self.wal
            && wf.seek(SeekFrom::Start(wal_off)).is_ok()
            && wf.read_exact(buf).is_ok()
        {
            return true;
        }
        let off = (pgno as u64 - 1).saturating_mul(self.page_size as u64);
        if off.saturating_add(self.page_size as u64) > self.db_len {
            return false;
        }
        self.db.seek(SeekFrom::Start(off)).is_ok() && self.db.read_exact(buf).is_ok()
    }
}

fn wal_checksum(data: &[u8], init: (u32, u32), big_endian: bool) -> (u32, u32) {
    let (mut s0, mut s1) = init;
    for c in data.chunks_exact(8) {
        let (x0, x1) = if big_endian {
            (u32::from_be_bytes([c[0], c[1], c[2], c[3]]), u32::from_be_bytes([c[4], c[5], c[6], c[7]]))
        } else {
            (u32::from_le_bytes([c[0], c[1], c[2], c[3]]), u32::from_le_bytes([c[4], c[5], c[6], c[7]]))
        };
        s0 = s0.wrapping_add(x0).wrapping_add(s1);
        s1 = s1.wrapping_add(x1).wrapping_add(s0);
    }
    (s0, s1)
}

fn load_wal_index(wal_path: &Path, page_size: usize) -> (Option<File>, BTreeMap<u32, u64>) {
    let Ok(mut f) = File::open(wal_path) else { return (None, BTreeMap::new()); };
    let mut hdr = [0u8; 32];
    if f.read_exact(&mut hdr).is_err() {
        return (None, BTreeMap::new());
    }
    let magic = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
    let big_endian = match magic {
        WAL_MAGIC_LE => false,
        WAL_MAGIC_BE => true,
        _ => return (None, BTreeMap::new()),
    };
    let wal_ps = u32::from_be_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]) as usize;
    if wal_ps != page_size {
        return (None, BTreeMap::new());
    }
    let exp_hdr_ck = (
        u32::from_be_bytes([hdr[24], hdr[25], hdr[26], hdr[27]]),
        u32::from_be_bytes([hdr[28], hdr[29], hdr[30], hdr[31]]),
    );
    let mut cksum = wal_checksum(&hdr[0..24], (0, 0), big_endian);
    if cksum != exp_hdr_ck {
        return (None, BTreeMap::new());
    }
    let (salt1, salt2) = (&hdr[16..20], &hdr[20..24]);
    let mut committed = BTreeMap::new();
    let mut pending: Vec<(u32, u64)> = Vec::new();
    let mut fhdr = [0u8; 24];
    let mut page = vec![0u8; page_size];
    let mut off = 32u64;
    while f.read_exact(&mut fhdr).is_ok() && f.read_exact(&mut page).is_ok() {
        if &fhdr[8..12] != salt1 || &fhdr[12..16] != salt2 {
            break;
        }
        cksum = wal_checksum(&fhdr[0..8], cksum, big_endian);
        cksum = wal_checksum(&page, cksum, big_endian);
        let exp = (
            u32::from_be_bytes([fhdr[16], fhdr[17], fhdr[18], fhdr[19]]),
            u32::from_be_bytes([fhdr[20], fhdr[21], fhdr[22], fhdr[23]]),
        );
        if cksum != exp {
            break;
        }
        let pgno = u32::from_be_bytes([fhdr[0], fhdr[1], fhdr[2], fhdr[3]]);
        let db_size = u32::from_be_bytes([fhdr[4], fhdr[5], fhdr[6], fhdr[7]]);
        pending.push((pgno, off + 24));
        if db_size > 0 {
            for (p, po) in pending.drain(..) {
                committed.insert(p, po);
            }
        }
        off += 24 + page_size as u64;
    }
    (Some(f), committed)
}
