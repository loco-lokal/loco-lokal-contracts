//! The parts of `xlsxtream` 3.1 that `Submissions::GenerateExportFiles` uses: one
//! worksheet of inline strings, numbers and booleans (no shared strings, no auto format),
//! written in the same order and with the same XML as `Xlsxtream::Workbook`, in a ZIP
//! archive of deflated entries as `zip_kit` writes them.

use std::{fmt::Write as _, io::Write as _};

use chrono::{Datelike as _, NaiveDateTime, Timelike as _};
use flate2::{Compression, Crc, write::DeflateEncoder};

/// A cell value, as `Xlsxtream::Row#to_xml` distinguishes them.
#[derive(Clone, Debug, PartialEq)]
pub enum Cell {
    /// `Numeric`: the number as Ruby prints it.
    Number(String),
    Bool(bool),
    /// Anything else, as `to_s`; empty strings write no cell.
    Text(String),
}

const XML_DECLARATION: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\r\n";

/// `XML.escape_attr`.
fn escape_attr(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
    out
}

/// `XML.escape_value`: `&<>`, the first underscore of `_xHHHH_` sequences, and characters
/// XML 1.0 does not allow as `_xHHHH_`.
fn escape_value(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            c => escaped.push(c),
        }
    }
    // `HEX_ESCAPE_REGEXP = /_(x[0-9A-Fa-f]{4}_)/`, before invalid characters are escaped.
    let bytes = escaped.as_bytes();
    let mut out = String::with_capacity(escaped.len());
    let mut last = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'_'
            && bytes.get(i + 1) == Some(&b'x')
            && bytes.len() >= i + 7
            && bytes[i + 2..i + 6].iter().all(u8::is_ascii_hexdigit)
            && bytes[i + 6] == b'_'
        {
            out.push_str(&escaped[last..i]);
            out.push_str("_x005f_");
            out.push_str(&escaped[i + 1..i + 7]);
            i += 7;
            last = i;
        } else {
            i += 1;
        }
    }
    out.push_str(&escaped[last..]);
    // `INVALID_XML10_CHARS`
    out.chars()
        .map(|c| {
            let valid = matches!(c, '\t' | '\n' | '\r')
                || ('\u{20}'..='\u{D7FF}').contains(&c)
                || ('\u{E000}'..='\u{FFFD}').contains(&c)
                || c >= '\u{10000}';
            if valid {
                c.to_string()
            } else {
                format!("_x{:04X}_", u32::from(c))
            }
        })
        .collect()
}

/// `String#next!` of a column name (`A`, …, `Z`, `AA`).
fn column_name(index: usize) -> String {
    let mut name = Vec::new();
    let mut n = index + 1;
    while n > 0 {
        let rem = (n - 1) % 26;
        name.push(b'A' + u8::try_from(rem).unwrap_or(0));
        n = (n - 1) / 26;
    }
    name.reverse();
    String::from_utf8(name).unwrap_or_default()
}

/// `Xlsxtream::Row#to_xml`.
fn row_xml(row: &[Option<Cell>], rownum: usize) -> String {
    let mut xml = format!("<row r=\"{rownum}\">");
    for (i, value) in row.iter().enumerate() {
        let cid = format!("{}{rownum}", column_name(i));
        match value {
            // Writing to a `String` cannot fail.
            Some(Cell::Number(n)) => {
                let _ = write!(xml, "<c r=\"{cid}\" t=\"n\"><v>{n}</v></c>");
            }
            Some(Cell::Bool(b)) => {
                let _ = write!(xml, "<c r=\"{cid}\" t=\"b\"><v>{}</v></c>", u8::from(*b));
            }
            Some(Cell::Text(text)) if !text.is_empty() => {
                let _ = write!(
                    xml,
                    "<c r=\"{cid}\" t=\"inlineStr\"><is><t>{}</t></is></c>",
                    escape_value(text)
                );
            }
            Some(Cell::Text(_)) | None => {}
        }
    }
    xml.push_str("</row>");
    xml
}

/// The worksheet part, `xl/worksheets/sheet1.xml`.
fn worksheet_xml(rows: &[Vec<Option<Cell>>]) -> String {
    let mut xml = String::from(XML_DECLARATION);
    xml.push_str(
        "<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData>",
    );
    for (i, row) in rows.iter().enumerate() {
        xml.push_str(&row_xml(row, i + 1));
    }
    xml.push_str("</sheetData></worksheet>");
    xml
}

const STYLES: &str = concat!(
    "<styleSheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">",
    "<numFmts count=\"2\"><numFmt numFmtId=\"164\" formatCode=\"yyyy\\-mm\\-dd\"/>",
    "<numFmt numFmtId=\"165\" formatCode=\"yyyy\\-mm\\-dd hh:mm:ss\"/></numFmts>",
    "<fonts count=\"1\"><font><sz val=\"12\"/><name val=\"Calibri\"/><family val=\"2\"/></font></fonts>",
    "<fills count=\"2\"><fill><patternFill patternType=\"none\"/></fill>",
    "<fill><patternFill patternType=\"gray125\"/></fill></fills>",
    "<borders count=\"1\"><border/></borders>",
    "<cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs>",
    "<cellXfs count=\"3\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\"/>",
    "<xf numFmtId=\"164\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\" applyNumberFormat=\"1\"/>",
    "<xf numFmtId=\"165\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\" applyNumberFormat=\"1\"/></cellXfs>",
    "<cellStyles count=\"1\"><cellStyle name=\"Normal\" xfId=\"0\" builtinId=\"0\"/></cellStyles>",
    "<dxfs count=\"0\"/>",
    "<tableStyles count=\"0\" defaultTableStyle=\"TableStyleMedium9\" defaultPivotStyle=\"PivotStyleLight16\"/>",
    "</styleSheet>",
);

const WORKBOOK_RELS: &str = concat!(
    "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    "<Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet1.xml\"/>",
    "<Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/>",
    "</Relationships>",
);

const ROOT_RELS: &str = concat!(
    "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    "<Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/>",
    "</Relationships>",
);

const CONTENT_TYPES: &str = concat!(
    "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">",
    "<Default Extension=\"xml\" ContentType=\"application/xml\"/>",
    "<Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>",
    "<Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>",
    "<Override PartName=\"/xl/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml\"/>",
    "<Override PartName=\"/xl/worksheets/sheet1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>",
    "</Types>",
);

/// `Xlsxtream::Workbook.open(io) { |wb| wb.write_worksheet(sheet_name) { … } }`: the
/// workbook with one worksheet of `rows`, written at `now`.
#[must_use]
pub fn workbook(sheet_name: &str, rows: &[Vec<Option<Cell>>], now: NaiveDateTime) -> Vec<u8> {
    let workbook = format!(
        "{XML_DECLARATION}<workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><workbookPr date1904=\"false\"/><sheets><sheet name=\"{}\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>",
        escape_attr(sheet_name)
    );
    let mut zip = ZipWriter::new(now);
    zip.add("xl/worksheets/sheet1.xml", worksheet_xml(rows).as_bytes());
    zip.add("xl/workbook.xml", workbook.as_bytes());
    zip.add(
        "xl/styles.xml",
        format!("{XML_DECLARATION}{STYLES}").as_bytes(),
    );
    zip.add(
        "xl/_rels/workbook.xml.rels",
        format!("{XML_DECLARATION}{WORKBOOK_RELS}").as_bytes(),
    );
    zip.add(
        "_rels/.rels",
        format!("{XML_DECLARATION}{ROOT_RELS}").as_bytes(),
    );
    zip.add(
        "[Content_Types].xml",
        format!("{XML_DECLARATION}{CONTENT_TYPES}").as_bytes(),
    );
    zip.finish()
}

/// A ZIP archive of deflated entries (no ZIP64: exports stay far below 4 GB).
struct ZipWriter {
    out: Vec<u8>,
    central: Vec<u8>,
    entries: u16,
    dos_time: u16,
    dos_date: u16,
}

impl ZipWriter {
    fn new(now: NaiveDateTime) -> Self {
        let year = u16::try_from(now.year().clamp(1980, 2107) - 1980).unwrap_or(0);
        let part = |v: u32| u16::try_from(v).unwrap_or(0);
        Self {
            out: Vec::new(),
            central: Vec::new(),
            entries: 0,
            dos_time: (part(now.hour()) << 11)
                | (part(now.minute()) << 5)
                | (part(now.second()) / 2),
            dos_date: (year << 9) | (part(now.month()) << 5) | part(now.day()),
        }
    }

    fn add(&mut self, name: &str, data: &[u8]) {
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
        // Writing to a `Vec` cannot fail.
        let _ = encoder.write_all(data);
        let compressed = encoder.finish().unwrap_or_default();
        let mut crc = Crc::new();
        crc.update(data);
        let crc = crc.sum();
        let offset = u32::try_from(self.out.len()).unwrap_or(u32::MAX);
        let compressed_len = u32::try_from(compressed.len()).unwrap_or(u32::MAX);
        let len = u32::try_from(data.len()).unwrap_or(u32::MAX);
        let name_len = u16::try_from(name.len()).unwrap_or(u16::MAX);
        // UTF-8 names (bit 11), deflate (8), version 2.0.
        let common = |buf: &mut Vec<u8>| {
            buf.extend_from_slice(&20u16.to_le_bytes());
            buf.extend_from_slice(&(1u16 << 11).to_le_bytes());
            buf.extend_from_slice(&8u16.to_le_bytes());
            buf.extend_from_slice(&self.dos_time.to_le_bytes());
            buf.extend_from_slice(&self.dos_date.to_le_bytes());
            buf.extend_from_slice(&crc.to_le_bytes());
            buf.extend_from_slice(&compressed_len.to_le_bytes());
            buf.extend_from_slice(&len.to_le_bytes());
            buf.extend_from_slice(&name_len.to_le_bytes());
            buf.extend_from_slice(&0u16.to_le_bytes());
        };

        let mut local = Vec::new();
        local.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        common(&mut local);
        local.extend_from_slice(name.as_bytes());

        let mut central = Vec::new();
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes()); // version made by
        common(&mut central);
        central.extend_from_slice(&0u16.to_le_bytes()); // comment length
        central.extend_from_slice(&0u16.to_le_bytes()); // disk number
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attributes
        central.extend_from_slice(&0u32.to_le_bytes()); // external attributes
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());

        self.out.extend_from_slice(&local);
        self.out.extend_from_slice(&compressed);
        self.central.extend_from_slice(&central);
        self.entries += 1;
    }

    fn finish(mut self) -> Vec<u8> {
        let offset = u32::try_from(self.out.len()).unwrap_or(u32::MAX);
        let size = u32::try_from(self.central.len()).unwrap_or(u32::MAX);
        self.out.extend_from_slice(&self.central);
        self.out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        self.out.extend_from_slice(&0u16.to_le_bytes());
        self.out.extend_from_slice(&0u16.to_le_bytes());
        self.out.extend_from_slice(&self.entries.to_le_bytes());
        self.out.extend_from_slice(&self.entries.to_le_bytes());
        self.out.extend_from_slice(&size.to_le_bytes());
        self.out.extend_from_slice(&offset.to_le_bytes());
        self.out.extend_from_slice(&0u16.to_le_bytes());
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_columns_like_string_next() {
        assert_eq!(column_name(0), "A");
        assert_eq!(column_name(25), "Z");
        assert_eq!(column_name(26), "AA");
        assert_eq!(column_name(701), "ZZ");
        assert_eq!(column_name(702), "AAA");
    }

    #[test]
    fn escapes_values_like_xlsxtream() {
        assert_eq!(escape_value("a & <b> \"c\""), "a &amp; &lt;b&gt; \"c\"");
        assert_eq!(escape_value("_x00A0_ and _x12_"), "_x005f_x00A0_ and _x12_");
        assert_eq!(escape_value("bell\u{7}"), "bell_x0007_");
        assert_eq!(escape_value("tab\tok"), "tab\tok");
        assert_eq!(escape_attr("a\"b'<"), "a&quot;b'&lt;");
    }

    #[test]
    fn writes_rows_like_xlsxtream() {
        let row = vec![
            Some(Cell::Text("Name".into())),
            None,
            Some(Cell::Text(String::new())),
            Some(Cell::Number("1.5".into())),
            Some(Cell::Bool(true)),
        ];
        assert_eq!(
            row_xml(&row, 2),
            "<row r=\"2\"><c r=\"A2\" t=\"inlineStr\"><is><t>Name</t></is></c><c r=\"D2\" t=\"n\"><v>1.5</v></c><c r=\"E2\" t=\"b\"><v>1</v></c></row>"
        );
    }

    #[test]
    fn writes_a_readable_zip() {
        let now = chrono::NaiveDate::from_ymd_opt(2026, 12, 12)
            .and_then(|d| d.and_hms_opt(10, 30, 0))
            .expect("valid time");
        let data = workbook("2026-12-12", &[vec![Some(Cell::Text("x".into()))]], now);
        assert!(data.starts_with(b"PK\x03\x04"));
        // The end of central directory record lists six entries.
        let eocd = &data[data.len() - 22..];
        assert_eq!(&eocd[..4], b"PK\x05\x06");
        assert_eq!(u16::from_le_bytes([eocd[10], eocd[11]]), 6);
    }
}
