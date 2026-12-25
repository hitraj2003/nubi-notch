// Copyright © SixtyFPS GmbH <info@slint.dev>
// SPDX-License-Identifier: GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0

//! Path rendering support for the software renderer using zeno

use super::PhysicalRect;
use super::draw_functions::{PremultipliedRgbaColor, TargetPixel};
use alloc::vec;
use alloc::vec::Vec;
use zeno::{Cap, Fill, Join, Mask, Stroke, Style};

pub use zeno::Command;

/// Convert Slint's PathDataIterator to zeno's Command format
pub fn convert_path_data_to_zeno(
    path_data: i_slint_core::graphics::PathDataIterator,
    rotation: crate::RotationInfo,
    scale_factor: i_slint_core::lengths::ScaleFactor,
    offset: euclid::Vector2D<f32, i_slint_core::lengths::PhysicalPx>,
) -> Vec<Command> {
    use crate::Transform as _;
    use i_slint_core::lengths::LogicalPoint;
    use lyon_path::Event;
    let mut commands = Vec::new();

    let convert_point = |p| {
        let p = (LogicalPoint::from_untyped(p) * scale_factor + offset).transformed(rotation);
        zeno::Point::new(p.x, p.y)
    };

    for event in path_data.iter() {
        match event {
            Event::Begin { at } => {
                commands.push(Command::MoveTo(convert_point(at)));
            }
            Event::Line { to, .. } => {
                commands.push(Command::LineTo(convert_point(to)));
            }
            Event::Quadratic { ctrl, to, .. } => {
                commands.push(Command::QuadTo(convert_point(ctrl), convert_point(to)));
            }
            Event::Cubic { ctrl1, ctrl2, to, .. } => {
                commands.push(Command::CurveTo(
                    convert_point(ctrl1),
                    convert_point(ctrl2),
                    convert_point(to),
                ));
            }
            Event::End { close, .. } => {
                if close {
                    commands.push(Command::Close);
                }
            }
        }
    }

    commands
}

/// Nubi patch: what a path is painted with. Upstream paints a gradient as its first color.
#[derive(Clone)]
pub enum Paint {
    Color(PremultipliedRgbaColor),
    Linear(LinearPaint),
}

/// A linear gradient over the path's own rectangle, with the angle of `@linear-gradient`.
#[derive(Clone)]
pub struct LinearPaint {
    /// Position from 0 to 1, and premultiplied red, green, blue and alpha from 0 to 255.
    stops: Vec<(f32, [f32; 4])>,
    /// How far one pixel to the right and one pixel down move along the gradient, and where it starts.
    step: (f32, f32),
    start: f32,
}

impl LinearPaint {
    pub fn new(
        gradient: &i_slint_core::graphics::LinearGradientBrush,
        geometry: &PhysicalRect,
        alpha: impl Fn(i_slint_core::Color) -> i_slint_core::Color,
    ) -> Self {
        let (width, height) = (geometry.size.width.max(1) as f32, geometry.size.height.max(1) as f32);
        let (sin, cos) = gradient.angle().to_radians().sin_cos();
        let length = (width * sin).abs() + (height * cos).abs();
        let step = (sin / length, -cos / length);
        let stops = gradient
            .stops()
            .map(|stop| {
                let color = alpha(stop.color);
                let part = color.alpha() as f32 / 255.;
                let channel = |value: u8| value as f32 * part;
                (
                    stop.position,
                    [
                        channel(color.red()),
                        channel(color.green()),
                        channel(color.blue()),
                        color.alpha() as f32,
                    ],
                )
            })
            .collect();
        Self { stops, step, start: 0.5 - (width * step.0 + height * step.1) / 2. }
    }

    fn at(&self, x: usize, y: usize) -> PremultipliedRgbaColor {
        // Dark gradients have few steps, which show as bands. A fixed 4x4 pattern hides them, and
        // it depends on the place only, so painting a part again gives the same pixels.
        const DITHER: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
        let place = self.start + (x as f32 + 0.5) * self.step.0 + (y as f32 + 0.5) * self.step.1;
        let color = match self.stops.iter().position(|stop| stop.0 >= place) {
            None => self.stops.last().map_or([0.; 4], |stop| stop.1),
            Some(0) => self.stops[0].1,
            Some(next) => {
                let (from, to) = (&self.stops[next - 1], &self.stops[next]);
                let part = (place - from.0) / (to.0 - from.0).max(f32::EPSILON);
                core::array::from_fn(|i| from.1[i] + (to.1[i] - from.1[i]) * part)
            }
        };
        let dither = (DITHER[y % 4][x % 4] as f32 + 0.5) / 16.;
        let alpha = (color[3] + dither).min(255.) as u8;
        // Premultiplied: no channel may be larger than alpha.
        let channel = |value: f32| ((value + dither) as u8).min(alpha);
        PremultipliedRgbaColor {
            red: channel(color[0]),
            green: channel(color[1]),
            blue: channel(color[2]),
            alpha,
        }
    }
}

/// Common rendering logic for both filled and stroked paths
fn render_path_with_style<T: TargetPixel>(
    commands: &[Command],
    path_geometry: &PhysicalRect,
    clip_geometry: &PhysicalRect,
    paint: Paint,
    style: zeno::Style,
    buffer: &mut impl crate::target_pixel_buffer::TargetPixelBuffer<TargetPixel = T>,
) {
    // The mask needs to be rendered at the full path size
    let path_width = path_geometry.size.width as usize;
    let path_height = path_geometry.size.height as usize;

    if path_width == 0 || path_height == 0 {
        return;
    }

    // Create a buffer for the mask output
    let mut mask_buffer = vec![0u8; path_width * path_height];

    // Render the full path into the mask
    Mask::new(commands)
        .size(path_width as u32, path_height as u32)
        .style(style)
        .render_into(&mut mask_buffer, None);

    // Calculate the intersection region - only apply within clipped area
    // clip_geometry is relative to screen, path_geometry is also relative to screen
    let clip_x_start = clip_geometry.origin.x.max(0) as usize;
    let clip_y_start = clip_geometry.origin.y.max(0) as usize;
    let clip_x_end = (clip_geometry.max_x().max(0) as usize).min(buffer.line_slice(0).len());
    let clip_y_end = (clip_geometry.max_y().max(0) as usize).min(buffer.num_lines());

    let path_x_start = path_geometry.origin.x as isize;
    let path_y_start = path_geometry.origin.y as isize;

    // Apply the mask only within the clipped region
    for screen_y in clip_y_start..clip_y_end {
        let line = buffer.line_slice(screen_y);

        // Calculate the y coordinate in the mask buffer
        let mask_y = screen_y as isize - path_y_start;
        if mask_y < 0 || mask_y >= path_height as isize {
            continue;
        }

        // Iterate the writable portion of the line directly to avoid indexing by loop variable
        let line_slice = &mut line[clip_x_start..clip_x_end];
        for (i, pixel) in line_slice.iter_mut().enumerate() {
            let screen_x = clip_x_start + i;

            // Calculate the x coordinate in the mask buffer
            let mask_x = screen_x as isize - path_x_start;
            if mask_x < 0 || mask_x >= path_width as isize {
                continue;
            }

            let mask_idx = (mask_y as usize) * path_width + (mask_x as usize);
            let coverage = mask_buffer[mask_idx];

            if coverage > 0 {
                let color = match &paint {
                    Paint::Color(color) => *color,
                    Paint::Linear(gradient) => gradient.at(mask_x as usize, mask_y as usize),
                };
                // Scale all color components by coverage to maintain premultiplication
                let coverage_factor = coverage as u16;
                let alpha_color = PremultipliedRgbaColor {
                    red: ((color.red as u16 * coverage_factor) / 255) as u8,
                    green: ((color.green as u16 * coverage_factor) / 255) as u8,
                    blue: ((color.blue as u16 * coverage_factor) / 255) as u8,
                    alpha: ((color.alpha as u16 * coverage_factor) / 255) as u8,
                };
                T::blend(pixel, alpha_color);
            }
        }
    }
}

/// Render a filled path
///
/// * `commands` - The path commands to render
/// * `path_geometry` - The full bounding box of the path in screen coordinates
/// * `clip_geometry` - The clipped region where the path should be rendered (intersection of path and clip)
/// * `paint` - The color or gradient to render the path
/// * `buffer` - The target pixel buffer
pub fn render_filled_path<T: TargetPixel>(
    commands: &[Command],
    path_geometry: &PhysicalRect,
    clip_geometry: &PhysicalRect,
    paint: Paint,
    buffer: &mut impl crate::target_pixel_buffer::TargetPixelBuffer<TargetPixel = T>,
) {
    render_path_with_style(
        commands,
        path_geometry,
        clip_geometry,
        paint,
        zeno::Style::Fill(Fill::NonZero),
        buffer,
    );
}

/// Render a stroked path
///
/// * `commands` - The path commands to render
/// * `path_geometry` - The full bounding box of the path in screen coordinates
/// * `clip_geometry` - The clipped region where the path should be rendered (intersection of path and clip)
/// * `paint` - The color or gradient to render the path
/// * `stroke_width` - The width of the stroke
/// * `buffer` - The target pixel buffer
pub fn render_stroked_path<T: TargetPixel>(
    commands: &[Command],
    path_geometry: &PhysicalRect,
    clip_geometry: &PhysicalRect,
    paint: Paint,
    stroke_width: f32,
    stroke_line_cap: i_slint_core::items::LineCap,
    stroke_line_join: i_slint_core::items::LineJoin,
    stroke_miter_limit: f32,
    buffer: &mut impl crate::target_pixel_buffer::TargetPixelBuffer<TargetPixel = T>,
) {
    let mut stroke = Stroke::new(stroke_width);
    stroke
        .cap(match stroke_line_cap {
            i_slint_core::items::LineCap::Round => Cap::Round,
            i_slint_core::items::LineCap::Square => Cap::Square,
            i_slint_core::items::LineCap::Butt | _ => Cap::Butt,
        })
        .join(match stroke_line_join {
            i_slint_core::items::LineJoin::Round => Join::Round,
            i_slint_core::items::LineJoin::Bevel => Join::Bevel,
            i_slint_core::items::LineJoin::Miter | _ => Join::Miter,
        })
        .miter_limit(stroke_miter_limit);
    let style = Style::Stroke(stroke);
    render_path_with_style(commands, path_geometry, clip_geometry, paint, style, buffer);
}
