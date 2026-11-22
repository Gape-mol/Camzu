//! Generación del QR de emparejamiento (URI `camzu://pair`, §13.5 del protocolo).

use anyhow::{Context, Result};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use qrcode::QrCode;
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

/// Construye la URI que codifica el QR. El token son 32 bytes en base64url sin padding.
pub fn pairing_uri(host: &str, port: u16, token: &[u8; 32]) -> String {
    format!(
        "camzu://pair?v=1&host={host}&port={port}&token={}",
        URL_SAFE_NO_PAD.encode(token)
    )
}

/// Renderiza la URI a una imagen RGBA con 4 módulos de margen.
pub fn render_qr(uri: &str) -> Result<Image> {
    let code = QrCode::new(uri).context("la URI no cabe en un QR")?;
    const SCALE: usize = 5;
    const QUIET: usize = 4;
    let modules = code.to_colors();
    let count = code.width();
    let size = (count + QUIET * 2) * SCALE;
    let mut pixels = Vec::with_capacity(size * size * 4);

    for y in 0..size {
        for x in 0..size {
            let mx = x / SCALE;
            let my = y / SCALE;
            let dark = mx >= QUIET
                && my >= QUIET
                && mx < QUIET + count
                && my < QUIET + count
                && modules[(my - QUIET) * count + (mx - QUIET)] == qrcode::types::Color::Dark;
            let (r, g, b) = if dark {
                (0x1f, 0x2b, 0x3d)
            } else {
                (0xFF, 0xFF, 0xFF)
            };
            pixels.extend_from_slice(&[r, g, b, 0xFF]);
        }
    }

    let buffer =
        SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&pixels, size as u32, size as u32);
    Ok(Image::from_rgba8(buffer))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_uses_base64url_without_padding() {
        let token = [0xABu8; 32];
        let uri = pairing_uri("192.168.1.82", 52183, &token);
        assert_eq!(
            uri,
            format!(
                "camzu://pair?v=1&host=192.168.1.82&port=52183&token={}",
                URL_SAFE_NO_PAD.encode(token)
            )
        );
        let token_part = uri.rsplit("token=").next().unwrap_or_default();
        assert!(!token_part.contains('='));
        assert!(!token_part.contains('+'));
        assert!(!token_part.contains('/'));
    }

    #[test]
    fn renders_qr_image() {
        let uri = pairing_uri("127.0.0.1", 52183, &[7u8; 32]);
        let image = render_qr(&uri).expect("el QR debe generarse");
        assert!(image.size().width > 0);
        assert!(image.size().height > 0);
    }
}
