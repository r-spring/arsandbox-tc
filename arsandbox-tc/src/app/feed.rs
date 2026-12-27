// AR Sandbox TC: filtered depth delivery for the frame loop.
// Copyright (C) 2026 the AR Sandbox TC authors. GPL 2 or later. See COPYING.

use crate::depth::file::{DepthFile, FileSource};
use crate::depth::synth::{self, Scene, SceneGenerator};
use crate::depth::{self, mark_no_reading, DepthSource, RawFrame};
use crate::filter::{FilterThread, FrameFilter};

pub(super) enum Input {
    Recording(Box<FileSource>),
    Scene(Box<dyn DepthSource>, Scene),
    Live(Box<dyn DepthSource>),
}

enum Delivery {
    Lockstep { input: FixedInput, filter: Box<FrameFilter>, valid: (u16, u16), raw: Vec<u16> },
    Live { source: Box<dyn DepthSource>, filter: FilterThread, scratch: Vec<f32> },
}

enum FixedInput {
    Recording(Box<DepthFile>),
    Scene(Box<SceneGenerator>),
}

pub(super) enum Update {
    Changed,
    Unchanged,
    Ended,
}

pub(super) struct Feed {
    delivery: Delivery,
    current: Vec<f32>,
    received: bool,
}

impl Input {
    pub(super) fn open(spec: &str, smooth: bool, fixed: bool) -> Result<Self, String> {
        if let Some(prefix) = spec.strip_prefix("file:").filter(|_| fixed) {
            let file = FileSource::open(prefix).map_err(|e| format!("Cannot play the recording: {e}"))?;
            return Ok(Self::Recording(Box::new(file)));
        }
        let source = depth::open(spec, smooth)?;
        Ok(match spec.strip_prefix("synthetic:").filter(|_| fixed).and_then(synth::scene_from_name) {
            Some(scene) => Self::Scene(source, scene),
            None => Self::Live(source),
        })
    }

    pub(super) fn source(&self) -> &dyn DepthSource {
        match self {
            Self::Recording(file) => file.as_ref(),
            Self::Scene(source, _) | Self::Live(source) => source.as_ref(),
        }
    }

    pub(super) fn start(self, filter: FrameFilter) -> Feed {
        let size = self.source().size();
        let valid = self.source().valid_depth();
        let fixed = |input, filter| Delivery::Lockstep { input, filter: Box::new(filter), valid, raw: Vec::new() };
        let delivery = match self {
            Self::Recording(mut f) => fixed(FixedInput::Recording(Box::new(f.take_reader().expect("fresh source"))), filter),
            Self::Scene(_, scene) => fixed(FixedInput::Scene(Box::new(SceneGenerator::new(scene))), filter),
            Self::Live(mut source) => {
                let filter = FilterThread::start(filter);
                let mut sink = filter.sink();
                source.start(Box::new(move |mut f: RawFrame| {
                    mark_no_reading(&mut f.data, valid);
                    sink(f)
                }));
                Delivery::Live { source, filter, scratch: Vec::new() }
            }
        };
        Feed { delivery, current: vec![0.0; size.0 * size.1], received: false }
    }
}

impl Feed {
    pub(super) fn current(&self) -> &[f32] {
        &self.current
    }

    pub(super) fn advance(&mut self) -> Result<Update, String> {
        let changed = |frame: &[f32]| !self.received || !same_bits(frame, &self.current);
        match &mut self.delivery {
            Delivery::Lockstep { input, filter, valid, raw } => {
                match input {
                    FixedInput::Recording(file) => {
                        if file.reader.next_frame_into(raw).map_err(|e| e.to_string())?.is_none() {
                            return Ok(Update::Ended);
                        }
                    }
                    FixedInput::Scene(generator) => generator.next_frame_into(raw),
                }
                mark_no_reading(raw, *valid);
                let frame = filter.process(raw);
                if !changed(frame) {
                    return Ok(Update::Unchanged);
                }
                self.current.copy_from_slice(frame);
            }
            Delivery::Live { filter, scratch, .. } => {
                if !filter.take_new_into(scratch) || !changed(scratch) {
                    return Ok(Update::Unchanged);
                }
                std::mem::swap(&mut self.current, scratch);
            }
        }
        self.received = true;
        Ok(Update::Changed)
    }

    pub(super) fn stop(&mut self) {
        if let Delivery::Live { source, .. } = &mut self.delivery {
            source.stop();
        }
    }
}

fn same_bits(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits())
}

#[test]
fn compares_depth_by_bit_pattern() {
    assert!(same_bits(&[1.0, 2.0, f32::NAN], &[1.0, 2.0, f32::NAN]));
    assert!(!same_bits(&[0.0], &[-0.0]));
    assert!(!same_bits(&[1.0], &[1.0, 2.0]));
}

#[test]
fn fixed_scene_reports_first_depth_then_only_changes_during_filter_warmup() {
    let input = Input::open("synthetic:flat", false, true).unwrap();
    let source = input.source();
    let (w, h) = source.size();
    // Six slots require three valid samples. The first two filtered images are identical.
    let filter = FrameFilter::new(w, h, 6, Vec::new(), &source.intrinsics().depth_projection, &source.box_layout().unwrap().base_plane);
    let mut feed = input.start(filter);
    assert!(matches!(feed.advance().unwrap(), Update::Changed));
    assert_eq!(feed.current().len(), w * h);
    assert!(matches!(feed.advance().unwrap(), Update::Unchanged));
    assert!(matches!(feed.advance().unwrap(), Update::Changed));
}
