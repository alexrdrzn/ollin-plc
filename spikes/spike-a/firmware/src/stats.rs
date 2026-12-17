//! Cycle statistics: a window (reset at every report) and cumulative
//! histograms since the last `reset`, for p99.

use esp_idf_svc::sys;

/// Histogram with 1 µs buckets; the last bucket collects everything above.
pub struct Hist {
    buckets: Vec<u32>,
    n: u64,
}

impl Hist {
    pub fn new(len: usize) -> Self {
        Hist {
            buckets: vec![0; len],
            n: 0,
        }
    }

    #[inline]
    pub fn add(&mut self, us: u32) {
        let last = self.buckets.len() - 1;
        self.buckets[(us as usize).min(last)] += 1;
        self.n += 1;
    }

    pub fn clear(&mut self) {
        self.buckets.iter_mut().for_each(|b| *b = 0);
        self.n = 0;
    }

    /// Percentile in µs; `None` if there are no samples. Saturates at the last bucket.
    pub fn percentile(&self, p: f64) -> Option<String> {
        if self.n == 0 {
            return None;
        }
        let target = ((self.n as f64) * p).ceil() as u64;
        let mut acc = 0u64;
        for (i, b) in self.buckets.iter().enumerate() {
            acc += *b as u64;
            if acc >= target {
                return Some(if i == self.buckets.len() - 1 {
                    format!(">={i}")
                } else {
                    i.to_string()
                });
            }
        }
        None
    }
}

#[derive(Default)]
pub struct MinMax {
    pub min: u32,
    pub max: u32,
    pub sum: u64,
    pub n: u32,
}

impl MinMax {
    pub fn new() -> Self {
        MinMax {
            min: u32::MAX,
            max: 0,
            sum: 0,
            n: 0,
        }
    }

    #[inline]
    pub fn add(&mut self, v: u32) {
        self.min = self.min.min(v);
        self.max = self.max.max(v);
        self.sum += v as u64;
        self.n += 1;
    }

    pub fn avg(&self) -> u32 {
        if self.n == 0 {
            0
        } else {
            (self.sum / self.n as u64) as u32
        }
    }

    pub fn fmt(&self, scale: f64) -> String {
        if self.n == 0 {
            return "-".into();
        }
        format!(
            "{:.1}/{:.1}/{:.1}",
            self.min as f64 / scale,
            self.avg() as f64 / scale,
            self.max as f64 / scale
        )
    }
}

/// Free heap, in bytes.
pub struct Heap {
    pub internal: usize,
    pub internal_min: usize,
    pub internal_largest: usize,
    pub psram: usize,
}

pub fn heap() -> Heap {
    unsafe {
        Heap {
            internal: sys::heap_caps_get_free_size(sys::MALLOC_CAP_INTERNAL),
            internal_min: sys::heap_caps_get_minimum_free_size(sys::MALLOC_CAP_INTERNAL),
            internal_largest: sys::heap_caps_get_largest_free_block(sys::MALLOC_CAP_INTERNAL),
            psram: sys::heap_caps_get_free_size(sys::MALLOC_CAP_SPIRAM),
        }
    }
}

impl Heap {
    pub fn fmt(&self) -> String {
        format!(
            "int={}K (min {}K, block {}K) psram={}K",
            self.internal / 1024,
            self.internal_min / 1024,
            self.internal_largest / 1024,
            self.psram / 1024
        )
    }
}
