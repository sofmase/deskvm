//! Minimal qcow2 → raw converter (enough for Ubuntu cloud images: v2/v3, zlib-compressed
//! clusters, no backing file, no encryption). Writes a sparse raw file of `size` bytes.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

fn be64(b: &[u8], o: usize) -> u64 {
    u64::from_be_bytes(b[o..o + 8].try_into().unwrap())
}
fn be32(b: &[u8], o: usize) -> u32 {
    u32::from_be_bytes(b[o..o + 4].try_into().unwrap())
}

pub fn convert_to_raw(src: &Path, dst: &Path, min_size: u64) -> Result<(), String> {
    let mut input = File::open(src).map_err(|e| e.to_string())?;
    convert_open_image(&mut input, dst, min_size)
}

/// Convert an open image so the caller can identify the exact file being read.
pub(crate) fn convert_open_image(f: &mut File, dst: &Path, min_size: u64) -> Result<(), String> {
    let e = |m: &str| m.to_string();
    let mut h = [0u8; 112];
    f.read_exact(&mut h[..72]).map_err(|x| x.to_string())?;
    if &h[0..4] != b"QFI\xfb" {
        return Err(e("not a qcow2 image"));
    }
    let version = be32(&h, 4);
    if be64(&h, 8) != 0 {
        return Err(e("qcow2 images with a backing file are not supported"));
    }
    let cluster_bits = be32(&h, 20);
    let virtual_size = be64(&h, 24);
    if be32(&h, 32) != 0 {
        return Err(e("encrypted qcow2 images are not supported"));
    }
    let l1_size = be32(&h, 36) as usize;
    let l1_offset = be64(&h, 40);
    if version >= 3 {
        f.seek(SeekFrom::Start(0)).map_err(|x| x.to_string())?;
        f.read_exact(&mut h[..104]).map_err(|x| x.to_string())?;
        let header_len = be32(&h, 100);
        if header_len > 104 {
            let mut ct = [0u8; 1];
            f.seek(SeekFrom::Start(104)).map_err(|x| x.to_string())?;
            f.read_exact(&mut ct).map_err(|x| x.to_string())?;
            if ct[0] != 0 {
                return Err(e("only zlib-compressed qcow2 images are supported"));
            }
        }
    }
    let cluster = 1u64 << cluster_bits;
    let l2_entries = (cluster / 8) as usize;

    let mut l1 = vec![0u8; l1_size * 8];
    f.seek(SeekFrom::Start(l1_offset)).map_err(|x| x.to_string())?;
    f.read_exact(&mut l1).map_err(|x| x.to_string())?;

    let tmp = dst.with_extension("part");
    let mut out = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&tmp)
        .map_err(|x| x.to_string())?;
    out.set_len(virtual_size.max(min_size)).map_err(|x| x.to_string())?;

    let offset_mask = 0x00ff_ffff_ffff_fe00u64;
    let compressed_bit = 1u64 << 62;
    let csize_shift = 62 - (cluster_bits - 8);
    let coffset_mask = (1u64 << csize_shift) - 1;
    let mut l2 = vec![0u8; cluster as usize];
    let mut data = vec![0u8; cluster as usize];
    let mut comp = Vec::new();

    for i in 0..l1_size {
        let l2_off = be64(&l1, i * 8) & offset_mask;
        if l2_off == 0 {
            continue;
        }
        f.seek(SeekFrom::Start(l2_off)).map_err(|x| x.to_string())?;
        f.read_exact(&mut l2).map_err(|x| x.to_string())?;
        for j in 0..l2_entries {
            let entry = be64(&l2, j * 8);
            let guest = (i as u64 * l2_entries as u64 + j as u64) * cluster;
            if guest >= virtual_size {
                break;
            }
            if entry & compressed_bit != 0 {
                let host = entry & coffset_mask;
                let sectors = ((entry >> csize_shift) & ((1u64 << (cluster_bits - 8)) - 1)) + 1;
                let len = (sectors * 512 - (host & 511)) as usize;
                comp.resize(len, 0);
                f.seek(SeekFrom::Start(host)).map_err(|x| x.to_string())?;
                // The last compressed cluster may run to the end of the file.
                let mut got = 0;
                while got < len {
                    let n = f.read(&mut comp[got..]).map_err(|x| x.to_string())?;
                    if n == 0 {
                        break;
                    }
                    got += n;
                }
                let mut d = flate2::Decompress::new(false);
                data.fill(0);
                d.decompress(&comp[..got], &mut data, flate2::FlushDecompress::Finish)
                    .map_err(|x| format!("bad compressed cluster: {x}"))?;
            } else {
                let host = entry & offset_mask;
                if host == 0 || entry & 1 != 0 {
                    continue; // unallocated or reads as zeros
                }
                f.seek(SeekFrom::Start(host)).map_err(|x| x.to_string())?;
                f.read_exact(&mut data).map_err(|x| x.to_string())?;
            }
            if data.iter().all(|&b| b == 0) {
                continue; // keep the raw file sparse
            }
            let n = (cluster.min(virtual_size - guest)) as usize;
            out.seek(SeekFrom::Start(guest)).map_err(|x| x.to_string())?;
            out.write_all(&data[..n]).map_err(|x| x.to_string())?;
        }
    }
    out.sync_all().map_err(|x| x.to_string())?;
    std::fs::rename(&tmp, dst).map_err(|x| x.to_string())?;
    Ok(())
}
