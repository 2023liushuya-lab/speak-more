//! Native bounded UTF-8 decoding, also compilable as an isolated unit test.
use std::io::Read;
pub fn read_utf8_txt(reader: impl Read, max_bytes: usize) -> Result<String, String> {
    let mut bytes = Vec::new();
    reader
        .take((max_bytes + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "读取 TXT 文件失败".to_string())?;
    if bytes.len() > max_bytes {
        return Err("文件超过 2 MB，未导入".into());
    }
    String::from_utf8(bytes).map_err(|_| "文件必须使用 UTF-8 编码，未导入".into())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_txt_preserves_utf8_and_rejects_malformed_encoding() {
        assert_eq!(
            read_utf8_txt("词条\nOpen AI".as_bytes(), 2 * 1024 * 1024).unwrap(),
            "词条\nOpen AI"
        );
        assert!(read_utf8_txt(&[0xff, 0xfe][..], 2 * 1024 * 1024).is_err());
    }
    #[test]
    fn native_txt_rejects_an_oversize_stream_without_reading_unbounded_input() {
        struct CountingReader {
            consumed: usize,
        }
        impl Read for CountingReader {
            fn read(&mut self, output: &mut [u8]) -> std::io::Result<usize> {
                output.fill(b'a');
                self.consumed += output.len();
                Ok(output.len())
            }
        }
        let mut reader = CountingReader { consumed: 0 };
        assert!(read_utf8_txt(&mut reader, 2 * 1024 * 1024).is_err());
        assert_eq!(reader.consumed, 2 * 1024 * 1024 + 1);
    }
}
