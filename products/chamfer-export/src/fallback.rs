use crate::Letter;
use anyhow::{Context as _, Result};
use cairo::{Context, FontSlant, FontWeight, PdfSurface};
const PT: f64 = 72.0 / 25.4;
#[derive(Clone, Copy)]
enum Align {
    Left,
    Right,
    Center,
}
struct Line {
    txt: String,
    x: f64,
    y: f64,
    width: f64,
    size: f64,
    bold: bool,
    ink: f64,
    align: Align,
}
struct Page {
    lines: Vec<Line>,
}
struct Document {
    measure: Context,
    pages: Vec<Page>,
    y: f64,
}
impl Document {
    fn new(ctx: Context) -> Self {
        Self {
            measure: ctx,
            pages: vec![Page { lines: vec![] }],
            y: 20.0,
        }
    }
    fn font(ctx: &Context, size: f64, bold: bool) {
        ctx.select_font_face(
            "DejaVu Sans",
            FontSlant::Normal,
            if bold {
                FontWeight::Bold
            } else {
                FontWeight::Normal
            },
        );
        ctx.set_font_size(size);
    }
    fn width(&self, text: &str, size: f64, bold: bool) -> Result<f64> {
        Self::font(&self.measure, size, bold);
        Ok(self.measure.text_extents(text)?.x_advance() / PT)
    }
    fn text(&mut self, text: &str, rect: [f64; 4], size: f64, bold: bool, ink: f64, align: Align) {
        let [x, y, width, height] = rect;
        self.pages.last_mut().unwrap().lines.push(Line {
            txt: text.into(),
            x,
            y: y + height / 2. + 0.3 * size / PT,
            width,
            size,
            bold,
            ink,
            align,
        });
    }
    fn next(&mut self) {
        self.pages.push(Page { lines: vec![] });
        self.y = 20.;
    }
    fn wrap(&self, text: &str, width: f64, size: f64, bold: bool) -> Result<Vec<String>> {
        let mut result = vec![];
        for para in text.replace('\r', "").split('\n') {
            let mut line = String::new();
            for word in para.split(' ') {
                let candidate = if line.is_empty() {
                    word.into()
                } else {
                    format!("{line} {word}")
                };
                if !line.is_empty() && self.width(&candidate, size, bold)? > width {
                    result.push(std::mem::take(&mut line));
                }
                if !line.is_empty() {
                    line.push(' ')
                }
                if self.width(word, size, bold)? <= width {
                    line.push_str(word)
                } else {
                    for c in word.chars() {
                        let mut next = line.clone();
                        next.push(c);
                        if !line.is_empty() && self.width(&next, size, bold)? > width {
                            result.push(std::mem::take(&mut line));
                        }
                        line.push(c)
                    }
                }
            }
            result.push(line);
        }
        Ok(result)
    }
    fn flow(&mut self, text: &str, size: f64, height: f64, bold: bool) -> Result<()> {
        for line in self.wrap(text, 163., size, bold)? {
            if self.y + height > 263. {
                self.next()
            }
            self.text(
                &line,
                [26., self.y, 163., height],
                size,
                bold,
                0.,
                Align::Left,
            );
            self.y += height
        }
        Ok(())
    }
}
pub fn render(letter: &Letter) -> Result<Vec<u8>> {
    let surface = PdfSurface::for_stream(210. * PT, 297. * PT, Vec::<u8>::new())?;
    let ctx = Context::new(&surface)?;
    let mut doc = Document::new(ctx.clone());
    let sender = letter
        .sender
        .iter()
        .map(|v| v.trim())
        .filter(|v| !v.is_empty())
        .collect::<Vec<_>>()
        .join(" ● ")
        .chars()
        .take(118)
        .collect::<String>();
    doc.text(
        &sender,
        [26., 44., 103., 3.5],
        7.5,
        false,
        110.,
        Align::Left,
    );
    if let Some(f) = letter.fax_vorab.as_deref().filter(|s| !s.is_empty()) {
        doc.text(
            &format!("Per Fax vorab: {f}"),
            [119., 44., 70., 3.5],
            8.5,
            true,
            0.,
            Align::Right,
        )
    }
    for (i, v) in letter.recipient.iter().enumerate() {
        doc.text(
            v,
            [26., 52. + i as f64 * 4.6, 83., 4.6],
            10.5,
            false,
            0.,
            Align::Left,
        )
    }
    for (i, v) in letter.sender.iter().enumerate() {
        doc.text(
            v,
            [126., 52. + i as f64 * 4.2, 63., 4.2],
            9.,
            i == 0,
            0.,
            Align::Left,
        )
    }
    let date = if let Some(city) = letter.ort.as_deref().filter(|c| !c.is_empty()) {
        format!("{city}, den {}", letter.date)
    } else {
        letter.date.clone()
    };
    doc.text(&date, [26., 92., 78., 4.4], 9.5, false, 0., Align::Left);
    for (i, v) in letter.info_lines.iter().enumerate() {
        doc.text(
            v,
            [111., 92. + i as f64 * 4., 78., 4.],
            8.5,
            false,
            70.,
            Align::Right,
        )
    }
    doc.y = 102.;
    doc.flow(&letter.subject, 10.5, 4.8, true)?;
    doc.y += 6.;
    doc.flow(&letter.body, 10.5, 4.8, false)?;
    for v in letter
        .signature_name
        .as_deref()
        .unwrap_or("")
        .lines()
        .filter(|s| !s.trim().is_empty())
    {
        if doc.y > 240. {
            doc.next()
        }
        doc.y += 14.;
        doc.text(
            &"…".repeat((v.chars().count() + 6).clamp(14, 34)),
            [26., doc.y, 163., 4.8],
            10.5,
            false,
            0.,
            Align::Right,
        );
        doc.y += 4.8;
        doc.text(
            &format!("{v}  "),
            [26., doc.y, 163., 4.8],
            10.5,
            false,
            0.,
            Align::Right,
        );
        doc.y += 4.8;
    }
    if let Some(appendix) = letter.attachments.as_deref().filter(|s| !s.is_empty()) {
        doc.y += 12.;
        doc.flow(appendix, 9.5, 4.4, false)?
    }
    let notes = include_str!("disclosures.txt").lines().collect::<Vec<_>>();
    let total = doc.pages.len();
    for (i, page) in doc.pages.iter_mut().enumerate() {
        let number = format!("- Seite {} von {total} -", i + 1);
        if i == 0 {
            let mut footer = Document::new(ctx.clone());
            for (j, line) in footer
                .wrap(notes[0], 163., 6.3, false)?
                .into_iter()
                .enumerate()
            {
                footer.text(
                    &line,
                    [26., 267. + 2.7 * j as f64, 163., 2.7],
                    6.3,
                    false,
                    120.,
                    Align::Left,
                )
            }
            footer.text(
                notes[1],
                [26., 290., 163., 3.],
                6.5,
                false,
                120.,
                Align::Left,
            );
            footer.text(
                &format!("Seite 1 von {total}"),
                [26., 290., 163., 3.],
                6.5,
                false,
                120.,
                Align::Right,
            );
            page.lines.append(&mut footer.pages[0].lines);
            ctx.set_source_rgb(170. / 255., 170. / 255., 170. / 255.);
            ctx.set_line_width(0.2 * PT);
            for (y, end) in [(105., 6.), (210., 6.), (148.5, 8.)] {
                ctx.move_to(3. * PT, y * PT);
                ctx.line_to(end * PT, y * PT);
                ctx.stroke()?
            }
            ctx.set_source_rgb(140. / 255., 140. / 255., 140. / 255.);
            ctx.move_to(25. * PT, 48.2 * PT);
            ctx.line_to(190. * PT, 48.2 * PT);
            ctx.stroke()?;
        } else {
            let mut footer = Document::new(ctx.clone());
            footer.text(
                &number,
                [26., 287., 163., 3.],
                6.5,
                false,
                120.,
                Align::Center,
            );
            page.lines.append(&mut footer.pages[0].lines);
        }
        for line in &page.lines {
            Document::font(&ctx, line.size, line.bold);
            let gray = line.ink / 255.;
            ctx.set_source_rgb(gray, gray, gray);
            let width = ctx.text_extents(&line.txt)?.x_advance() / PT;
            let x = line.x
                + match line.align {
                    Align::Left => 0.,
                    Align::Right => line.width - width,
                    Align::Center => (line.width - width) / 2.,
                };
            ctx.move_to(x * PT, line.y * PT);
            ctx.show_text(&line.txt)?;
        }
        ctx.show_page()?;
    }
    drop(doc);
    drop(ctx);
    let stream = surface
        .finish_output_stream()
        .map_err(|_| anyhow::anyhow!("failed to finish fallback PDF"))?;
    Ok(*stream
        .downcast::<Vec<u8>>()
        .ok()
        .context("output type mismatch")?)
}
