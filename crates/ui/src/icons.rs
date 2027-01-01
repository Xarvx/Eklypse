//! Iconos dibujados con trazos: nítidos a cualquier tamaño y sin archivos.

use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Star,
    StarFull,
    Folder,
    Trash,
    Copy,
    Play,
    Pause,
    Back,
    Next,
    Up,
    DownArrow,
    Down,
    Check,
    Camera,
    Search,
    Edit,
    /// Fuera de Eklypse: en el Explorador.
    Outside,
    Full,
    FullExit,
    Plus,
    Speaker,
    SpeakerOff,
    /// Los mandos de una mesa de mezclas.
    Mixer,
    Minimize,
    Maximize,
    Restore,
    Close,
}

/// Dibuja el icono centrado en `rect`, sobre una retícula de 16 unidades.
pub fn paint(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let side = rect.width().min(rect.height());
    let unit = side / 16.0;
    let origin = rect.center() - vec2(8.0, 8.0) * unit;
    let at = |x: f32, y: f32| pos2(origin.x + x * unit, origin.y + y * unit);
    let stroke = Stroke::new((1.35 * unit).max(1.0), color);
    let line = |points: &[(f32, f32)]| {
        painter.add(Shape::line(points.iter().map(|p| at(p.0, p.1)).collect(), stroke));
    };
    let closed = |points: &[(f32, f32)]| {
        painter.add(Shape::closed_line(points.iter().map(|p| at(p.0, p.1)).collect(), stroke));
    };
    match icon {
        Icon::Star => {
            painter.add(Shape::closed_line(star(at(8.0, 8.4), 6.4 * unit), stroke));
        }
        Icon::StarFull => {
            // Cóncava: se rellena por triángulos desde el centro.
            let center = at(8.0, 8.4);
            let points = star(center, 6.4 * unit);
            for i in 0..points.len() {
                let next = points[(i + 1) % points.len()];
                painter.add(Shape::convex_polygon(
                    vec![center, points[i], next],
                    color,
                    Stroke::NONE,
                ));
            }
            painter.add(Shape::closed_line(points, stroke));
        }
        Icon::Folder => {
            closed(&[(2.0, 4.0), (6.4, 4.0), (8.0, 5.8), (14.0, 5.8), (14.0, 12.8), (2.0, 12.8)])
        }
        Icon::Trash => {
            line(&[(2.8, 4.4), (13.2, 4.4)]);
            line(&[(6.2, 4.4), (6.2, 2.6), (9.8, 2.6), (9.8, 4.4)]);
            line(&[(4.2, 4.4), (4.9, 13.4), (11.1, 13.4), (11.8, 4.4)]);
        }
        Icon::Copy => {
            closed(&[(5.6, 5.6), (13.2, 5.6), (13.2, 13.2), (5.6, 13.2)]);
            line(&[(3.6, 10.4), (2.8, 10.4), (2.8, 2.8), (10.4, 2.8), (10.4, 3.6)]);
        }
        Icon::Play => {
            let points = vec![at(5.0, 3.0), at(13.4, 8.0), at(5.0, 13.0)];
            painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
        }
        Icon::Pause => {
            for x in [4.6, 9.2] {
                painter.rect_filled(Rect::from_min_max(at(x, 3.2), at(x + 2.2, 12.8)), 0.5, color);
            }
        }
        Icon::Back => line(&[(9.8, 3.4), (5.2, 8.0), (9.8, 12.6)]),
        Icon::Next => line(&[(6.2, 3.4), (10.8, 8.0), (6.2, 12.6)]),
        Icon::Up => {
            line(&[(8.0, 13.2), (8.0, 3.2)]);
            line(&[(3.8, 7.2), (8.0, 3.0), (12.2, 7.2)]);
        }
        Icon::Down => line(&[(4.2, 6.4), (8.0, 10.2), (11.8, 6.4)]),
        Icon::DownArrow => {
            line(&[(8.0, 2.8), (8.0, 12.8)]);
            line(&[(3.8, 8.8), (8.0, 13.0), (12.2, 8.8)]);
        }
        Icon::Camera => {
            closed(&[
                (2.0, 5.0),
                (5.0, 5.0),
                (6.2, 3.2),
                (9.8, 3.2),
                (11.0, 5.0),
                (14.0, 5.0),
                (14.0, 12.8),
                (2.0, 12.8),
            ]);
            painter.circle_stroke(at(8.0, 8.8), 2.3 * unit, stroke);
        }
        Icon::Search => {
            painter.circle_stroke(at(6.9, 6.9), 4.1 * unit, stroke);
            line(&[(9.9, 9.9), (13.4, 13.4)]);
        }
        Icon::Edit => {
            closed(&[(3.0, 13.0), (3.6, 10.0), (10.6, 3.0), (13.0, 5.4), (6.0, 12.4)]);
            line(&[(8.8, 4.8), (11.2, 7.2)]);
        }
        Icon::Outside => {
            line(&[(7.0, 3.4), (3.2, 3.4), (3.2, 12.8), (12.6, 12.8), (12.6, 9.0)]);
            line(&[(7.4, 8.6), (13.0, 3.0)]);
            line(&[(9.4, 3.0), (13.0, 3.0), (13.0, 6.6)]);
        }
        Icon::Full => {
            line(&[(3.0, 6.4), (3.0, 3.0), (6.4, 3.0)]);
            line(&[(9.6, 3.0), (13.0, 3.0), (13.0, 6.4)]);
            line(&[(13.0, 9.6), (13.0, 13.0), (9.6, 13.0)]);
            line(&[(6.4, 13.0), (3.0, 13.0), (3.0, 9.6)]);
        }
        Icon::FullExit => {
            line(&[(3.0, 6.2), (6.2, 6.2), (6.2, 3.0)]);
            line(&[(9.8, 3.0), (9.8, 6.2), (13.0, 6.2)]);
            line(&[(13.0, 9.8), (9.8, 9.8), (9.8, 13.0)]);
            line(&[(6.2, 13.0), (6.2, 9.8), (3.0, 9.8)]);
        }
        Icon::Check => line(&[(3.2, 8.4), (6.6, 11.8), (12.8, 4.6)]),
        Icon::Plus => {
            line(&[(8.0, 3.2), (8.0, 12.8)]);
            line(&[(3.2, 8.0), (12.8, 8.0)]);
        }
        Icon::Speaker | Icon::SpeakerOff => {
            closed(&[(2.4, 6.0), (4.8, 6.0), (8.0, 3.2), (8.0, 12.8), (4.8, 10.0), (2.4, 10.0)]);
            if icon == Icon::Speaker {
                line(&[(10.4, 5.8), (11.4, 8.0), (10.4, 10.2)]);
                line(&[(12.4, 4.0), (14.0, 8.0), (12.4, 12.0)]);
            } else {
                line(&[(10.6, 6.0), (14.4, 10.0)]);
                line(&[(14.4, 6.0), (10.6, 10.0)]);
            }
        }
        Icon::Mixer => {
            for (x, y) in [(3.6, 10.2), (8.0, 5.4), (12.4, 8.6)] {
                line(&[(x, 2.8), (x, y - 1.6)]);
                line(&[(x, y + 1.6), (x, 13.2)]);
                painter.circle_stroke(at(x, y), 1.6 * unit, stroke);
            }
        }
        Icon::Minimize => line(&[(3.4, 8.5), (12.6, 8.5)]),
        Icon::Maximize => closed(&[(3.8, 3.8), (12.2, 3.8), (12.2, 12.2), (3.8, 12.2)]),
        Icon::Restore => {
            closed(&[(3.4, 5.6), (10.4, 5.6), (10.4, 12.6), (3.4, 12.6)]);
            line(&[(5.8, 5.4), (5.8, 3.4), (12.6, 3.4), (12.6, 10.2), (10.6, 10.2)]);
        }
        Icon::Close => {
            line(&[(3.8, 3.8), (12.2, 12.2)]);
            line(&[(12.2, 3.8), (3.8, 12.2)]);
        }
    }
}

fn star(center: Pos2, radius: f32) -> Vec<Pos2> {
    (0..10)
        .map(|i| {
            let angle = std::f32::consts::PI * (i as f32 / 5.0) - std::f32::consts::FRAC_PI_2;
            let r = if i % 2 == 0 { radius } else { radius * 0.44 };
            center + vec2(angle.cos(), angle.sin()) * r
        })
        .collect()
}
