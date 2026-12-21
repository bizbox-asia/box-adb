//! Audio ring buffer for playback.

use std::collections::VecDeque;


pub struct AudioRingBuffer {
    pub(crate) buf: VecDeque<i16>,
    pub(crate) max_samples: usize,
}

impl AudioRingBuffer {
    pub fn new(max_samples: usize) -> Self {
        Self {
            buf: VecDeque::with_capacity(max_samples),
            max_samples,
        }
    }

    pub fn push_pcm(&mut self, samples: &[i16]) {
        // Keep only the input suffix that can survive the capacity limit.
        let samples = &samples[samples.len().saturating_sub(self.max_samples)..];
        let excess = (self.buf.len() + samples.len()).saturating_sub(self.max_samples);
        self.buf.drain(..excess);
        self.buf.extend(samples.iter().copied());
    }

    pub fn pop_into(&mut self, out: &mut [i16]) {
        let copied = out.len().min(self.buf.len());
        let (data, silence) = out.split_at_mut(copied);
        let (first, second) = self.buf.as_slices();
        let (front, wrapped) = data.split_at_mut(first.len().min(copied));
        front.copy_from_slice(&first[..front.len()]);
        wrapped.copy_from_slice(&second[..wrapped.len()]);
        silence.fill(0);
        self.buf.drain(..copied);
    }
}
