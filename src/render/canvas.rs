use super::SIZE;

// Each pixel stores one index into the PNG palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum Color {
    Background,
    Track,
    Muted,
    Label,
    Countdown,
    Heading,
    Bright,
    Blue,
    Green,
    Amber,
    Red,
}

const PALETTE: [[u8; 3]; 11] = {
    use Color::*;
    let mut colors = [[0; 3]; 11];
    colors[Background as usize] = [12, 15, 19];
    colors[Track as usize] = [37, 44, 51];
    colors[Muted as usize] = [129, 142, 154];
    colors[Label as usize] = [154, 167, 178];
    colors[Countdown as usize] = [193, 203, 211];
    colors[Heading as usize] = [226, 232, 237];
    colors[Bright as usize] = [238, 242, 245];
    colors[Blue as usize] = [65, 174, 255];
    colors[Green as usize] = [58, 190, 126];
    colors[Amber as usize] = [238, 164, 58];
    colors[Red as usize] = [232, 72, 72];
    colors
};

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Canvas {
    pixels: Vec<u8>,
}

impl Canvas {
    pub(super) fn new() -> Self {
        Self {
            pixels: vec![Color::Background as u8; (SIZE * SIZE) as usize],
        }
    }

    pub(super) fn rect(&mut self, x: i32, y: i32, width: i32, height: i32, color: Color) {
        let left = x.clamp(0, SIZE) as usize;
        let right = (x + width).clamp(0, SIZE) as usize;
        for row in y.max(0)..(y + height).min(SIZE) {
            let start = (row * SIZE) as usize;
            self.pixels[start + left..start + right].fill(color as u8);
        }
    }

    // Bitmap rows start at the least significant bit, like font8x8.
    pub(super) fn bitmap(&mut self, rows: &[u16], x: i32, y: i32, scale: i32, color: Color) {
        for (row, &bits) in rows.iter().enumerate() {
            let mut bits = bits;
            while bits != 0 {
                let column = bits.trailing_zeros() as i32;
                self.rect(
                    x + column * scale,
                    y + row as i32 * scale,
                    scale,
                    scale,
                    color,
                );
                bits &= bits - 1;
            }
        }
    }

    pub(super) fn encode_png(&self) -> Result<Vec<u8>, png::EncodingError> {
        let mut bytes = Vec::with_capacity(2048);
        let mut encoder = png::Encoder::new(&mut bytes, SIZE as u32, SIZE as u32);
        encoder.set_color(png::ColorType::Indexed);
        encoder.set_palette(PALETTE.as_flattened());
        encoder.set_compression(png::Compression::Fastest);
        encoder.write_header()?.write_image_data(&self.pixels)?;
        Ok(bytes)
    }

    #[cfg(test)]
    pub(super) fn has_color(&self, x: i32, y: i32, color: Color) -> bool {
        self.pixels[(y * SIZE + x) as usize] == color as u8
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clips_scaled_bitmap_cells_at_every_edge() {
        let mut canvas = Canvas::new();
        for (x, y) in [
            (-1, -1),
            (-1, SIZE - 1),
            (SIZE - 1, -1),
            (SIZE - 1, SIZE - 1),
        ] {
            canvas.bitmap(&[1], x, y, 2, Color::Blue);
        }
        for y in 0..SIZE {
            for x in 0..SIZE {
                let corner = (x == 0 || x == SIZE - 1) && (y == 0 || y == SIZE - 1);
                assert_eq!(canvas.has_color(x, y, Color::Blue), corner);
            }
        }
    }
}
