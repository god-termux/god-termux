//! Per-terminal shaped text. Coordinates and row numbers do not affect shaping.
use gpui::{px, ShapedLine, SharedString, TextRun, Window};
use std::hash::{DefaultHasher, Hash, Hasher};

const SLOTS: usize = 512;
const MAX_BYTES: usize = 2048;
const MAX_RUNS: usize = 64;

struct Entry {
    size: u32,
    width: u32,
    runs: Box<[TextRun]>,
    line: ShapedLine,
}

#[derive(Default)]
pub(crate) struct LineCache {
    // Direct mapping bounds both lookup cost and the number of retained lines.
    // The hash selects a slot only. Full text and style equality decide a hit.
    slots: Vec<Option<Box<Entry>>>,
    scratch: Option<Box<ShapedLine>>,
}

impl LineCache {
    pub(crate) fn clear(&mut self) {
        self.slots.clear();
        self.scratch = None;
    }

    pub(crate) fn shape(
        &mut self,
        window: &Window,
        text: &str,
        runs: &[TextRun],
        size: f32,
        width: f32,
    ) -> &ShapedLine {
        self.get_or_shape(text, runs, size, width, |text| {
            window
                .text_system()
                .shape_line(text, px(size), runs, Some(px(width)))
        })
    }

    fn get_or_shape(
        &mut self,
        text: &str,
        runs: &[TextRun],
        size: f32,
        width: f32,
        build: impl FnOnce(SharedString) -> ShapedLine,
    ) -> &ShapedLine {
        if text.len() > MAX_BYTES || runs.len() > MAX_RUNS {
            return self.scratch.insert(Box::new(build(text.to_owned().into())));
        }
        let (size, width) = (size.to_bits(), width.to_bits());
        let mut hash = DefaultHasher::new();
        (text, size, width, runs.len()).hash(&mut hash);
        let index = hash.finish() as usize % SLOTS;
        if self.slots.is_empty() {
            self.slots.resize_with(SLOTS, || None);
        }
        let slot = &mut self.slots[index];
        if !slot.as_ref().is_some_and(|e| {
            e.size == size && e.width == width && &*e.line.text == text && &*e.runs == runs
        }) {
            *slot = Some(Box::new(Entry {
                size,
                width,
                runs: runs.into(),
                line: build(text.to_owned().into()),
            }));
        }
        &slot.as_ref().unwrap().line
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn hits_require_text_metrics_and_all_styles() {
        let mut cache = LineCache::default();
        let builds = Cell::new(0);
        let build = |text| {
            builds.set(builds.get() + 1);
            let mut line = ShapedLine::default();
            line.text = text;
            line
        };
        let mut run = TextRun::default();
        run.len = "界".len();
        for _ in 0..2 {
            cache.get_or_shape("界", std::slice::from_ref(&run), 14., 16., build);
        }
        assert_eq!(builds.get(), 1);
        run.color = gpui::rgb(0x123456).into();
        cache.get_or_shape("界", std::slice::from_ref(&run), 14., 16., build);
        cache.get_or_shape("界", std::slice::from_ref(&run), 14., 8., build);
        cache.get_or_shape("界", std::slice::from_ref(&run), 15., 8., build);
        cache.get_or_shape("字", std::slice::from_ref(&run), 15., 8., build);
        cache.clear();
        cache.get_or_shape("字", &[run], 15., 8., build);
        assert_eq!(builds.get(), 6);
    }

    #[test]
    fn oversized_lines_bypass_the_cache() {
        let mut cache = LineCache::default();
        let text = "A".repeat(MAX_BYTES + 1);
        cache.get_or_shape(&text, &[], 12., 7., |_| ShapedLine::default());
        assert!(cache.slots.is_empty());
        cache.get_or_shape(
            "x",
            &vec![TextRun::default(); MAX_RUNS + 1],
            12.,
            7.,
            |_| ShapedLine::default(),
        );
        assert!(cache.slots.is_empty());
    }
}
