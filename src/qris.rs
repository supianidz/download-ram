use qrcode::render::unicode::Dense1x2;
use qrcode::{EcLevel, QrCode};

/// Format an EMVCo TLV (Tag-Length-Value) field.
fn tlv(tag: &str, value: &str) -> String {
    format!("{tag}{:02}{value}", value.len())
}

/// Compute CRC-16/CCITT-FALSE (poly 0x1021, init 0xFFFF, no reflect, no xorout).
pub fn crc16_ccitt_false(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &byte in data {
        crc ^= (byte as u16) << 8;
        for _ in 0..8 {
            if (crc & 0x8000) != 0 {
                crc = (crc << 1) ^ 0x1021;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

/// Generate a format-valid EMVCo Merchant Presented Mode (MPM) dynamic QRIS payload.
pub fn generate_qris_payload(amount_idr: u64) -> String {
    // Tag 26: Merchant Account Information (QRIS)
    let merchant_account_info = [
        tlv("00", "ID.CO.QRIS.WWW"),
        tlv("01", "9360099900000000001"),
        tlv("02", "ID2026000000001"),
        tlv("03", "UME"),
    ]
    .concat();

    let amount_str = amount_idr.to_string();

    let mut payload = String::new();
    // 00: Payload Format Indicator ("01")
    payload.push_str(&tlv("00", "01"));
    // 01: Point of Initiation Method ("12" = Dynamic QR)
    payload.push_str(&tlv("01", "12"));
    // 26: Merchant Account Information
    payload.push_str(&tlv("26", &merchant_account_info));
    // 52: Merchant Category Code (5732 = Computer & Software Stores)
    payload.push_str(&tlv("52", "5732"));
    // 53: Transaction Currency (360 = IDR)
    payload.push_str(&tlv("53", "360"));
    // 54: Transaction Amount
    payload.push_str(&tlv("54", &amount_str));
    // 58: Country Code
    payload.push_str(&tlv("58", "ID"));
    // 59: Merchant Name
    payload.push_str(&tlv("59", "DOWNLOAD RAM STORE"));
    // 60: Merchant City
    payload.push_str(&tlv("60", "INDONESIA"));
    // 61: Postal Code
    payload.push_str(&tlv("61", "10110"));
    // 63: CRC tag + length "04" (included in CRC computation)
    payload.push_str("6304");

    let crc = crc16_ccitt_false(payload.as_bytes());
    payload.push_str(&format!("{crc:04X}"));
    payload
}

/// Render a QRIS payload into Unicode `Dense1x2` lines with quiet zone enabled.
/// Uses `Dark` for QR modules and `Light` for background so it renders sharply with
/// black foreground on white background (optimal for phone camera / e-wallet scanners).
pub fn render_qr_lines(payload: &str) -> Result<Vec<String>, qrcode::types::QrError> {
    let code = QrCode::with_error_correction_level(payload.as_bytes(), EcLevel::L)?;
    let rendered = code
        .render::<Dense1x2>()
        .dark_color(Dense1x2::Dark)
        .light_color(Dense1x2::Light)
        .quiet_zone(true)
        .build();
    Ok(rendered.lines().map(ToOwned::to_owned).collect())
}

/// Render a QRIS payload into an RGBA image buffer `(width, height, rgba_bytes)` with a 4-module
/// white quiet zone and `scale` pixels per module — ideal for crisp GUI texture rendering.
pub fn render_qr_rgba(
    payload: &str,
    scale: usize,
) -> Result<(usize, usize, Vec<u8>), qrcode::types::QrError> {
    use qrcode::Color;

    let code = QrCode::with_error_correction_level(payload.as_bytes(), EcLevel::L)?;
    let quiet = 4usize;
    let modules = code.width();
    let total_modules = modules + quiet * 2;
    let img_size = total_modules * scale;
    let mut rgba = vec![255u8; img_size * img_size * 4]; // Pure white background

    for my in 0..modules {
        for mx in 0..modules {
            if code[(mx, my)] == Color::Dark {
                let px_start = (mx + quiet) * scale;
                let py_start = (my + quiet) * scale;
                for dy in 0..scale {
                    for dx in 0..scale {
                        let idx = ((py_start + dy) * img_size + (px_start + dx)) * 4;
                        rgba[idx] = 0;
                        rgba[idx + 1] = 0;
                        rgba[idx + 2] = 0;
                        rgba[idx + 3] = 255;
                    }
                }
            }
        }
    }

    Ok((img_size, img_size, rgba))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_crc16_ccitt_false_standard_vector() {
        assert_eq!(crc16_ccitt_false(b"123456789"), 0x29B1);
    }

    #[test]
    fn test_qris_payload_structure_and_crc() {
        let payload = generate_qris_payload(450_000);
        assert!(payload.starts_with("000201010212"));
        assert!(payload.contains("ID.CO.QRIS.WWW"));
        assert!(payload.contains("52045732"));
        assert!(payload.contains("5303360"));
        assert!(payload.contains("5406450000"));
        assert!(payload.contains("5802ID"));
        assert!(payload.contains("5918DOWNLOAD RAM STORE"));
        assert!(payload.contains("6009INDONESIA"));

        // Verify trailing CRC-16/CCITT-FALSE
        let (body, crc_hex) = payload.split_at(payload.len() - 4);
        assert!(body.ends_with("6304"));
        let expected_crc = format!("{:04X}", crc16_ccitt_false(body.as_bytes()));
        assert_eq!(crc_hex, expected_crc);
    }

    #[test]
    fn test_render_qr_lines() {
        let payload = generate_qris_payload(120_000);
        let lines = render_qr_lines(&payload).expect("QR should render");
        assert!(!lines.is_empty());
        // All lines should have equal char width
        let width = lines[0].chars().count();
        assert!(width > 20);
        assert!(lines.iter().all(|l| l.chars().count() == width));
    }
}
