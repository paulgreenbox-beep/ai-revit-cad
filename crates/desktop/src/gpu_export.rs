//! Readback of the scene pass through Makepad's bounded, backend-owned texture queue.

use std::sync::Arc;

use makepad_widgets::makepad_platform::{ReadbackRequest, ReadbackTicket};
use makepad_widgets::{Cx, Texture};

use crate::capture::rgba_readback_size;

pub(crate) struct GpuReadback {
    ticket: ReadbackTicket,
    size: (u32, u32),
    cancellation_sent: bool,
}

pub(crate) struct GpuReadbackPixels {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) allocation_generation: u64,
    pub(crate) producer_serial: u64,
    pub(crate) rgba: Arc<[u8]>,
}

impl GpuReadback {
    pub(crate) fn begin(cx: &mut Cx, source: &Texture, size: (u32, u32)) -> Result<Self, String> {
        rgba_readback_size(size.0, size.1)?;
        let ticket = source
            .read_back(cx, ReadbackRequest::default())
            .map_err(|error| format!("GPU_READBACK_REQUEST_FAILED: {error}"))?;
        Ok(Self {
            ticket,
            size,
            cancellation_sent: false,
        })
    }

    pub(crate) fn try_read(&self, cx: &mut Cx) -> Result<Option<GpuReadbackPixels>, String> {
        let Some(result) = cx
            .try_take_texture_readbacks_for(&[self.ticket])
            .into_iter()
            .next()
        else {
            return Ok(None);
        };
        let rgba = result
            .data
            .map_err(|error| format!("GPU_READBACK_FAILED: {error}"))?;
        let (width, height) = self.size;
        if (result.width, result.height) != (width as usize, height as usize)
            || rgba.len() != rgba_readback_size(width, height)?
        {
            return Err(
                "GPU_READBACK_FRAME_MISMATCH: exported dimensions or byte count changed".to_owned(),
            );
        }
        Ok(Some(GpuReadbackPixels {
            width,
            height,
            allocation_generation: result.allocation_generation,
            producer_serial: result.producer_serial,
            rgba,
        }))
    }

    /// Suppress publication and drain only this ticket. In-flight copies
    /// keep their native lease until the backend confirms completion.
    pub(crate) fn discard_if_ready(&mut self, cx: &mut Cx) -> bool {
        if !self.cancellation_sent {
            if !cx.cancel_texture_readback(self.ticket) {
                return true;
            }
            self.cancellation_sent = true;
        }
        !cx.try_take_texture_readbacks_for(&[self.ticket]).is_empty()
    }
}
