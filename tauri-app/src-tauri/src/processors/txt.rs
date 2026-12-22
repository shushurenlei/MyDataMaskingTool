use crate::engine::Engine;
use crate::processors::{ProcError, ProcessResult};
use encoding_rs::{BIG5, GBK, UTF_16BE, UTF_16LE};
use std::fs;
use std::path::Path;

pub fn read_text(src: &Path) -> Result<String, String> {
    let bytes = fs::read(src).map_err(|e| format!("读取文本失败: {}", e))?;
    let (text, _) = decode_bytes(&bytes);
    Ok(text)
}

fn decode_bytes(bytes: &[u8]) -> (String, &'static str) {
    if let Ok(s) = std::str::from_utf8(bytes) {
        (s.to_string(), "utf-8")
    } else if bytes.starts_with(&[0xFF, 0xFE]) {
        let (cow, _, _) = UTF_16LE.decode(&bytes[2..]);
        (cow.into_owned(), "utf-16le")
    } else if bytes.starts_with(&[0xFE, 0xFF]) {
        let (cow, _, _) = UTF_16BE.decode(&bytes[2..]);
        (cow.into_owned(), "utf-16be")
    } else {
        let (cow, _, had_err) = GBK.decode(bytes);
        if !had_err {
            (cow.into_owned(), "gbk")
        } else {
            let (cow2, _, had_err2) = BIG5.decode(bytes);
            if !had_err2 {
                (cow2.into_owned(), "big5")
            } else {
                (String::from_utf8_lossy(bytes).into_owned(), "utf-8")
            }
        }
    }
}

pub fn process(src: &Path, dst: &Path, engine: &Engine) -> Result<ProcessResult, ProcError> {
    let bytes = fs::read(src).map_err(|e| ProcError::Fail(format!("读取 txt 失败: {}", e)))?;

    let (text, enc_name) = if let Ok(s) = std::str::from_utf8(&bytes) {
        (s.to_string(), "utf-8")
    } else if bytes.starts_with(&[0xFF, 0xFE]) {
        let (cow, _, _) = UTF_16LE.decode(&bytes[2..]);
        (cow.into_owned(), "utf-16le")
    } else if bytes.starts_with(&[0xFE, 0xFF]) {
        let (cow, _, _) = UTF_16BE.decode(&bytes[2..]);
        (cow.into_owned(), "utf-16be")
    } else {
        let (cow, _, had_err) = GBK.decode(&bytes);
        if !had_err {
            (cow.into_owned(), "gbk")
        } else {
            let (cow2, _, had_err2) = BIG5.decode(&bytes);
            if !had_err2 {
                (cow2.into_owned(), "big5")
            } else {
                (String::from_utf8_lossy(&bytes).into_owned(), "utf-8")
            }
        }
    };

    let hits = engine.hit_count(&text);
    let new_text = engine.apply(&text);

    let out_bytes: Vec<u8> = match enc_name {
        "gbk" => GBK.encode(&new_text).0.into_owned(),
        "big5" => BIG5.encode(&new_text).0.into_owned(),
        "utf-16le" => {
            let mut b = vec![0xFF, 0xFE];
            for u in new_text.encode_utf16() {
                b.extend_from_slice(&u.to_le_bytes());
            }
            b
        }
        "utf-16be" => {
            let mut b = vec![0xFE, 0xFF];
            for u in new_text.encode_utf16() {
                b.extend_from_slice(&u.to_be_bytes());
            }
            b
        }
        _ => new_text.into_bytes(),
    };

    fs::write(dst, out_bytes).map_err(|e| ProcError::Fail(format!("写入 txt 失败: {}", e)))?;
    Ok(ProcessResult {
        status: "ok".to_string(),
        hits,
        reason: String::new(),
    })
}
