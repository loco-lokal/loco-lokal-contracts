//! QR code generation ported from `rqrcode_core` 2.1.0 plus the SVG export of `rqrcode` 3.2.0.
//!
//! Rails renders share-link QR codes with
//! `RQRCode::QRCode.new(url, level: :m).as_svg(viewbox: true)`; this module reproduces that output
//! byte for byte. In particular the mask is chosen exactly like `rqrcode_core` does (Arase's
//! penalty rules in `QRUtil.get_lost_points`, scored on a matrix built in test mode), which is not
//! the ISO 18004 penalty most QR crates implement, so an external crate would pick other masks.

use std::fmt::{self, Write as _};

/// `RQRCode::QRCode.new(data, level: :m).as_svg(viewbox: true)`.
///
/// # Panics
///
/// Panics if `data` does not fit in a version 40 QR code (more than 2331 bytes), where Rails
/// raises `RQRCodeCore::QRCodeRunTimeError`.
#[must_use]
pub fn svg_level_m(data: &str) -> String {
    QrCode::new(data, Level::M)
        .expect("data fits in a version 40 QR code")
        .as_svg_viewbox()
}

/// Error correction level (`level:` option).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// 7% of the code can be restored.
    L,
    /// 15% of the code can be restored.
    M,
    /// 25% of the code can be restored.
    Q,
    /// 30% of the code can be restored.
    H,
}

impl Level {
    /// `QRERRORCORRECTLEVEL`, the value encoded in the format information.
    const fn format_code(self) -> u32 {
        match self {
            Self::L => 1,
            Self::M => 0,
            Self::Q => 3,
            Self::H => 2,
        }
    }

    /// Row offset into `RS_BLOCK_TABLE` and index into `MAX_BITS`.
    const fn table_index(self) -> usize {
        match self {
            Self::L => 0,
            Self::M => 1,
            Self::Q => 2,
            Self::H => 3,
        }
    }
}

/// Encoding mode picked automatically for a single `String` segment (`QRSegment`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// `:mode_number`.
    Number,
    /// `:mode_alpha_numk`.
    Alphanumeric,
    /// `:mode_8bit_byte`.
    Byte,
}

impl Mode {
    /// Ruby checks numeric first, then alphanumeric, else 8-bit byte. An empty string is numeric.
    fn detect(data: &str) -> Self {
        if data.bytes().all(|b| b.is_ascii_digit()) {
            Self::Number
        } else if data.bytes().all(|b| alphanumeric_value(b).is_some()) {
            Self::Alphanumeric
        } else {
            Self::Byte
        }
    }

    /// `QRMODE`, the 4-bit mode indicator.
    const fn indicator(self) -> u32 {
        match self {
            Self::Number => 1,
            Self::Alphanumeric => 2,
            Self::Byte => 4,
        }
    }

    /// `QRUtil.get_length_in_bits`.
    const fn length_bits(self, version: usize) -> usize {
        let macro_version = if version <= 9 {
            0
        } else if version <= 26 {
            1
        } else {
            2
        };
        match self {
            Self::Number => [10, 12, 14][macro_version],
            Self::Alphanumeric => [9, 11, 13][macro_version],
            Self::Byte => [8, 16, 16][macro_version],
        }
    }
}

/// The data does not fit in a version 40 QR code at the requested level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DataTooLong;

impl fmt::Display for DataTooLong {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Data length exceed maximum capacity of version 40")
    }
}

impl std::error::Error for DataTooLong {}

/// A finished QR code (`RQRCodeCore::QRCode`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QrCode {
    version: usize,
    mode: Mode,
    mask_pattern: u8,
    /// `modules[row][col]`, `true` is dark.
    modules: Vec<Vec<bool>>,
}

impl QrCode {
    /// `RQRCodeCore::QRCode.new(data, level: level)` with automatic mode and minimum version.
    pub fn new(data: &str, level: Level) -> Result<Self, DataTooLong> {
        let mode = Mode::detect(data);
        let version = minimum_version(data, mode, level)?;
        let bytes = create_data(version, level, data, mode);
        let mut builder = Builder::new(version, level, bytes);
        let mask_pattern = builder.best_mask_pattern();
        builder.make_impl(false, mask_pattern);
        let modules = builder
            .modules
            .into_iter()
            .map(|row| row.into_iter().map(|m| m.unwrap_or(false)).collect())
            .collect();
        Ok(Self {
            version,
            mode,
            mask_pattern,
            modules,
        })
    }

    /// QR version, 1 to 40.
    #[must_use]
    pub const fn version(&self) -> usize {
        self.version
    }

    /// Encoding mode chosen for the data.
    #[must_use]
    pub const fn mode(&self) -> Mode {
        self.mode
    }

    /// Mask pattern (0 to 7) chosen by `get_best_mask_pattern`.
    #[must_use]
    pub const fn mask_pattern(&self) -> u8 {
        self.mask_pattern
    }

    /// Number of modules per side.
    #[must_use]
    pub fn module_count(&self) -> usize {
        self.modules.len()
    }

    /// Whether the module at `row`, `col` is dark (`checked?`).
    #[must_use]
    pub fn is_dark(&self, row: usize, col: usize) -> bool {
        self.modules[row][col]
    }

    /// `as_svg(viewbox: true)` with all other options at their defaults (module size 11, no
    /// offset, color `000`, no fill, `crispEdges`, standalone, `<rect>` per dark module).
    #[must_use]
    pub fn as_svg_viewbox(&self) -> String {
        format!(
            r#"<?xml version="1.0" standalone="yes"?>{}"#,
            self.svg_tag("")
        )
    }

    /// `as_svg(viewbox: true, svg_attributes:)` without the XML declaration (as views
    /// strip it): `attributes` are written after `shape-rendering`.
    #[must_use]
    pub fn as_svg_viewbox_with_attributes(&self, attributes: &str) -> String {
        self.svg_tag(attributes)
    }

    fn svg_tag(&self, attributes: &str) -> String {
        const MODULE_SIZE: usize = 11;
        let size = self.module_count() * MODULE_SIZE;
        let mut out = String::with_capacity(400 + self.module_count().pow(2) * 35);
        write!(
            out,
            r#"<svg version="1.1" xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" xmlns:ev="http://www.w3.org/2001/xml-events" viewBox="0 0 {size} {size}" shape-rendering="crispEdges"{}{attributes}>"#,
            if attributes.is_empty() { "" } else { " " }
        )
        .expect("writing to a String cannot fail");
        for (c, row) in self.modules.iter().enumerate() {
            for (r, &dark) in row.iter().enumerate() {
                if dark {
                    let x = r * MODULE_SIZE;
                    let y = c * MODULE_SIZE;
                    write!(
                        out,
                        r##"<rect width="{MODULE_SIZE}" height="{MODULE_SIZE}" x="{x}" y="{y}" fill="#000"/>"##
                    )
                    .expect("writing to a String cannot fail");
                }
            }
        }
        out.push_str("</svg>");
        out
    }
}

/// `QRMAXBITS`, indexed by `Level::table_index` then `version - 1`.
const MAX_BITS: [[usize; 40]; 4] = [
    [
        152, 272, 440, 640, 864, 1088, 1248, 1552, 1856, 2192, 2592, 2960, 3424, 3688, 4184, 4712,
        5176, 5768, 6360, 6888, 7456, 8048, 8752, 9392, 10_208, 10_960, 11_744, 12_248, 13_048,
        13_880, 14_744, 15_640, 16_568, 17_528, 18_448, 19_472, 20_528, 21_616, 22_496, 23_648,
    ],
    [
        128, 224, 352, 512, 688, 864, 992, 1232, 1456, 1728, 2032, 2320, 2672, 2920, 3320, 3624,
        4056, 4504, 5016, 5352, 5712, 6256, 6880, 7312, 8000, 8496, 9024, 9544, 10_136, 10_984,
        11_640, 12_328, 13_048, 13_800, 14_496, 15_312, 15_936, 16_816, 17_728, 18_672,
    ],
    [
        104, 176, 272, 384, 496, 608, 704, 880, 1056, 1232, 1440, 1648, 1952, 2088, 2360, 2600,
        2936, 3176, 3560, 3880, 4096, 4544, 4912, 5312, 5744, 6032, 6464, 6968, 7288, 7880, 8264,
        8920, 9368, 9848, 10_288, 10_832, 11_408, 12_016, 12_656, 13_328,
    ],
    [
        72, 128, 208, 288, 368, 480, 528, 688, 800, 976, 1120, 1264, 1440, 1576, 1784, 2024, 2264,
        2504, 2728, 3080, 3248, 3536, 3712, 4112, 4304, 4768, 5024, 5288, 5608, 5960, 6344, 6760,
        7208, 7688, 7888, 8432, 8768, 9136, 9776, 10_208,
    ],
];

/// `QRRSBlock::RS_BLOCK_TABLE`: per version, rows L, M, Q, H of
/// `[count, total_count, data_count]` groups (a missing second group is all zeros).
const RS_BLOCK_TABLE: [[usize; 6]; 160] = [
    [1, 26, 19, 0, 0, 0],
    [1, 26, 16, 0, 0, 0],
    [1, 26, 13, 0, 0, 0],
    [1, 26, 9, 0, 0, 0],
    [1, 44, 34, 0, 0, 0],
    [1, 44, 28, 0, 0, 0],
    [1, 44, 22, 0, 0, 0],
    [1, 44, 16, 0, 0, 0],
    [1, 70, 55, 0, 0, 0],
    [1, 70, 44, 0, 0, 0],
    [2, 35, 17, 0, 0, 0],
    [2, 35, 13, 0, 0, 0],
    [1, 100, 80, 0, 0, 0],
    [2, 50, 32, 0, 0, 0],
    [2, 50, 24, 0, 0, 0],
    [4, 25, 9, 0, 0, 0],
    [1, 134, 108, 0, 0, 0],
    [2, 67, 43, 0, 0, 0],
    [2, 33, 15, 2, 34, 16],
    [2, 33, 11, 2, 34, 12],
    [2, 86, 68, 0, 0, 0],
    [4, 43, 27, 0, 0, 0],
    [4, 43, 19, 0, 0, 0],
    [4, 43, 15, 0, 0, 0],
    [2, 98, 78, 0, 0, 0],
    [4, 49, 31, 0, 0, 0],
    [2, 32, 14, 4, 33, 15],
    [4, 39, 13, 1, 40, 14],
    [2, 121, 97, 0, 0, 0],
    [2, 60, 38, 2, 61, 39],
    [4, 40, 18, 2, 41, 19],
    [4, 40, 14, 2, 41, 15],
    [2, 146, 116, 0, 0, 0],
    [3, 58, 36, 2, 59, 37],
    [4, 36, 16, 4, 37, 17],
    [4, 36, 12, 4, 37, 13],
    [2, 86, 68, 2, 87, 69],
    [4, 69, 43, 1, 70, 44],
    [6, 43, 19, 2, 44, 20],
    [6, 43, 15, 2, 44, 16],
    [4, 101, 81, 0, 0, 0],
    [1, 80, 50, 4, 81, 51],
    [4, 50, 22, 4, 51, 23],
    [3, 36, 12, 8, 37, 13],
    [2, 116, 92, 2, 117, 93],
    [6, 58, 36, 2, 59, 37],
    [4, 46, 20, 6, 47, 21],
    [7, 42, 14, 4, 43, 15],
    [4, 133, 107, 0, 0, 0],
    [8, 59, 37, 1, 60, 38],
    [8, 44, 20, 4, 45, 21],
    [12, 33, 11, 4, 34, 12],
    [3, 145, 115, 1, 146, 116],
    [4, 64, 40, 5, 65, 41],
    [11, 36, 16, 5, 37, 17],
    [11, 36, 12, 5, 37, 13],
    [5, 109, 87, 1, 110, 88],
    [5, 65, 41, 5, 66, 42],
    [5, 54, 24, 7, 55, 25],
    [11, 36, 12, 7, 37, 13],
    [5, 122, 98, 1, 123, 99],
    [7, 73, 45, 3, 74, 46],
    [15, 43, 19, 2, 44, 20],
    [3, 45, 15, 13, 46, 16],
    [1, 135, 107, 5, 136, 108],
    [10, 74, 46, 1, 75, 47],
    [1, 50, 22, 15, 51, 23],
    [2, 42, 14, 17, 43, 15],
    [5, 150, 120, 1, 151, 121],
    [9, 69, 43, 4, 70, 44],
    [17, 50, 22, 1, 51, 23],
    [2, 42, 14, 19, 43, 15],
    [3, 141, 113, 4, 142, 114],
    [3, 70, 44, 11, 71, 45],
    [17, 47, 21, 4, 48, 22],
    [9, 39, 13, 16, 40, 14],
    [3, 135, 107, 5, 136, 108],
    [3, 67, 41, 13, 68, 42],
    [15, 54, 24, 5, 55, 25],
    [15, 43, 15, 10, 44, 16],
    [4, 144, 116, 4, 145, 117],
    [17, 68, 42, 0, 0, 0],
    [17, 50, 22, 6, 51, 23],
    [19, 46, 16, 6, 47, 17],
    [2, 139, 111, 7, 140, 112],
    [17, 74, 46, 0, 0, 0],
    [7, 54, 24, 16, 55, 25],
    [34, 37, 13, 0, 0, 0],
    [4, 151, 121, 5, 152, 122],
    [4, 75, 47, 14, 76, 48],
    [11, 54, 24, 14, 55, 25],
    [16, 45, 15, 14, 46, 16],
    [6, 147, 117, 4, 148, 118],
    [6, 73, 45, 14, 74, 46],
    [11, 54, 24, 16, 55, 25],
    [30, 46, 16, 2, 47, 17],
    [8, 132, 106, 4, 133, 107],
    [8, 75, 47, 13, 76, 48],
    [7, 54, 24, 22, 55, 25],
    [22, 45, 15, 13, 46, 16],
    [10, 142, 114, 2, 143, 115],
    [19, 74, 46, 4, 75, 47],
    [28, 50, 22, 6, 51, 23],
    [33, 46, 16, 4, 47, 17],
    [8, 152, 122, 4, 153, 123],
    [22, 73, 45, 3, 74, 46],
    [8, 53, 23, 26, 54, 24],
    [12, 45, 15, 28, 46, 16],
    [3, 147, 117, 10, 148, 118],
    [3, 73, 45, 23, 74, 46],
    [4, 54, 24, 31, 55, 25],
    [11, 45, 15, 31, 46, 16],
    [7, 146, 116, 7, 147, 117],
    [21, 73, 45, 7, 74, 46],
    [1, 53, 23, 37, 54, 24],
    [19, 45, 15, 26, 46, 16],
    [5, 145, 115, 10, 146, 116],
    [19, 75, 47, 10, 76, 48],
    [15, 54, 24, 25, 55, 25],
    [23, 45, 15, 25, 46, 16],
    [13, 145, 115, 3, 146, 116],
    [2, 74, 46, 29, 75, 47],
    [42, 54, 24, 1, 55, 25],
    [23, 45, 15, 28, 46, 16],
    [17, 145, 115, 0, 0, 0],
    [10, 74, 46, 23, 75, 47],
    [10, 54, 24, 35, 55, 25],
    [19, 45, 15, 35, 46, 16],
    [17, 145, 115, 1, 146, 116],
    [14, 74, 46, 21, 75, 47],
    [29, 54, 24, 19, 55, 25],
    [11, 45, 15, 46, 46, 16],
    [13, 145, 115, 6, 146, 116],
    [14, 74, 46, 23, 75, 47],
    [44, 54, 24, 7, 55, 25],
    [59, 46, 16, 1, 47, 17],
    [12, 151, 121, 7, 152, 122],
    [12, 75, 47, 26, 76, 48],
    [39, 54, 24, 14, 55, 25],
    [22, 45, 15, 41, 46, 16],
    [6, 151, 121, 14, 152, 122],
    [6, 75, 47, 34, 76, 48],
    [46, 54, 24, 10, 55, 25],
    [2, 45, 15, 64, 46, 16],
    [17, 152, 122, 4, 153, 123],
    [29, 74, 46, 14, 75, 47],
    [49, 54, 24, 10, 55, 25],
    [24, 45, 15, 46, 46, 16],
    [4, 152, 122, 18, 153, 123],
    [13, 74, 46, 32, 75, 47],
    [48, 54, 24, 14, 55, 25],
    [42, 45, 15, 32, 46, 16],
    [20, 147, 117, 4, 148, 118],
    [40, 75, 47, 7, 76, 48],
    [43, 54, 24, 22, 55, 25],
    [10, 45, 15, 67, 46, 16],
    [19, 148, 118, 6, 149, 119],
    [18, 75, 47, 31, 76, 48],
    [34, 54, 24, 34, 55, 25],
    [20, 45, 15, 61, 46, 16],
];

/// `QRUtil::PATTERN_POSITION_TABLE`.
const PATTERN_POSITIONS: [&[usize]; 40] = [
    &[],
    &[6, 18],
    &[6, 22],
    &[6, 26],
    &[6, 30],
    &[6, 34],
    &[6, 22, 38],
    &[6, 24, 42],
    &[6, 26, 46],
    &[6, 28, 50],
    &[6, 30, 54],
    &[6, 32, 58],
    &[6, 34, 62],
    &[6, 26, 46, 66],
    &[6, 26, 48, 70],
    &[6, 26, 50, 74],
    &[6, 30, 54, 78],
    &[6, 30, 56, 82],
    &[6, 30, 58, 86],
    &[6, 34, 62, 90],
    &[6, 28, 50, 72, 94],
    &[6, 26, 50, 74, 98],
    &[6, 30, 54, 78, 102],
    &[6, 28, 54, 80, 106],
    &[6, 32, 58, 84, 110],
    &[6, 30, 58, 86, 114],
    &[6, 34, 62, 90, 118],
    &[6, 26, 50, 74, 98, 122],
    &[6, 30, 54, 78, 102, 126],
    &[6, 26, 52, 78, 104, 130],
    &[6, 30, 56, 82, 108, 134],
    &[6, 34, 60, 86, 112, 138],
    &[6, 30, 58, 86, 114, 142],
    &[6, 34, 62, 90, 118, 146],
    &[6, 30, 54, 78, 102, 126, 150],
    &[6, 24, 50, 76, 102, 128, 154],
    &[6, 28, 54, 80, 106, 132, 158],
    &[6, 32, 58, 84, 110, 136, 162],
    &[6, 26, 54, 82, 110, 138, 166],
    &[6, 30, 58, 86, 114, 142, 170],
];

const G15: u32 = 1 << 10 | 1 << 8 | 1 << 5 | 1 << 4 | 1 << 2 | 1 << 1 | 1;
const G18: u32 = 1 << 12 | 1 << 11 | 1 << 10 | 1 << 9 | 1 << 8 | 1 << 5 | 1 << 2 | 1;
const G15_MASK: u32 = 1 << 14 | 1 << 12 | 1 << 10 | 1 << 4 | 1 << 1;

const PAD0: u32 = 0xEC;
const PAD1: u32 = 0x11;

/// Index of an alphanumeric-mode character in `RQRCodeCore::ALPHANUMERIC`.
fn alphanumeric_value(b: u8) -> Option<u32> {
    const ALPHANUMERIC: &[u8; 45] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:";
    ALPHANUMERIC
        .iter()
        .position(|&c| c == b)
        .map(|i| u32::try_from(i).expect("index below 45"))
}

/// `QRSegment#content_size` (the data length is the byte size).
fn content_size(data: &str, mode: Mode) -> usize {
    let len = data.len();
    match mode {
        Mode::Number => {
            let extra = match len % 3 {
                1 => 4,
                2 => 7,
                _ => 0,
            };
            len / 3 * 10 + extra
        }
        Mode::Alphanumeric => len / 2 * 11 + if len.is_multiple_of(2) { 0 } else { 6 },
        Mode::Byte => len * 8,
    }
}

/// `QRCode#minimum_version`: the first version whose `QRMAXBITS` strictly exceeds the segment size.
fn minimum_version(data: &str, mode: Mode, level: Level) -> Result<usize, DataTooLong> {
    let content = content_size(data, mode);
    (1..=40)
        .find(|&version| {
            4 + mode.length_bits(version) + content < MAX_BITS[level.table_index()][version - 1]
        })
        .ok_or(DataTooLong)
}

/// `QRBitBuffer`.
struct BitBuffer {
    buffer: Vec<u8>,
    length: usize,
}

impl BitBuffer {
    fn put(&mut self, num: u32, length: usize) {
        for i in (0..length).rev() {
            self.put_bit((num >> i) & 1 == 1);
        }
    }

    fn put_bit(&mut self, bit: bool) {
        let index = self.length / 8;
        if self.buffer.len() <= index {
            self.buffer.push(0);
        }
        if bit {
            self.buffer[index] |= 0x80 >> (self.length % 8);
        }
        self.length += 1;
    }
}

fn len_u32(len: usize) -> u32 {
    u32::try_from(len).expect("QR data length fits in u32")
}

/// `QRCode.create_data`: segment bits, terminator, padding, then RS blocks interleaved.
fn create_data(version: usize, level: Level, data: &str, mode: Mode) -> Vec<u8> {
    let blocks = rs_blocks(version, level);
    let max_data_bits = blocks.iter().map(|&(_, dc)| dc).sum::<usize>() * 8;
    let mut buffer = BitBuffer {
        buffer: Vec::new(),
        length: 0,
    };

    buffer.put(mode.indicator(), 4);
    buffer.put(len_u32(data.len()), mode.length_bits(version));
    let bytes = data.as_bytes();
    match mode {
        Mode::Number => {
            for chunk in bytes.chunks(3) {
                let value = chunk
                    .iter()
                    .fold(0, |acc, &b| acc * 10 + u32::from(b - b'0'));
                buffer.put(value, [0, 4, 7, 10][chunk.len()]);
            }
        }
        Mode::Alphanumeric => {
            for chunk in bytes.chunks(2) {
                let value = |b: u8| alphanumeric_value(b).expect("validated alphanumeric");
                match *chunk {
                    [a, b] => buffer.put(value(a) * 45 + value(b), 11),
                    [a] => buffer.put(value(a), 6),
                    _ => unreachable!("chunks(2) yields one or two bytes"),
                }
            }
        }
        Mode::Byte => {
            for &b in bytes {
                buffer.put(u32::from(b), 8);
            }
        }
    }

    // end_of_message
    if buffer.length + 4 <= max_data_bits {
        buffer.put(0, 4);
    }
    // pad_until
    while !buffer.length.is_multiple_of(8) {
        buffer.put_bit(false);
    }
    while buffer.length < max_data_bits {
        buffer.put(PAD0, 8);
        if buffer.length < max_data_bits {
            buffer.put(PAD1, 8);
        }
    }

    create_bytes(&buffer.buffer, &blocks)
}

/// `QRRSBlock.get_rs_blocks` as `(total_count, data_count)` pairs.
fn rs_blocks(version: usize, level: Level) -> Vec<(usize, usize)> {
    let row = RS_BLOCK_TABLE[(version - 1) * 4 + level.table_index()];
    row.chunks(3)
        .flat_map(|group| std::iter::repeat_n((group[1], group[2]), group[0]))
        .collect()
}

/// `QRCode.create_bytes`: error correction per block, then data and EC codewords interleaved.
fn create_bytes(buffer: &[u8], blocks: &[(usize, usize)]) -> Vec<u8> {
    let gf = Galois::new();
    let mut offset = 0;
    let mut dc_data = Vec::with_capacity(blocks.len());
    let mut ec_data = Vec::with_capacity(blocks.len());
    for &(total, dc_count) in blocks {
        let dc = &buffer[offset..offset + dc_count];
        offset += dc_count;
        ec_data.push(gf.remainder(dc, total - dc_count));
        dc_data.push(dc);
    }

    let total: usize = blocks.iter().map(|&(total, _)| total).sum();
    let longest_data = blocks.iter().map(|&(_, dc)| dc).max().unwrap_or(0);
    let longest_ecc = blocks.iter().map(|&(t, dc)| t - dc).max().unwrap_or(0);
    let mut data = Vec::with_capacity(total);
    for i in 0..longest_data {
        data.extend(dc_data.iter().filter_map(|block| block.get(i)));
    }
    for i in 0..longest_ecc {
        data.extend(ec_data.iter().filter_map(|block| block.get(i)));
    }
    data
}

/// `QRMath`: GF(256) with the 0x11D primitive polynomial.
struct Galois {
    exp: [u8; 256],
    log: [usize; 256],
}

impl Galois {
    fn new() -> Self {
        let mut exp = [0u8; 256];
        let mut log = [0usize; 256];
        for (i, e) in exp.iter_mut().enumerate().take(8) {
            *e = 1 << i;
        }
        for i in 8..256 {
            exp[i] = exp[i - 4] ^ exp[i - 5] ^ exp[i - 6] ^ exp[i - 8];
        }
        for (i, &e) in exp.iter().enumerate().take(255) {
            log[usize::from(e)] = i;
        }
        Self { exp, log }
    }

    fn gexp(&self, n: usize) -> u8 {
        self.exp[n % 255]
    }

    fn mul(&self, a: u8, b: u8) -> u8 {
        if a == 0 || b == 0 {
            0
        } else {
            self.gexp(self.log[usize::from(a)] + self.log[usize::from(b)])
        }
    }

    /// `QRUtil.get_error_correct_polynomial`: `(x + a^0)(x + a^1)...`, highest degree first.
    fn generator(&self, ec_count: usize) -> Vec<u8> {
        let mut poly = vec![1u8];
        for i in 0..ec_count {
            let factor = [1, self.gexp(i)];
            let mut next = vec![0u8; poly.len() + 1];
            for (j, &p) in poly.iter().enumerate() {
                for (k, &f) in factor.iter().enumerate() {
                    next[j + k] ^= self.mul(p, f);
                }
            }
            poly = next;
        }
        poly
    }

    /// The `ec_count` low coefficients of `data * x^ec_count mod generator`, as computed by
    /// `QRPolynomial#mod` (whose `nil` padding entries behave as zeros).
    fn remainder(&self, data: &[u8], ec_count: usize) -> Vec<u8> {
        let generator = self.generator(ec_count);
        let mut msg = data.to_vec();
        msg.resize(data.len() + ec_count, 0);
        for i in 0..data.len() {
            let lead = msg[i];
            if lead != 0 {
                for (j, &g) in generator.iter().enumerate() {
                    msg[i + j] ^= self.mul(g, lead);
                }
            }
        }
        msg.split_off(data.len())
    }
}

/// `QRUtil.get_bch_digit`: number of significant bits.
const fn bch_digit(data: u32) -> u32 {
    data.bit_width()
}

/// `QRUtil.get_bch_format_info`.
const fn bch_format_info(data: u32) -> u32 {
    let mut d = data << 10;
    while bch_digit(d) >= bch_digit(G15) {
        d ^= G15 << (bch_digit(d) - bch_digit(G15));
    }
    ((data << 10) | d) ^ G15_MASK
}

/// `QRUtil.get_bch_version`.
const fn bch_version(data: u32) -> u32 {
    let mut d = data << 12;
    while bch_digit(d) >= bch_digit(G18) {
        d ^= G18 << (bch_digit(d) - bch_digit(G18));
    }
    (data << 12) | d
}

/// `QRMASKCOMPUTATIONS`.
const fn mask(pattern: u8, i: usize, j: usize) -> bool {
    match pattern {
        0 => (i + j).is_multiple_of(2),
        1 => i.is_multiple_of(2),
        2 => j.is_multiple_of(3),
        3 => (i + j).is_multiple_of(3),
        4 => (i / 2 + j / 3).is_multiple_of(2),
        5 => (i * j) % 2 + (i * j) % 3 == 0,
        6 => ((i * j) % 2 + (i * j) % 3).is_multiple_of(2),
        _ => ((i * j) % 3 + (i + j) % 2).is_multiple_of(2),
    }
}

/// The module matrix under construction (`@modules`, `nil` is "not yet placed").
struct Builder {
    version: usize,
    level: Level,
    count: usize,
    data: Vec<u8>,
    common_patterns: Vec<Vec<Option<bool>>>,
    modules: Vec<Vec<Option<bool>>>,
}

impl Builder {
    /// `prepare_common_patterns`.
    fn new(version: usize, level: Level, data: Vec<u8>) -> Self {
        let count = version * 4 + 17;
        let mut builder = Self {
            version,
            level,
            count,
            data,
            common_patterns: Vec::new(),
            modules: vec![vec![None; count]; count],
        };
        builder.place_position_probe_pattern(0, 0);
        builder.place_position_probe_pattern(count - 7, 0);
        builder.place_position_probe_pattern(0, count - 7);
        builder.place_position_adjust_pattern();
        builder.place_timing_pattern();
        builder.common_patterns = builder.modules.clone();
        builder
    }

    /// `get_best_mask_pattern`: the first mask with the fewest lost points, scored in test mode.
    fn best_mask_pattern(&mut self) -> u8 {
        let mut min_lost_point = 0.0;
        let mut pattern = 0;
        for i in 0..8 {
            self.make_impl(true, i);
            let lost_point = lost_points(&self.modules);
            if i == 0 || min_lost_point > lost_point {
                min_lost_point = lost_point;
                pattern = i;
            }
        }
        pattern
    }

    fn make_impl(&mut self, test: bool, mask_pattern: u8) {
        self.modules.clone_from(&self.common_patterns);
        self.place_format_info(test, mask_pattern);
        if self.version >= 7 {
            self.place_version_info(test);
        }
        self.map_data(mask_pattern);
    }

    fn place_position_probe_pattern(&mut self, row: usize, col: usize) {
        for r in -1..=7_isize {
            let Some(rr) = row.checked_add_signed(r).filter(|&rr| rr < self.count) else {
                continue;
            };
            for c in -1..=7_isize {
                let Some(cc) = col.checked_add_signed(c).filter(|&cc| cc < self.count) else {
                    continue;
                };
                let is_vert_line = (0..=6).contains(&r) && (c == 0 || c == 6);
                let is_horiz_line = (0..=6).contains(&c) && (r == 0 || r == 6);
                let is_square = (2..=4).contains(&r) && (2..=4).contains(&c);
                self.modules[rr][cc] = Some(is_vert_line || is_horiz_line || is_square);
            }
        }
    }

    fn place_position_adjust_pattern(&mut self) {
        let positions = PATTERN_POSITIONS[self.version - 1];
        for &row in positions {
            for &col in positions {
                if self.modules[row][col].is_some() {
                    continue;
                }
                for r in 0..5_usize {
                    for c in 0..5_usize {
                        let is_part = r == 0 || r == 4 || c == 0 || c == 4 || (r == 2 && c == 2);
                        self.modules[row + r - 2][col + c - 2] = Some(is_part);
                    }
                }
            }
        }
    }

    fn place_timing_pattern(&mut self) {
        for i in 8..self.count - 8 {
            let on = Some(i % 2 == 0);
            self.modules[i][6] = on;
            self.modules[6][i] = on;
        }
    }

    fn place_version_info(&mut self, test: bool) {
        let bits = bch_version(u32::try_from(self.version).expect("version fits in u32"));
        for i in 0..18 {
            let on = Some(!test && (bits >> i) & 1 == 1);
            self.modules[i / 3][i % 3 + self.count - 8 - 3] = on;
            self.modules[i % 3 + self.count - 8 - 3][i / 3] = on;
        }
    }

    fn place_format_info(&mut self, test: bool, mask_pattern: u8) {
        let bits = bch_format_info(self.level.format_code() << 3 | u32::from(mask_pattern));
        let n = self.count;
        for i in 0..15 {
            let on = Some(!test && (bits >> i) & 1 == 1);
            let row = if i < 6 {
                i
            } else if i < 8 {
                i + 1
            } else {
                n - 15 + i
            };
            self.modules[row][8] = on;
            let col = if i < 8 {
                n - i - 1
            } else if i < 9 {
                15 - i
            } else {
                15 - i - 1
            };
            self.modules[8][col] = on;
        }
        self.modules[n - 8][8] = Some(!test);
    }

    fn map_data(&mut self, mask_pattern: u8) {
        let n = self.count;
        let mut upward = true;
        let mut row = n - 1;
        let mut bit_index: i32 = 7;
        let mut byte_index = 0;
        let mut col = n - 1;
        loop {
            if col <= 6 {
                col -= 1;
            }
            loop {
                for c in 0..2 {
                    let cc = col - c;
                    if self.modules[row][cc].is_none() {
                        let mut dark = self
                            .data
                            .get(byte_index)
                            .is_some_and(|&b| (b >> bit_index) & 1 == 1);
                        if mask(mask_pattern, row, cc) {
                            dark = !dark;
                        }
                        self.modules[row][cc] = Some(dark);
                        bit_index -= 1;
                        if bit_index == -1 {
                            byte_index += 1;
                            bit_index = 7;
                        }
                    }
                }
                if upward {
                    if row == 0 {
                        upward = false;
                        break;
                    }
                    row -= 1;
                } else {
                    if row == n - 1 {
                        upward = true;
                        break;
                    }
                    row += 1;
                }
            }
            // `(module_count - 1).step(1, -2)` over the unadjusted column.
            let next = if col < 6 { col + 1 } else { col };
            if next < 3 {
                break;
            }
            col = next - 2;
        }
    }
}

/// `QRUtil.get_lost_points` (Arase's rules, not ISO 18004). Ruby adds the integer rules 1 to 3
/// and then the float rule 4, so the total is a float and must be compared as one.
#[allow(clippy::needless_range_loop)] // the rules compare neighbouring positions
fn lost_points(modules: &[Vec<Option<bool>>]) -> f64 {
    const PATTERN: [bool; 7] = [true, false, true, true, true, false, true];
    let n = modules.len();
    let max = n - 1;
    let mut points: u32 = 0;

    // Rule 1: a module with more than five same-colored neighbours in its 3x3 neighbourhood.
    for row in 0..n {
        for col in 0..n {
            let dark = modules[row][col];
            let mut same = 0;
            for r in row.saturating_sub(1)..=(row + 1).min(max) {
                for c in col.saturating_sub(1)..=(col + 1).min(max) {
                    if (r != row || c != col) && modules[r][c] == dark {
                        same += 1;
                    }
                }
            }
            if same > 5 {
                points += 3 + same - 5;
            }
        }
    }

    // Rule 2: 2x2 blocks of one color.
    for row in 0..max {
        for col in 0..max {
            let v = modules[row][col];
            if v == modules[row + 1][col]
                && v == modules[row][col + 1]
                && v == modules[row + 1][col + 1]
            {
                points += 3;
            }
        }
    }

    // Rule 3: dark-light-dark-dark-dark-light-dark in rows and columns.
    let dark = |r: usize, c: usize| modules[r][c] == Some(true);
    for a in 0..n {
        for b in 0..=(n - 7) {
            if (0..7).all(|k| dark(a, b + k) == PATTERN[k]) {
                points += 40;
            }
            if (0..7).all(|k| dark(b + k, a) == PATTERN[k]) {
                points += 40;
            }
        }
    }

    // Rule 4: deviation of the dark ratio from 50%.
    let dark_count = modules
        .iter()
        .flatten()
        .filter(|&&m| m == Some(true))
        .count();
    let to_f64 = |v: usize| f64::from(u32::try_from(v).expect("module count fits in u32"));
    let ratio = to_f64(dark_count) / to_f64(n * n);
    let ratio_delta = (100.0 * ratio - 50.0).abs() / 5.0;

    f64::from(points) + ratio_delta * 10.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Deserialize)]
    struct Golden {
        data: String,
        version: usize,
        mode: String,
        mask: u8,
        svg: String,
    }

    fn goldens() -> Vec<Golden> {
        serde_json::from_str(include_str!("../tests/fixtures/qr-golden.json")).unwrap()
    }

    #[test]
    fn qr_matches_rails_goldens() {
        let goldens = goldens();
        assert!(goldens.len() >= 20);
        for golden in goldens {
            let qr = QrCode::new(&golden.data, Level::M).unwrap();
            let mode = match qr.mode() {
                Mode::Number => "mode_number",
                Mode::Alphanumeric => "mode_alpha_numk",
                Mode::Byte => "mode_8bit_byte",
            };
            assert_eq!(mode, golden.mode, "mode for {:?}", golden.data);
            assert_eq!(
                qr.version(),
                golden.version,
                "version for {:?}",
                golden.data
            );
            assert_eq!(qr.mask_pattern(), golden.mask, "mask for {:?}", golden.data);
            assert!(
                svg_level_m(&golden.data) == golden.svg,
                "SVG mismatch for {:?}",
                golden.data
            );
        }
    }

    #[test]
    fn qr_goldens_exercise_every_mask() {
        let mut masks: Vec<u8> = goldens().iter().map(|g| g.mask).collect();
        masks.sort_unstable();
        masks.dedup();
        assert_eq!(masks, (0..8).collect::<Vec<_>>());
    }

    #[test]
    fn qr_capacity_limit() {
        // Version 40-M holds 2331 bytes (size must be strictly below 18672 bits).
        assert_eq!(
            QrCode::new(&"a".repeat(2331), Level::M).unwrap().version(),
            40
        );
        assert_eq!(QrCode::new(&"a".repeat(2332), Level::M), Err(DataTooLong));
    }
}
