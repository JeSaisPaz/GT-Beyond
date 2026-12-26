//! Turns the encrypted executable of the player's own UCES01245 2.00 disc into the plain ELF the
//! build reads. Not a general PSP decrypter: one tag, the one file of this disc.
//!
//! The file is a 0x150 byte `~PSP` header and an AES-128-CBC payload. The console opens it with its
//! KIRK engine: command 7 (AES under a numbered key) unmasks the header into a command 1 block,
//! which holds the payload's own keys and two CMACs.
//!
//! ```text
//! 0x00..0x80   module facts, plain; command 1 authenticates them with the payload
//! 0x80..0xB0   command 1 keys and CMACs, masked (first 0x30 of 0x40 bytes)
//! 0xB0..0xC0   payload size and offset
//! 0xC0..0xD0   the last 0x10 of the 0x40 bytes
//! 0xD0         tag: names the seed and the KIRK key number
//! 0xD4..0x12C  zero
//! 0x12C        SHA-1 of the header
//! 0x140        id
//! ```
//!
//! Written from public descriptions of the format, not from the code of pspdecrypt or PPSSPP:
//! - psdevwiki.com/psp, pages "PRX File Format" (header fields, tags) and "Keys" (the KIRK command 1
//!   key, the command 4/7 key 0x5D, the tag's seed);
//! - pspbuild by Alberto (github.com/ItsNoHax/pspbuild, MIT), `docs/FORMAT.md` and `psp/tag.rs`: the
//!   order of the header fields under the tag's cipher and the command 1 block;
//! - FIPS 197 (AES), RFC 4493 (CMAC).

use std::fs;
use std::io::{ErrorKind, Write};
use std::path::Path;

use aes::Aes128;
use aes::cipher::{BlockModeDecrypt, KeyIvInit, array::Array};
use cmac::{Cmac, KeyInit, Mac};
use gtcore::disc::REQUIRED_FILES;
use gtcore::sha256_hex;
use sha1::{Digest, Sha1};

use crate::{CoreError, E_BUILD_DISK_FULL, E_BUILD_INPUT, E_BUILD_INTERNAL, Result};

/// The disc's encrypted file (under `PSP_GAME/`) and what `unpack` calls the result.
const ENCRYPTED: &str = "SYSDIR/EBOOT.BIN";
const PLAIN_NAME: &str = "EBOOT.dec.BIN";

const HEADER: usize = 0x150;

// Console keys, public since 2010.
const KIRK1_KEY: [u8; 16] = [
    0x98, 0xC9, 0x40, 0x97, 0x5C, 0x1D, 0x10, 0xE8, 0x7F, 0xE6, 0x0E, 0xA3, 0xFD, 0x03, 0xA8, 0xBA,
];
const KIRK7_KEY_5D: [u8; 16] = [
    0x11, 0x5A, 0x5D, 0x20, 0xD5, 0x3A, 0x8D, 0xD3, 0x9C, 0xC5, 0xAF, 0x41, 0x0F, 0x0F, 0x18, 0x6F,
];

/// EBOOT.BIN's tag, its seed; its KIRK key number is 0x5D.
const TAG: u32 = 0xD916_0AF0;
const SEED: [u8; 16] = [
    0x10, 0xA9, 0xAC, 0x16, 0xAE, 0x19, 0xC0, 0x7E, 0x3B, 0x60, 0x77, 0x86, 0x01, 0x6F, 0xF2, 0x63,
];

/// The plain ELF inside the supported disc's `EBOOT.BIN`.
pub fn unpack_executable(encrypted: &[u8]) -> Result<Vec<u8>> {
    let header: &[u8; HEADER] =
        encrypted.first_chunk().ok_or_else(|| bad("the file is cut short"))?;
    if !header.starts_with(b"~PSP") {
        return Err(bad("not an encrypted PSP module"));
    }
    let tag = le32(header, 0xD0);
    if tag != TAG {
        return Err(bad(format!("unknown tag {tag:08X}")));
    }
    let cmd1 = open_header(header)?;
    let elf = open_payload(&cmd1, encrypted)?;
    if header[6..8] != [0, 0] {
        return Err(bad("unknown compression"));
    }
    if elf.len() != le32(header, 0x28) as usize {
        return Err(bad("the module does not have the size its header gives"));
    }
    Ok(elf)
}

/// Unpacks the executable of the disc copy in `disc` (the folder holding `PSP_GAME`) into `out`.
/// Nothing is written unless the file is the supported disc's.
pub fn unpack(disc: &Path, out: &Path) -> Result<()> {
    let expected =
        REQUIRED_FILES.iter().find(|f| f.path == ENCRYPTED).expect("gtcore lists the executable");
    let file = disc.join("PSP_GAME").join(ENCRYPTED);
    let unreadable = |e: std::io::Error| bad(format!("{}: {e}", file.display()));
    let unsupported = || bad(format!("{} is not the supported disc's file", file.display()));
    // The size first, so a wrong file is not read into memory whole.
    if fs::metadata(&file).map_err(unreadable)?.len() != expected.size {
        return Err(unsupported());
    }
    let bytes = fs::read(&file).map_err(unreadable)?;
    if sha256_hex(&bytes) != expected.sha256 {
        return Err(unsupported());
    }
    let elf = unpack_executable(&bytes)?;

    fs::create_dir_all(out).map_err(|e| unwritable(out, e))?;
    let path = out.join(PLAIN_NAME);
    let part = out.join(format!("{PLAIN_NAME}.part"));
    fs::File::create(&part)
        .and_then(|mut file| file.write_all(&elf).and_then(|()| file.sync_all()))
        .and_then(|()| fs::rename(&part, &path))
        .map_err(|e| unwritable(&path, e))
}

fn bad(message: impl Into<String>) -> CoreError {
    CoreError::new(E_BUILD_INPUT, message)
}

fn unwritable(path: &Path, error: std::io::Error) -> CoreError {
    let code = match error.kind() {
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => E_BUILD_DISK_FULL,
        _ => E_BUILD_INTERNAL,
    };
    CoreError::new(code, format!("{}: {error}", path.display()))
}

fn le32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes"))
}

fn xor(data: &mut [u8], with: &[u8]) {
    data.iter_mut().zip(with).for_each(|(a, b)| *a ^= b);
}

/// AES-128-CBC with a zero IV, in place; `data` is whole blocks. KIRK command 7, and the payload.
fn cbc_decrypt(key: &[u8; 16], data: &mut [u8]) {
    let (blocks, rest) = Array::slice_as_chunks_mut(data);
    debug_assert!(rest.is_empty());
    cbc::Decryptor::<Aes128>::new(&(*key).into(), &[0; 16].into()).decrypt_blocks(blocks);
}

fn cmac(key: &[u8; 16], parts: &[&[u8]]) -> [u8; 16] {
    let mut mac = Cmac::<Aes128>::new(&(*key).into());
    parts.iter().for_each(|part| mac.update(part));
    mac.finalize().into_bytes().into()
}

/// Nine copies of the tag's seed, each with its number as first byte, through KIRK command 7.
fn key_stream() -> [u8; 0x90] {
    let mut stream = [0; 0x90];
    for (number, block) in stream.as_chunks_mut::<16>().0.iter_mut().enumerate() {
        block.copy_from_slice(&SEED);
        block[0] = number as u8;
    }
    cbc_decrypt(&KIRK7_KEY_5D, &mut stream);
    stream
}

/// Checks the header's SHA-1 and unmasks the first 0x40 bytes of its command 1 block: the wrapped
/// payload keys, the CMAC of the block and the CMAC of the data.
fn open_header(header: &[u8; HEADER]) -> Result<[u8; 0x40]> {
    if header[0xD4..0x12C].iter().any(|&b| b != 0) {
        return Err(bad("unknown header layout"));
    }
    let stream = key_stream();
    let mut block = [0; 0x40];
    block[..0x30].copy_from_slice(&header[0x80..0xB0]);
    block[0x30..].copy_from_slice(&header[0xC0..0xD0]);

    // One cipher run over id, SHA-1 and all but the last four bytes of the block.
    let mut run = [0; 0x60];
    run[..0x10].copy_from_slice(&header[0x140..0x150]);
    run[0x10..0x24].copy_from_slice(&header[0x12C..0x140]);
    run[0x24..].copy_from_slice(&block[..0x3C]);
    cbc_decrypt(&KIRK7_KEY_5D, &mut run);
    block[..0x3C].copy_from_slice(&run[0x24..]);

    let sha = Sha1::new()
        .chain_update(&header[0xD0..0xD4])
        .chain_update(&stream[..0x10])
        .chain_update(&header[0xD4..0x12C])
        .chain_update(&run[..0x10])
        .chain_update(block)
        .chain_update(&header[0xB0..0xC0])
        .chain_update(&header[..0x80])
        .finalize();
    if sha[..] != run[0x10..0x24] {
        return Err(bad("damaged header"));
    }

    xor(&mut block, &stream[0x10..0x50]);
    cbc_decrypt(&KIRK7_KEY_5D, &mut block);
    xor(&mut block, &stream[0x50..]);
    Ok(block)
}

/// KIRK command 1: authenticates and decrypts the payload that follows the header.
fn open_payload(cmd1: &[u8; 0x40], module: &[u8]) -> Result<Vec<u8>> {
    let size_and_offset = &module[0xB0..0xC0];
    let size = le32(size_and_offset, 0) as usize;
    let data = &module[HEADER..];
    // The payload is whole blocks and ends the file; the module facts before it are 0x80 bytes.
    if le32(size_and_offset, 4) != 0x80 || size.checked_next_multiple_of(16) != Some(data.len()) {
        return Err(bad("the file is cut short or damaged"));
    }

    let mut keys: [u8; 32] = *cmd1.first_chunk().expect("0x40 bytes");
    cbc_decrypt(&KIRK1_KEY, &mut keys);
    let (aes_key, cmac_key) = keys.split_at(16);
    let cmac_key: &[u8; 16] = cmac_key.try_into().expect("16 bytes");

    // Bytes 0x60..0x90 of the command 1 block: mode 1, then the size and offset.
    let mut block = [0; 0x30];
    block[0] = 1;
    block[0x10..0x20].copy_from_slice(size_and_offset);
    if cmac(cmac_key, &[&block]) != cmd1[0x20..0x30]
        || cmac(cmac_key, &[&block, &module[..0x80], data]) != cmd1[0x30..]
    {
        return Err(bad("the file is damaged"));
    }

    let mut payload = data.to_vec();
    cbc_decrypt(aes_key.try_into().expect("16 bytes"), &mut payload);
    payload.truncate(size);
    Ok(payload)
}

#[cfg(test)]
mod tests {
    use aes::cipher::BlockModeEncrypt;
    use sha1::{Digest, Sha1};

    use super::*;

    fn hex<const N: usize>(text: &str) -> [u8; N] {
        std::array::from_fn(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap())
    }

    /// The inverse of `cbc_decrypt`: what KIRK commands 0 and 4 do.
    fn cbc_encrypt(key: &[u8; 16], data: &mut [u8]) {
        let (blocks, rest) = aes::cipher::array::Array::slice_as_chunks_mut(data);
        assert!(rest.is_empty());
        cbc::Encryptor::<Aes128>::new(&(*key).into(), &[0; 16].into()).encrypt_blocks(blocks);
    }

    /// What the synthetic module says about itself; the hostile cases lie here.
    #[derive(Clone, Copy)]
    struct Fields {
        compression: u8,
        elf_size: u32,
        data_size: u32,
        data_offset: u32,
    }

    /// A `~PSP` module around `plain`, validly hashed and authenticated: every step of the
    /// unpacker, run backwards.
    fn module(plain: &[u8], edit: impl FnOnce(&mut Fields)) -> Vec<u8> {
        let mut f = Fields {
            compression: 0,
            elf_size: plain.len() as u32,
            data_size: plain.len() as u32,
            data_offset: 0x80,
        };
        edit(&mut f);

        let (aes_key, cmac_key, id) = ([0x11; 16], [0x22; 16], [0x33; 16]);
        let mut payload = plain.to_vec();
        payload.resize(payload.len().next_multiple_of(16), 0);
        cbc_encrypt(&aes_key, &mut payload);

        let mut out = vec![0; HEADER];
        out[..4].copy_from_slice(b"~PSP");
        out[6] = f.compression;
        out[0x28..0x2C].copy_from_slice(&f.elf_size.to_le_bytes());
        let mut size_meta = [0; 16];
        size_meta[..4].copy_from_slice(&f.data_size.to_le_bytes());
        size_meta[4..8].copy_from_slice(&f.data_offset.to_le_bytes());

        let mut region = [0; 0x30];
        region[0] = 1;
        region[0x10..0x20].copy_from_slice(&size_meta);
        let mut cmd1 = [0; 0x40];
        cmd1[..16].copy_from_slice(&aes_key);
        cmd1[16..32].copy_from_slice(&cmac_key);
        cbc_encrypt(&KIRK1_KEY, &mut cmd1[..32]);
        cmd1[0x20..0x30].copy_from_slice(&cmac(&cmac_key, &[&region]));
        cmd1[0x30..].copy_from_slice(&cmac(&cmac_key, &[&region, &out[..0x80], &payload]));

        let stream = key_stream();
        xor(&mut cmd1, &stream[0x50..]);
        cbc_encrypt(&KIRK7_KEY_5D, &mut cmd1);
        xor(&mut cmd1, &stream[0x10..0x50]);

        let sha: [u8; 20] = Sha1::new()
            .chain_update(TAG.to_le_bytes())
            .chain_update(&stream[..0x10])
            .chain_update([0; 0x58])
            .chain_update(id)
            .chain_update(cmd1)
            .chain_update(size_meta)
            .chain_update(&out[..0x80])
            .finalize()
            .into();
        let mut run = [0; 0x60];
        run[..0x10].copy_from_slice(&id);
        run[0x10..0x24].copy_from_slice(&sha);
        run[0x24..].copy_from_slice(&cmd1[..0x3C]);
        cbc_encrypt(&KIRK7_KEY_5D, &mut run);
        cmd1[..0x3C].copy_from_slice(&run[0x24..]);

        out[0x80..0xB0].copy_from_slice(&cmd1[..0x30]);
        out[0xB0..0xC0].copy_from_slice(&size_meta);
        out[0xC0..0xD0].copy_from_slice(&cmd1[0x30..]);
        out[0xD0..0xD4].copy_from_slice(&TAG.to_le_bytes());
        out[0x12C..0x140].copy_from_slice(&run[0x10..0x24]);
        out[0x140..0x150].copy_from_slice(&run[..0x10]);
        out.extend_from_slice(&payload);
        out
    }

    const PLAIN: &[u8] = b"\x7fELF, a small module of sixty-nine bytes: aaaaaaaaaaaaaaaaaaaaaaaaa";

    fn refused(input: &[u8]) -> bool {
        unpack_executable(input).is_err_and(|e| e.code == E_BUILD_INPUT)
    }

    /// FIPS 197 appendix C.1; with a zero IV one CBC block is the plain block cipher.
    #[test]
    fn cbc_with_a_zero_iv_matches_the_aes_standard() {
        let key = hex("000102030405060708090a0b0c0d0e0f");
        let mut block: [u8; 16] = hex("69c4e0d86a7b0430d8cdb78070b4c55a");
        cbc_decrypt(&key, &mut block);
        assert_eq!(block, hex("00112233445566778899aabbccddeeff"));
    }

    /// RFC 4493 section 4, the 40-byte example, fed in two parts.
    #[test]
    fn cmac_matches_the_rfc() {
        let key = hex("2b7e151628aed2a6abf7158809cf4f3c");
        let message: [u8; 40] = hex(concat!(
            "6bc1bee22e409f96e93d7e117393172a",
            "ae2d8a571e03ac9c9eb76fac45af8e51",
            "30c81c46a35ce411"
        ));
        let tag = cmac(&key, &[&message[..7], &message[7..]]);
        assert_eq!(tag, hex("dfa66747de9ae63030ca32611497c827"));
    }

    #[test]
    fn the_key_stream_is_the_numbered_seed_through_kirk7() {
        let mut stream = key_stream();
        cbc_encrypt(&KIRK7_KEY_5D, &mut stream);
        for (i, block) in stream.chunks(16).enumerate() {
            assert_eq!((block[0], &block[1..]), (i as u8, &SEED[1..]));
        }
    }

    #[test]
    fn a_well_formed_module_unpacks() {
        assert_eq!(unpack_executable(&module(PLAIN, |_| {})).unwrap(), PLAIN);
    }

    #[test]
    fn every_truncation_and_every_damaged_byte_is_refused() {
        let good = module(PLAIN, |_| {});
        for len in 0..good.len() {
            assert!(refused(&good[..len]), "cut to {len}");
        }
        for at in 0..good.len() {
            let mut bad = good.clone();
            bad[at] ^= 1;
            assert!(refused(&bad), "byte {at:#x} damaged");
        }
        assert!(refused(&[&good[..], &[0]].concat()), "one byte too many");
    }

    #[test]
    fn hostile_header_fields_are_refused() {
        for size in [0, 16, 0x1000, 0x7FFF_FFFF, u32::MAX] {
            assert!(refused(&module(PLAIN, |f| f.data_size = size)), "data {size}");
            assert!(refused(&module(PLAIN, |f| f.data_offset = size)), "offset {size}");
            assert!(refused(&module(PLAIN, |f| f.elf_size = size)), "elf {size}");
        }
        assert!(refused(&module(PLAIN, |f| f.compression = 1)), "compressed");
    }

    #[test]
    fn unknown_input_is_refused() {
        assert!(refused(b"~SCE"));
        assert!(refused(b"\x7fELF"));
        assert!(refused(&[0; 0x200]));
        let mut other = module(PLAIN, |_| {});
        other[0xD0..0xD4].copy_from_slice(&0xD916_0BF0u32.to_le_bytes());
        assert!(refused(&other), "unknown tag");
    }
}
