use std::sync::mpsc::{self, Receiver};

pub(crate) const FEATURES: wgpu::Features =
    wgpu::Features::TIMESTAMP_QUERY.union(wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS);
const QUERIES: u32 = 4096;

pub(crate) struct GpuTiming {
    queries: wgpu::QuerySet,
    resolved: wgpu::Buffer,
    readback: wgpu::Buffer,
    written: u32,
    pending: Option<Receiver<Result<(), wgpu::BufferAsyncError>>>,
}

impl GpuTiming {
    pub fn new(device: &wgpu::Device) -> Option<Self> {
        if !device.features().contains(FEATURES) {
            return None;
        }
        let queries = device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some("diagnostic render commands"),
            ty: wgpu::QueryType::Timestamp,
            count: QUERIES,
        });
        let buffer = |usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: u64::from(QUERIES) * 8,
                usage,
                mapped_at_creation: false,
            })
        };
        Some(Self {
            queries,
            resolved: buffer(wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC),
            readback: buffer(wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST),
            written: 0,
            pending: None,
        })
    }

    pub fn before_commands(&mut self, encoder: &mut wgpu::CommandEncoder) -> Option<u32> {
        if self.pending.is_some() {
            return None;
        }
        let query = self.written;
        self.written = self.written.saturating_add(2);
        if query >= QUERIES {
            return None;
        }
        // Both timestamps live in the same submission, so GPU idle time while the CPU prepares
        // the next command buffer never enters the measurement.
        encoder.write_timestamp(&self.queries, query);
        Some(query)
    }

    pub fn after_commands(&self, encoder: &mut wgpu::CommandEncoder, query: u32) {
        encoder.write_timestamp(&self.queries, query + 1);
    }

    pub fn finish_frame(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if self.pending.is_some() || self.written == 0 {
            return;
        }
        if self.written > QUERIES {
            // An incomplete GPU sample would understate the actual cost of this frame.
            self.written = 0;
            return;
        }
        let mut encoder = device.create_command_encoder(&Default::default());
        let bytes = u64::from(self.written) * 8;
        encoder.resolve_query_set(&self.queries, 0..self.written, &self.resolved, 0);
        encoder.copy_buffer_to_buffer(&self.resolved, 0, &self.readback, 0, Some(bytes));
        queue.submit([encoder.finish()]);
        let (send, receive) = mpsc::channel();
        self.readback
            .slice(..bytes)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = send.send(result);
            });
        self.pending = Some(receive);
    }

    pub fn take_ms(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) -> Option<f64> {
        let pending = self.pending.as_ref()?;
        // Never block a player waiting for a diagnostics buffer.
        let _ = device.poll(wgpu::PollType::Poll);
        let result = match pending.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Disconnected) => None,
            Err(mpsc::TryRecvError::Empty) => return None,
        };
        self.pending = None;
        let bytes = u64::from(std::mem::take(&mut self.written)) * 8;
        result?.ok()?;
        let data = self.readback.slice(..bytes).get_mapped_range().ok()?;
        let ticks: &[u64] = bytemuck::cast_slice(&data);
        let elapsed = ticks
            .as_chunks::<2>()
            .0
            .iter()
            .try_fold(0_u64, |sum, pair| {
                sum.checked_add(pair[1].checked_sub(pair[0])?)
            });
        drop(data);
        self.readback.unmap();
        elapsed.map(|ticks| ticks as f64 * f64::from(queue.get_timestamp_period()) / 1e6)
    }
}
