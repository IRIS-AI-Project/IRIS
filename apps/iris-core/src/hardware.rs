//! Hardware & optional GPU acceleration discovery (zero mandatory GPU dependencies).
//!
//! Uses Windows DXGI to enumerate display adapters and checks for optional
//! ONNX Runtime DirectML / CUDA packs inside `<models_root>/runtime/`.

use serde::Serialize;
use serde_json::{Value, json};
use std::path::Path;

#[derive(Debug, Clone, Serialize)]
pub struct GpuAdapter {
    pub name: String,
    pub dedicated_vram_mb: u64,
    pub vendor_id: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct HardwareInfo {
    pub gpus: Vec<GpuAdapter>,
    pub primary_gpu_name: Option<String>,
    pub primary_gpu_vram_mb: u64,
    pub directml_os_available: bool,
    pub directml_runtime_installed: bool,
    pub cuda_runtime_installed: bool,
    pub recommended_device: &'static str,
}

impl HardwareInfo {
    pub fn detect(models_root: &Path) -> Self {
        let gpus = detect_gpus();
        let primary = gpus.iter().max_by_key(|g| g.dedicated_vram_mb);
        let primary_gpu_name = primary.map(|g| g.name.clone());
        let primary_gpu_vram_mb = primary.map_or(0, |g| g.dedicated_vram_mb);
        let directml_os_available = cfg!(windows)
            && std::env::var_os("SystemRoot")
                .map(|root| Path::new(&root).join("System32/DirectML.dll").is_file())
                .unwrap_or(false);
        let directml_runtime_installed = models_root
            .join("runtime/directml/onnxruntime.dll")
            .is_file();
        let cuda_runtime_installed = models_root.join("runtime/cuda/onnxruntime.dll").is_file();
        let recommended_device = if cuda_runtime_installed && primary_gpu_vram_mb >= 2048 {
            "cuda"
        } else if directml_os_available && directml_runtime_installed && primary_gpu_vram_mb >= 2048 {
            "directml"
        } else {
            "cpu"
        };
        Self {
            gpus,
            primary_gpu_name,
            primary_gpu_vram_mb,
            directml_os_available,
            directml_runtime_installed,
            cuda_runtime_installed,
            recommended_device,
        }
    }

    pub fn to_json(&self) -> Value {
        json!(self)
    }
}

#[cfg(windows)]
fn detect_gpus() -> Vec<GpuAdapter> {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1,
    };

    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut idx = 0u32;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(idx) } {
        idx += 1;
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        if (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
            continue;
        }
        let end = desc
            .Description
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(desc.Description.len());
        let name = String::from_utf16_lossy(&desc.Description[..end])
            .trim()
            .to_owned();
        if name.is_empty() {
            continue;
        }
        out.push(GpuAdapter {
            name,
            dedicated_vram_mb: (desc.DedicatedVideoMemory as u64) / (1024 * 1024),
            vendor_id: desc.VendorId,
        });
    }
    out
}

#[cfg(not(windows))]
fn detect_gpus() -> Vec<GpuAdapter> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_reports_cpu_when_optional_runtime_absent() {
        let tmp = tempfile::tempdir().unwrap();
        let info = HardwareInfo::detect(tmp.path());
        assert!(!info.directml_runtime_installed);
        assert!(!info.cuda_runtime_installed);
        assert_eq!(info.recommended_device, "cpu");
    }
}
