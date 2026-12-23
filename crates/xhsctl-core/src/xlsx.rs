//! 极简 XLSX（OOXML 电子表格）写出器。
//!
//! 面向运营导出场景：只写不读，无外部依赖。ZIP 容器使用 Stored（不压缩）方式，
//! 单元格使用内联字符串与整数，附带居中首行冻结与自动筛选，Excel / Numbers /
//! LibreOffice 均可直接打开。

use std::fmt::Write as _;

/// 单元格值。
#[derive(Debug, Clone, PartialEq)]
pub enum Cell {
    /// 文本（内联字符串，保留空白）。
    Text(String),
    /// 64 位整数（写入数值单元格）。
    Int(i64),
    /// 浮点数（非有限值写成空文本，避免生成非法 XML）。
    Float(f64),
}

impl From<&str> for Cell {
    fn from(value: &str) -> Self {
        Self::Text(value.to_owned())
    }
}

impl From<String> for Cell {
    fn from(value: String) -> Self {
        Self::Text(value)
    }
}

impl From<i64> for Cell {
    fn from(value: i64) -> Self {
        Self::Int(value)
    }
}

impl From<f64> for Cell {
    fn from(value: f64) -> Self {
        Self::Float(value)
    }
}

/// 一个工作表：名称 + 行（每行若干单元格）。
#[derive(Debug, Clone)]
pub struct Sheet {
    name: String,
    rows: Vec<Vec<Cell>>,
}

impl Sheet {
    /// 创建空工作表（名称中的非法字符会在写出时替换，超长会截断）。
    #[must_use]
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            rows: Vec::new(),
        }
    }

    /// 追加一行。
    pub fn push_row(&mut self, row: Vec<Cell>) {
        self.rows.push(row);
    }

    /// 数据行数。
    #[must_use]
    pub fn row_count(&self) -> usize {
        self.rows.len()
    }
}

/// 工作簿：若干工作表。
#[derive(Debug, Clone, Default)]
pub struct Workbook {
    sheets: Vec<Sheet>,
}

impl Workbook {
    /// 创建空工作簿。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 追加一个工作表（名字重复时写出阶段自动加序号区分）。
    #[must_use]
    pub fn with_sheet(mut self, sheet: Sheet) -> Self {
        self.sheets.push(sheet);
        self
    }

    /// 工作表数量。
    #[must_use]
    pub fn sheet_count(&self) -> usize {
        self.sheets.len()
    }

    /// 写出完整 `.xlsx` 字节（ZIP 容器，Stored 不压缩）。
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let fallback = Sheet::new("Sheet1");
        let sheets: Vec<&Sheet> = if self.sheets.is_empty() {
            vec![&fallback]
        } else {
            self.sheets.iter().collect()
        };
        let mut names: Vec<String> = Vec::with_capacity(sheets.len());
        for (index, sheet) in sheets.iter().enumerate() {
            let mut name = sanitize_sheet_name(&sheet.name, index);
            // 去重：重名追加 ~2、~3…
            let mut suffix = 2usize;
            while names.iter().any(|existing| existing == &name) {
                let trimmed: String = name.chars().take(28).collect();
                name = format!("{trimmed}~{suffix}");
                suffix += 1;
            }
            names.push(name);
        }
        let mut files: Vec<(String, Vec<u8>)> = Vec::with_capacity(sheets.len() + 5);
        files.push((
            "[Content_Types].xml".to_owned(),
            content_types(sheets.len()).into_bytes(),
        ));
        files.push(("_rels/.rels".to_owned(), root_rels().into_bytes()));
        files.push((
            "xl/workbook.xml".to_owned(),
            workbook_xml(&names).into_bytes(),
        ));
        files.push((
            "xl/_rels/workbook.xml.rels".to_owned(),
            workbook_rels(sheets.len()).into_bytes(),
        ));
        files.push(("xl/styles.xml".to_owned(), styles_xml().into_bytes()));
        for (index, sheet) in sheets.iter().enumerate() {
            files.push((
                format!("xl/worksheets/sheet{}.xml", index + 1),
                sheet_xml(sheet).into_bytes(),
            ));
        }
        build_stored_zip(&files)
    }
}

/// 工作表名：去掉 Excel 禁用字符 `[]:*?/\`，限制 31 字符，空名回退 `SheetN`。
#[must_use]
pub fn sanitize_sheet_name(raw: &str, index: usize) -> String {
    let cleaned: String = raw
        .chars()
        .map(|ch| {
            if matches!(ch, '[' | ']' | ':' | '*' | '?' | '/' | '\\') {
                '_'
            } else if ch.is_control() {
                ' '
            } else {
                ch
            }
        })
        .collect();
    let trimmed = cleaned.trim();
    let name: String = trimmed.chars().take(31).collect();
    if name.is_empty() {
        format!("Sheet{}", index + 1)
    } else {
        name
    }
}

/// XML 文本转义（并剔除 XML 1.0 不允许的控制字符）。
fn escape_xml(text: &str, out: &mut String) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            ch if u32::from(ch) < 0x20 && !matches!(ch, '\t' | '\n' | '\r') => {}
            ch => out.push(ch),
        }
    }
}

/// 0 基列号 → Excel 列名（0→A，25→Z，26→AA）。
#[must_use]
pub fn column_name(mut index: usize) -> String {
    let mut letters = Vec::new();
    loop {
        letters.push(u8::try_from(index % 26).unwrap_or(0) + b'A');
        if index < 26 {
            break;
        }
        index = index / 26 - 1;
    }
    letters.reverse();
    String::from_utf8_lossy(&letters).into_owned()
}

fn content_types(sheet_count: usize) -> String {
    let mut xml = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>"#,
    );
    for index in 1..=sheet_count {
        let _ = write!(
            xml,
            r#"<Override PartName="/xl/worksheets/sheet{index}.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>"#
        );
    }
    xml.push_str("</Types>");
    xml
}

fn root_rels() -> String {
    String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#,
    )
}

fn workbook_xml(names: &[String]) -> String {
    let mut xml = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><bookViews><workbookView xWindow="0" yWindow="0" windowWidth="24000" windowHeight="12000"/></bookViews><sheets>"#,
    );
    for (index, name) in names.iter().enumerate() {
        let _ = write!(xml, r#"<sheet name=""#);
        escape_xml(name, &mut xml);
        let _ = write!(
            xml,
            r#"" sheetId="{}" r:id="rId{}"/>"#,
            index + 1,
            index + 1
        );
    }
    xml.push_str("</sheets></workbook>");
    xml
}

fn workbook_rels(sheet_count: usize) -> String {
    let mut xml = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
    );
    for index in 1..=sheet_count {
        let _ = write!(
            xml,
            r#"<Relationship Id="rId{index}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet{index}.xml"/>"#
        );
    }
    let _ = write!(
        xml,
        r#"<Relationship Id="rId{}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>"#,
        sheet_count + 1
    );
    xml.push_str("</Relationships>");
    xml
}

fn styles_xml() -> String {
    String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><fonts count="1"><font><sz val="11"/><name val="Calibri"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/></cellXfs><cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles></styleSheet>"#,
    )
}

fn sheet_xml(sheet: &Sheet) -> String {
    let mut xml = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetViews><sheetView workbookViewId="0"><pane ySplit="1" topLeftCell="A2" activePane="bottomLeft" state="frozen"/></sheetView></sheetViews><sheetData>"#,
    );
    let max_cols = sheet.rows.iter().map(Vec::len).max().unwrap_or(0);
    for (row_index, row) in sheet.rows.iter().enumerate() {
        let row_number = row_index + 1;
        let _ = write!(xml, r#"<row r="{row_number}">"#);
        for (col_index, cell) in row.iter().enumerate() {
            let reference = format!("{}{row_number}", column_name(col_index));
            match cell {
                Cell::Text(text) => {
                    let _ = write!(
                        xml,
                        r#"<c r="{reference}" t="inlineStr"><is><t xml:space="preserve">"#
                    );
                    escape_xml(text, &mut xml);
                    xml.push_str("</t></is></c>");
                }
                Cell::Int(value) => {
                    let _ = write!(xml, r#"<c r="{reference}"><v>{value}</v></c>"#);
                }
                Cell::Float(value) => {
                    if value.is_finite() {
                        let _ = write!(xml, r#"<c r="{reference}"><v>{value}</v></c>"#);
                    } else {
                        let _ =
                            write!(xml, r#"<c r="{reference}" t="inlineStr"><is><t/></is></c>"#);
                    }
                }
            }
        }
        xml.push_str("</row>");
    }
    xml.push_str("</sheetData>");
    if max_cols > 0 && !sheet.rows.is_empty() {
        let last_col = column_name(max_cols - 1);
        let _ = write!(
            xml,
            r#"<autoFilter ref="A1:{last_col}{}"/>"#,
            sheet.rows.len()
        );
    }
    xml.push_str("</worksheet>");
    xml
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// 组装 Stored（不压缩）ZIP：本地头 + 中央目录 + EOCD，固定 DOS 时间戳保证输出稳定。
fn build_stored_zip(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    const DOS_TIME: u16 = 0;
    const DOS_DATE: u16 = 0x0021; // 1980-01-01
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in files {
        let name_len = u16::try_from(name.len()).expect("ZIP 文件名长度不超过 64KiB");
        let size = u32::try_from(data.len()).expect("XLSX 单条目不超过 4GiB");
        let offset = u32::try_from(out.len()).expect("XLSX 总大小不超过 4GiB");
        let crc = crc32(data);
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&DOS_TIME.to_le_bytes());
        out.extend_from_slice(&DOS_DATE.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);

        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&DOS_TIME.to_le_bytes());
        central.extend_from_slice(&DOS_DATE.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&name_len.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let central_offset = u32::try_from(out.len()).expect("XLSX 总大小不超过 4GiB");
    let central_size = u32::try_from(central.len()).expect("中央目录不超过 4GiB");
    let count = u16::try_from(files.len()).expect("XLSX 条目数不超过 65535");
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&central_size.to_le_bytes());
    out.extend_from_slice(&central_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unzip_stored(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
        let mut entries = Vec::new();
        let mut offset = 0usize;
        while offset + 30 <= bytes.len() {
            let signature = u32::from_le_bytes([
                bytes[offset],
                bytes[offset + 1],
                bytes[offset + 2],
                bytes[offset + 3],
            ]);
            if signature != 0x0403_4b50 {
                break;
            }
            let method = u16::from_le_bytes([bytes[offset + 8], bytes[offset + 9]]);
            assert_eq!(method, 0, "应为 Stored 条目");
            let crc = u32::from_le_bytes([
                bytes[offset + 14],
                bytes[offset + 15],
                bytes[offset + 16],
                bytes[offset + 17],
            ]);
            let size = u32::from_le_bytes([
                bytes[offset + 18],
                bytes[offset + 19],
                bytes[offset + 20],
                bytes[offset + 21],
            ]) as usize;
            let name_len = u16::from_le_bytes([bytes[offset + 26], bytes[offset + 27]]) as usize;
            let extra_len = u16::from_le_bytes([bytes[offset + 28], bytes[offset + 29]]) as usize;
            let name_start = offset + 30;
            let data_start = name_start + name_len + extra_len;
            let name = String::from_utf8(bytes[name_start..name_start + name_len].to_vec())
                .expect("文件名 UTF-8");
            let data = bytes[data_start..data_start + size].to_vec();
            assert_eq!(crc32(&data), crc, "CRC 应匹配: {name}");
            entries.push((name, data));
            offset = data_start + size;
        }
        entries
    }

    #[test]
    fn crc32_matches_standard_vector() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn column_names_cover_boundaries() {
        assert_eq!(column_name(0), "A");
        assert_eq!(column_name(25), "Z");
        assert_eq!(column_name(26), "AA");
        assert_eq!(column_name(27), "AB");
        assert_eq!(column_name(701), "ZZ");
        assert_eq!(column_name(702), "AAA");
    }

    #[test]
    fn sheet_names_are_sanitized_and_deduped() {
        assert_eq!(sanitize_sheet_name("Notes", 0), "Notes");
        assert_eq!(sanitize_sheet_name("a/b:c*?[]\\", 0), "a_b_c_____");
        assert_eq!(sanitize_sheet_name("   ", 2), "Sheet3");
        assert_eq!(sanitize_sheet_name(&"字".repeat(40), 0).chars().count(), 31);
        let workbook = Workbook::new()
            .with_sheet(Sheet::new("重复"))
            .with_sheet(Sheet::new("重复"));
        let files = unzip_stored(&workbook.to_bytes());
        let workbook_xml = String::from_utf8(
            files
                .iter()
                .find(|(name, _)| name == "xl/workbook.xml")
                .expect("workbook.xml")
                .1
                .clone(),
        )
        .expect("UTF-8");
        assert!(workbook_xml.contains(r#"name="重复""#), "{workbook_xml}");
        assert!(workbook_xml.contains(r#"name="重复~2""#), "{workbook_xml}");
    }

    #[test]
    fn workbook_contains_escaped_text_numbers_and_filters() {
        let mut notes = Sheet::new("Notes");
        notes.push_row(vec![Cell::from("标题"), Cell::from("点赞")]);
        notes.push_row(vec![Cell::from("咖啡 & <茶> \"限定\""), Cell::Int(1_200)]);
        let mut series = Sheet::new("Series");
        series.push_row(vec![Cell::from("ts"), Cell::from("liked")]);
        series.push_row(vec![
            Cell::Int(1_700_000_000_000),
            Cell::Int(7),
            Cell::Float(1.25),
        ]);
        let workbook = Workbook::new().with_sheet(notes).with_sheet(series);
        assert_eq!(workbook.sheet_count(), 2);
        let bytes = workbook.to_bytes();
        assert_eq!(&bytes[..4], b"PK\x03\x04");
        let files = unzip_stored(&bytes);
        let names: Vec<&str> = files.iter().map(|(name, _)| name.as_str()).collect();
        for expected in [
            "[Content_Types].xml",
            "_rels/.rels",
            "xl/workbook.xml",
            "xl/_rels/workbook.xml.rels",
            "xl/styles.xml",
            "xl/worksheets/sheet1.xml",
            "xl/worksheets/sheet2.xml",
        ] {
            assert!(names.contains(&expected), "缺少条目 {expected}: {names:?}");
        }
        let sheet1 = String::from_utf8(
            files
                .iter()
                .find(|(name, _)| name == "xl/worksheets/sheet1.xml")
                .expect("sheet1")
                .1
                .clone(),
        )
        .expect("UTF-8");
        assert!(
            sheet1.contains("咖啡 &amp; &lt;茶&gt; &quot;限定&quot;"),
            "{sheet1}"
        );
        assert!(sheet1.contains(r#"<c r="B2"><v>1200</v></c>"#), "{sheet1}");
        assert!(sheet1.contains(r#"<autoFilter ref="A1:B2"/>"#), "{sheet1}");
        assert!(sheet1.contains("state=\"frozen\""), "{sheet1}");
        let sheet2 = String::from_utf8(
            files
                .iter()
                .find(|(name, _)| name == "xl/worksheets/sheet2.xml")
                .expect("sheet2")
                .1
                .clone(),
        )
        .expect("UTF-8");
        assert!(
            sheet2.contains(r#"<c r="A2"><v>1700000000000</v></c>"#),
            "{sheet2}"
        );
        assert!(sheet2.contains(r#"<c r="C2"><v>1.25</v></c>"#), "{sheet2}");
    }

    #[test]
    fn empty_workbook_has_default_sheet() {
        let workbook = Workbook::new();
        let files = unzip_stored(&workbook.to_bytes());
        assert!(
            files
                .iter()
                .any(|(name, _)| name == "xl/worksheets/sheet1.xml")
        );
        let workbook_xml = String::from_utf8(
            files
                .iter()
                .find(|(name, _)| name == "xl/workbook.xml")
                .expect("workbook.xml")
                .1
                .clone(),
        )
        .expect("UTF-8");
        assert!(workbook_xml.contains(r#"name="Sheet1""#), "{workbook_xml}");
    }

    #[test]
    fn control_characters_are_dropped_from_xml() {
        let mut out = String::new();
        escape_xml("a\u{0001}b\tc", &mut out);
        assert_eq!(out, "ab\tc");
    }
}
