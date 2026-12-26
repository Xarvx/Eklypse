//! La tira de volumen: un clip en línea recta.

use egui::{Color32, Painter, Rect, Stroke, pos2};

/// Barras con el volumen a lo largo del clip. `lit` es el tramo que va a color.
pub fn paint(
    painter: &Painter,
    rect: Rect,
    wave: &[u8],
    lit: std::ops::Range<f32>,
    color: Color32,
    unlit: Color32,
) {
    let step = 3.0_f32.max(rect.width() / 420.0);
    let bars = (rect.width() / step).floor().max(1.0) as usize;
    for i in 0..bars {
        let t = (i as f32 + 0.5) / bars as f32;
        let x = rect.left() + (i as f32 + 0.5) * rect.width() / bars as f32;
        let loud = peak(wave, i, bars);
        let height = (rect.height() * (0.08 + 0.92 * loud)).max(1.0);
        let tone = if lit.contains(&t) { color } else { unlit };
        painter.line_segment(
            [pos2(x, rect.bottom() - height), pos2(x, rect.bottom())],
            Stroke::new((step * 0.55).max(1.0), tone),
        );
    }
}

/// Lo más fuerte del trozo que le toca a una barra, de 0 a 1.
fn peak(wave: &[u8], bar: usize, bars: usize) -> f32 {
    if wave.is_empty() {
        return 0.0;
    }
    let start = (bar * wave.len() / bars).min(wave.len() - 1);
    let end = ((bar + 1) * wave.len() / bars).clamp(start + 1, wave.len());
    f32::from(wave[start..end].iter().copied().max().unwrap_or(0)) / 255.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cada_barra_se_queda_con_su_pico() {
        let wave = [0, 255, 0, 0, 51, 0];
        assert_eq!(peak(&wave, 0, 3), 1.0);
        assert_eq!(peak(&wave, 1, 3), 0.0);
        assert_eq!(peak(&wave, 2, 3), 0.2);
        assert_eq!(peak(&wave, 11, 12), 0.0);
        assert_eq!(peak(&[], 0, 3), 0.0);
    }
}
