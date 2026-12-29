//! Source-level extension point. Implementations live on the brightness worker.
use windows::Win32::Graphics::Gdi::HMONITOR;

pub trait BrightnessDriver {
    /// Report the device brightness as 0..=100 before profile range mapping.
    fn read(&self) -> Option<u8>;
    /// Write a mapped percentage. Return false if the device rejected the request.
    fn set(&self, percent: u8) -> bool;
}

/// Called only for an exact model match with backend=custom.
/// Register reviewed drivers here and rebuild. Do not probe by writing.
pub fn open(model: &str, instance: &str, monitor: HMONITOR) -> Option<Box<dyn BrightnessDriver>> {
    let _ = (model, instance, monitor);
    None
}
