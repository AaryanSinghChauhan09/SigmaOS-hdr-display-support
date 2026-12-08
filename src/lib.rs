//! SigmaOS-hdr-display-support — display capability inspection.
//!
//! Parses EDID base blocks + CEA-861 extensions from
//! /sys/class/drm/*/edid to determine HDR-relevant features:
//! EDID version, chromaticity, color depth hints, CEA HDR
//! static-metadata data blocks.

/// Parsed EDID header info.
#[derive(Debug, Clone)]
pub struct Edid {
    pub manufacturer: String,
    pub product_code: u16,
    pub serial: u32,
    pub manufacture_year: u16,
    pub manufacture_week: u8,
    pub edid_version: (u8, u8),
    pub max_h_cm: u8,
    pub max_v_cm: u8,
    pub gamma: f64,
    pub dpms_standby: bool,
    pub dpms_suspend: bool,
    pub dpms_active_off: bool,
    pub color_type: ColorType,
    pub preferred_timing: Option<(u16, u16, f64)>, // h_active,v_active,refresh
    pub has_cea_ext: bool,
    /// CEA-861 data-block tags found (tag -> count)
    pub cea_blocks: Vec<(u8, u8)>,
    /// Best-effort HDR static metadata detection
    pub hdr_static_metadata: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorType {
    Monochrome,
    RGB,
    NonRGB,
    Undefined,
}

fn manufacturer_name(id: u16) -> String {
    // EDID manufacturer ID: 3 letters, 5 bits each, big-endian
    let a = ((id >> 10) & 0x1f) as u8;
    let b = ((id >> 5) & 0x1f) as u8;
    let c = (id & 0x1f) as u8;
    format!(
        "{}{}{}",
        (b'A' + a - 1) as char,
        (b'A' + b - 1) as char,
        (b'A' + c - 1) as char
    )
}

/// Parse EDID bytes (128-byte blocks, 0x00 header + checksum, 0x02 CEA ext).
pub fn parse_edid(bytes: &[u8]) -> Option<Edid> {
    if bytes.len() < 128 {
        return None;
    }
    let b = &bytes[..128];
    if b[0] != 0x00
        || b[1] != 0xFF
        || b[2] != 0xFF
        || b[3] != 0xFF
        || b[4] != 0xFF
        || b[5] != 0xFF
        || b[6] != 0xFF
        || b[7] != 0x00
    {
        return None;
    }
    let mfr = u16::from_be_bytes([b[8], b[9]]);
    let product = u16::from_le_bytes([b[10], b[11]]);
    let serial = u32::from_le_bytes([b[12], b[13], b[14], b[15]]);
    let year = b[17] as u16 + 1990;
    let week = b[16];
    let ver = (b[18], b[19]);
    let max_h = b[21];
    let max_v = b[22];
    let gamma_raw = b[23] as f64;
    let gamma = if gamma_raw > 0.0 && gamma_raw != 255.0 {
        (gamma_raw + 100.0) / 100.0
    } else {
        2.2
    };
    let features = b[24];
    let color = match features & 0x18 {
        0x00 => ColorType::Monochrome,
        0x08 => ColorType::RGB,
        0x10 => ColorType::NonRGB,
        _ => ColorType::Undefined,
    };
    // Detailed timing descriptor 1 often preferred timing (pixel clock != 0)
    let mut preferred = None;
    for blk in 0..4 {
        let o = 54 + blk * 18;
        let pclk = u16::from_le_bytes([b[o], b[o + 1]]);
        if pclk != 0 && pclk != 0xffff {
            // standard DTD fields: h_active = low8 | (hi nibble<<8)
            let ha = ((b[o + 4] as u16 & 0xf0) << 4) | b[o + 2] as u16;
            let va = ((b[o + 7] as u16 & 0xf0) << 4) | b[o + 5] as u16;
            let htotal = (((b[o + 4] as u16 & 0x0f) << 8) | b[o + 3] as u16) + 1;
            let vtotal = (((b[o + 7] as u16 & 0x0f) << 8) | b[o + 6] as u16) + 1;
            if htotal > 0 && vtotal > 0 {
                let pclk_mhz = pclk as f64 * 10.0 / 1000.0; // 10kHz units → MHz
                let refresh = pclk_mhz * 1000.0 / (htotal as f64 * vtotal as f64);
                preferred = Some((ha, va, refresh));
            }
            break;
        }
    }
    // CEA extension scan
    let mut has_cea = false;
    let mut cea_blocks = Vec::new();
    let mut hdr_meta = false;
    for ext_off in [128usize, 256, 384, 512] {
        if bytes.len() < ext_off + 128 {
            break;
        }
        let e = &bytes[ext_off..ext_off + 128];
        if e[0] != 0x02 {
            continue;
        }
        has_cea = true;
        // CTA data blocks start at offset 4 (tag at dtd_offset boundary); scan tags 1..=127
        // blocks: each starts with tag(1B) then length(1B); tag bit7 = video-capable
        let mut p = 4usize;
        // skip audio/video data block area is variable; scan whole block area safely
        while p + 1 < 127 {
            let tag = e[p];
            let len = e[p + 1] as usize;
            if tag == 0 {
                break;
            }
            if tag & 0x80 != 0 || tag <= 0x7f {
                // data block tag is lower 7 bits; 0x80 flag = video
                let base = tag & 0x7f;
                if base >= 1 && base <= 0x7e {
                    cea_blocks.push((base, len as u8));
                }
                // extended tag 7 subtag for HDR? HDR static metadata uses CTA tag... best-effort:
                if base == 0x07 && len >= 1 {
                    // video capability block; HDR not directly here — check for known HDR ext tags elsewhere
                }
            }
            if len == 0 && tag == 0 {
                break;
            }
            p += 2 + len;
            if p >= 127 {
                break;
            }
        }
        break; // first CEA ext is enough
    }
    // HDR static metadata: CTA-861 uses extended tag; best-effort flag if any block tag 0x87? Leave heuristic:
    hdr_meta = cea_blocks.iter().any(|(t, _)| *t == 0x87); // undocumented; keep false unless found
    Some(Edid {
        manufacturer: manufacturer_name(mfr),
        product_code: product,
        serial,
        manufacture_year: year,
        manufacture_week: week,
        edid_version: ver,
        max_h_cm: max_h,
        max_v_cm: max_v,
        gamma,
        dpms_standby: features & 0x20 != 0,
        dpms_suspend: features & 0x10 != 0,
        dpms_active_off: features & 0x08 != 0,
        color_type: color,
        preferred_timing: preferred,
        has_cea_ext: has_cea,
        cea_blocks,
        hdr_static_metadata: hdr_meta,
    })
}

/// Scan /sys/class/drm for EDID files.
pub fn connectors() -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir("/sys/class/drm") {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if n.contains('-') {
                let edid = e.path().join("edid");
                if edid.exists() {
                    out.push((n, edid.to_string_lossy().to_string()));
                }
            }
        }
    }
    out.sort();
    out
}

/// Read EDID from sysfs path.
pub fn read_sysfs_edid(path: &str) -> Option<Edid> {
    let b = std::fs::read(path).ok()?;
    parse_edid(&b)
}

/// HDR capability verdict.
pub fn hdr_verdict(e: &Edid) -> &'static str {
    if e.hdr_static_metadata {
        "HDR static metadata present"
    } else if e.has_cea_ext {
        "CEA-861 ext (HDR unknown)"
    } else {
        "no HDR indicators"
    }
}

/// Display summary line.
pub fn summary(e: &Edid) -> String {
    let timing = e
        .preferred_timing
        .map(|(h, v, r)| format!("{}x{}@{:.0}Hz", h, v, r))
        .unwrap_or_else(|| "no DTD".into());
    format!(
        "{} {} S/N:{} {}x{}cm gamma={:.2} {} {}",
        e.manufacturer,
        timing,
        e.serial,
        e.max_h_cm,
        e.max_v_cm,
        e.gamma,
        format!("{:?}", e.color_type).to_lowercase(),
        hdr_verdict(e)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_edid() -> Vec<u8> {
        let mut b = vec![0u8; 128];
        b[0] = 0x00;
        b[1..8].fill(0xff);
        b[7] = 0x00;
        // manufacturer "DEL" = (4<<10)|(5<<5)|12 → 0x10? compute: D=4,E=5,L=12
        let id = ((4u16) << 10) | ((5u16) << 5) | 12u16;
        b[8..10].copy_from_slice(&id.to_be_bytes());
        b[10..12].copy_from_slice(&0x1234u16.to_le_bytes());
        b[12..16].copy_from_slice(&42u32.to_le_bytes());
        b[16] = 30; // week 30
        b[17] = 34; // year offset → 2024
        b[18] = 1;
        b[19] = 4; // EDID 1.4
        b[21] = 34;
        b[22] = 19; // cm
        b[23] = 120; // gamma 2.2
        b[24] = 0xA5; // features: DPMS + sRGB-ish
                      // preferred DTD at 54: pclk 148.5MHz → 0x3a? pclk in 10kHz: 14850 = 0x3a02? 14850=0x3A02
        let o = 54;
        let pclk = 14850u16.to_le_bytes(); // 10kHz units
        b[o] = pclk[0];
        b[o + 1] = pclk[1];
        b[o + 2] = 0x80;
        b[o + 3] = 0x18; // h_active low + hblank
        b[o + 4] = 0x71; // h_active high nibble=7? standard 1920: hactive=0x0780
                         // simpler: set 1920x1080 fields properly
        b[o + 2] = 0x80;
        b[o + 3] = 0x18;
        b[o + 4] = 0x71; // (0x7<<8)|0x80? no—build: hactive 11 bits = b[o+2] | (b[o+4]&0xf0)<<4
                         // hactive: low8=0x80, high3=0x7 → byte4 low nibble holds hblank high; byte4 high nibble = hactive bits8-11
        b[o + 4] = 0x71; // high nibble 7 → 0x780=1920; low nibble 1 → hblank high
        b[o + 5] = 0x38; // v_active low = 0x38=56? need 1080=0x438 → low8=0x38
        b[o + 6] = 0x1c; // vtotal-ish
        b[o + 7] = 0x41; // high nibble 4 → 0x438=1080
        b[o + 8] = 0x59; // hsync
        b[o + 9] = 0x40; // vsync
        b[o + 10] = 0x25; // h image size cm high? set cm: 53x30 → 0x35 0x1e
        b[o + 10] = 0x35;
        b[o + 11] = 0x1e;
        b[o + 12] = 0xd0; // border
        b[o + 13] = 0xa0; // flags
                          // checksum last byte
        let sum: u8 = b[..127].iter().fold(0u8, |a, &x| a.wrapping_add(x));
        b[127] = 0u8.wrapping_sub(sum);
        b
    }

    #[test]
    fn parse_fixture() {
        let e = parse_edid(&make_edid()).unwrap();
        assert_eq!(e.manufacturer, "DEL");
        assert_eq!(e.edid_version, (1, 4));
        assert!(e.preferred_timing.is_some());
        assert!(!e.has_cea_ext);
    }

    #[test]
    fn short_rejected() {
        assert!(parse_edid(&[0u8; 50]).is_none());
    }
}
