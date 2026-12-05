use std::sync::mpsc::{self, Receiver};

pub(crate) const FEATURES: wgpu::Features =
    wgpu::Features::TIMESTAMP_QUERY.union(wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS);

pub(crate) struct GpuTiming {
    queries: wgpu::QuerySet,
    resolved: wgpu::Buffer,
    readback: wgpu::Buffer,
    pending: Option<Receiver<Result<(), wgpu::BufferAsyncError>>>,
}

impl GpuTiming {
    pub fn new(device: &wgpu::Device) -> Option<Self> {
        if !device.features().contains(FEATURES) {
            return None;
        }
        let queries = device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some("diagnostic frame time"),
            ty: wgpu::QueryType::Timestamp,
            count: 2,
        });
        let buffer = |usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: 16,
                usage,
                mapped_at_creation: false,
            })
        };
        Some(Self {
            queries,
            resolved: buffer(wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC),
            readback: buffer(wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST),
            pending: None,
        })
    }

    pub fn begin(&self, encoder: &mut wgpu::CommandEncoder) -> bool {
        if self.pending.is_some() {
            return false;
        }
        encoder.write_timestamp(&self.queries, 0);
        true
    }

    pub fn end(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.write_timestamp(&self.queries, 1);
        encoder.resolve_query_set(&self.queries, 0..2, &self.resolved, 0);
        encoder.copy_buffer_to_buffer(&self.resolved, 0, &self.readback, 0, Some(16));
        queue.submit([encoder.finish()]);
        let (send, receive) = mpsc::channel();
        self.readback
            .slice(..)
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
        result?.ok()?;
        let data = self.readback.slice(..).get_mapped_range().ok()?;
        let ticks: &[u64] = bytemuck::cast_slice(&data);
        let time = ticks[1]
            .checked_sub(ticks[0])
            .map(|elapsed| elapsed as f64 * f64::from(queue.get_timestamp_period()) / 1e6);
        drop(data);
        self.readback.unmap();
        time
    }
}
