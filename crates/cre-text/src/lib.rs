use anyhow::{Context, Result, bail};
use cre_book::html::escape_html;
use cre_book::text::decode_plain_text;
use std::path::Path;

pub struct TextBook {
    pub title: Option<String>,
    pub text: String,
}

impl TextBook {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let bytes = std::fs::read(path.as_ref()).context("read txt")?;
        let title = path
            .as_ref()
            .file_stem()
            .and_then(|s| s.to_str())
            .map(|s| s.to_string());
        let text = decode_plain_text(&bytes);
        Ok(Self { title, text })
    }

    pub fn from_bytes(bytes: &[u8]) -> Self {
        Self {
            title: None,
            text: decode_plain_text(bytes),
        }
    }

    pub fn to_html(&self, opts: &TextHtmlOptions) -> String {
        let css = format!(
            "/* cre-render-base */\nhtml {{ font-size: {}px; }}\n\
             body {{ font-family: serif; font-size: 1em; line-height: {}; padding: {}px {}px; background: white; color: black; text-align: justify; }}\n\
             .cre-heading {{ font-weight: bold; font-size: 1.2em; }}",
            cre_book::css::FONT_SIZE,
            opts.line_height,
            opts.margin_y,
            opts.margin_x,
        );
        let title = self.title.as_deref().unwrap_or("");
        let title_html = escape_html(title);

        let mut body_parts: Vec<String> = Vec::new();

        // Split into blank-line-delimited blocks; within a block, join lines with spaces (reflow)
        for block in self.text.split("\n\n").chain(std::iter::once("")) {
            let block = block.trim_end();
            if block.trim().is_empty() {
                continue;
            }
            // Detect all-caps "heading" lines (common in Project Gutenberg)
            let first_line = block.lines().next().unwrap_or("");
            let is_heading = first_line.trim().len() < 80
                && !first_line.trim().is_empty()
                && first_line.trim().chars().all(|c| !c.is_lowercase());
            if is_heading {
                let heading = escape_html(first_line.trim());
                let rest: Vec<&str> = block.lines().skip(1).collect();
                let rest_html = reflow(&rest);
                body_parts.push(format!("<div class=\"cre-heading\">{heading}</div>"));
                if !rest_html.is_empty() {
                    body_parts.push(format!("<p>{rest_html}</p>"));
                }
            } else {
                let lines: Vec<&str> = block.lines().collect();
                let content = reflow(&lines);
                if !content.is_empty() {
                    body_parts.push(format!("<p>{content}</p>"));
                }
            }
        }

        let body_html = body_parts.join("\n");
        format!(
            "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>{title_html}</title><style>{css}</style></head><body>{body_html}</body></html>"
        )
    }
}

/// Decodes a Psion TCR stream (`!!8-Bit!!`) to its uncompressed text bytes.
///
/// The format is a fixed 256-entry dictionary followed by a byte stream where
/// every byte selects one dictionary entry. It carries no charset of its own,
/// so the caller still runs the result through [`decode_plain_text`].
pub fn decode_tcr(bytes: &[u8]) -> Result<Vec<u8>> {
    const SIGNATURE: &[u8] = b"!!8-Bit!!";
    let packed = bytes
        .strip_prefix(SIGNATURE)
        .context("not a TCR file: missing !!8-Bit!! signature")?;
    let mut cursor = 0usize;
    let mut dictionary: Vec<&[u8]> = Vec::with_capacity(256);
    for code in 0..256 {
        let len = *packed
            .get(cursor)
            .with_context(|| format!("truncated TCR dictionary at entry {code}"))?
            as usize;
        cursor += 1;
        // Code 0 is the end-of-file marker and may be empty; crengine rejects
        // an empty entry anywhere else, and so do we.
        if len == 0 && code != 0 {
            bail!("invalid TCR dictionary: entry {code} is empty");
        }
        let entry = packed
            .get(cursor..cursor + len)
            .with_context(|| format!("truncated TCR dictionary at entry {code}"))?;
        cursor += len;
        dictionary.push(entry);
    }
    let data = &packed[cursor..];
    if data.len() < 10 || data.len() > 0x0800_0000 {
        bail!("invalid TCR packed data size: {} bytes", data.len());
    }
    let decoded_len: usize = data.iter().map(|&b| dictionary[b as usize].len()).sum();
    if decoded_len > 0x0800_0000 {
        bail!("TCR decoded data too large: {decoded_len} bytes");
    }
    let mut out = Vec::with_capacity(decoded_len);
    for &byte in data {
        out.extend_from_slice(dictionary[byte as usize]);
    }
    Ok(out)
}

fn reflow(lines: &[&str]) -> String {
    let joined = lines
        .iter()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    escape_html(&joined)
}

pub struct TextHtmlOptions {
    pub line_height: f64,
    pub margin_x: u32,
    pub margin_y: u32,
}

impl Default for TextHtmlOptions {
    fn default() -> Self {
        Self {
            line_height: 1.5,
            margin_x: 40,
            margin_y: 32,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_sample_txt() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/koreader-test-data/sample.txt"
        );
        let b = TextBook::open(path).unwrap();
        assert!(b.title.is_some());
        let html = b.to_html(&TextHtmlOptions::default());
        assert!(html.contains("Lorem ipsum"));
        assert!(html.contains("<p>"));
    }

    #[test]
    fn reflows_paragraph() {
        let b = TextBook {
            title: None,
            text: "line one\nline two\n\nsecond para".into(),
        };
        let html = b.to_html(&TextHtmlOptions::default());
        assert!(html.contains("line one line two"));
        assert!(html.contains("second para"));
    }

    #[test]
    fn decodes_tcr_dictionary_stream() {
        // Code 0 is empty, codes 1 and 2 expand to multi-byte strings, and
        // the rest are single bytes.
        let mut stream = b"!!8-Bit!!".to_vec();
        for code in 0..256u32 {
            let entry: &[u8] = match code {
                0 => b"",
                1 => b"hello ",
                2 => b"world!\n",
                _ => b"x",
            };
            stream.push(entry.len() as u8);
            stream.extend_from_slice(entry);
        }
        stream.extend_from_slice(&[1, 2, 1, 2, 1, 2, 1, 2, 1, 2]);
        let decoded = decode_tcr(&stream).unwrap();
        let mut expected = Vec::new();
        for _ in 0..5 {
            expected.extend_from_slice(b"hello world!\n");
        }
        assert_eq!(decoded, expected);
    }

    #[test]
    fn rejects_non_tcr_and_truncated_streams() {
        assert!(decode_tcr(b"plain text").is_err());
        assert!(decode_tcr(b"!!8-Bit!!").is_err());
    }

    #[test]
    fn strips_bom() {
        let b = TextBook::from_bytes(b"\xef\xbb\xbfHello");
        assert_eq!(b.text, "Hello");
    }
}
